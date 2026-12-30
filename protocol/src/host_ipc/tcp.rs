//! Standalone localhost TCP request helpers (not used on the HostSupervisor pipe path).

use super::lines::{
    auth_push_line, kick_evict_line, lookup_line, parse_lookup_ok, read_ipc_line, shutdown_line,
    LookupError, LookupOk,
};
use std::io::{BufReader, Write};
use std::net::TcpStream;
use std::time::Duration;

/// Connect and send [`shutdown_line`]. Caller should enforce loopback.
pub fn request_shutdown(addr: &str, token: &str) -> Result<(), std::io::Error> {
    let mut stream = TcpStream::connect(addr)?;
    stream.set_write_timeout(Some(Duration::from_secs(2))).ok();
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    stream.write_all(shutdown_line(token).as_bytes())?;
    stream.flush().ok();
    Ok(())
}

/// Connect, send [`auth_push_line`], expect `OK\n` (x009f). Caller should enforce loopback.
pub fn request_auth_push(
    addr: &str,
    token: &str,
    expires_in: u64,
    access_jwt: &str,
) -> Result<(), std::io::Error> {
    let mut stream = TcpStream::connect(addr)?;
    stream.set_write_timeout(Some(Duration::from_secs(2))).ok();
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    stream.write_all(auth_push_line(token, expires_in, access_jwt).as_bytes())?;
    stream.flush().ok();
    let mut reader = BufReader::new(stream);
    let line = match read_ipc_line(&mut reader)? {
        Some(line) => line,
        None => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "auth push reply EOF",
            ))
        }
    };
    if line.trim() == "OK" {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("auth push reply not OK (len={})", line.len()),
        ))
    }
}

/// Connect, send [`kick_evict_line`], expect `OK\n` (#405). Caller should enforce loopback.
pub fn request_kick_evict(addr: &str, token: &str, sub: &str) -> Result<(), std::io::Error> {
    let mut stream = TcpStream::connect(addr)?;
    stream.set_write_timeout(Some(Duration::from_secs(2))).ok();
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    stream.write_all(kick_evict_line(token, sub).as_bytes())?;
    stream.flush().ok();
    let mut reader = BufReader::new(stream);
    let line = match read_ipc_line(&mut reader)? {
        Some(line) => line,
        None => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "kick evict reply EOF",
            ))
        }
    };
    if line.trim() == "OK" {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("kick evict reply not OK (len={})", line.len()),
        ))
    }
}

/// Connect to launcher discovery, send LOOKUP, parse OK. Caller should enforce loopback.
pub fn request_lookup(discovery_addr: &str, token: &str) -> Result<LookupOk, LookupError> {
    let mut stream = TcpStream::connect(discovery_addr).map_err(LookupError::Io)?;
    stream.set_write_timeout(Some(Duration::from_secs(2))).ok();
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    stream
        .write_all(lookup_line(token).as_bytes())
        .map_err(LookupError::Io)?;
    stream.flush().ok();
    let mut reader = BufReader::new(stream);
    let line = match read_ipc_line(&mut reader).map_err(LookupError::Io)? {
        Some(line) => line,
        None => {
            return Err(LookupError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "lookup reply EOF",
            )))
        }
    };
    if line.trim() == "ERR" {
        return Err(LookupError::ErrReply);
    }
    parse_lookup_ok(&line).ok_or(LookupError::InvalidReply(line))
}
