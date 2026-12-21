//! Regenerate `protocol/testdata/frame_delta/` golden vectors (s-897).
//!
//! Run from `protocol/`:
//! ```text
//! cargo run --example gen_frame_delta_vectors
//! ```

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use alchemy_protocol::frame_delta::test_vector as tv;
use alchemy_protocol::wire_crypto::public_key_bytes;

fn write_hex(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
    let mut s = hex::encode(bytes);
    s.push('\n');
    fs::write(dir.join(name), s)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/frame_delta");
    fs::create_dir_all(&dir)?;

    let key = tv::key();
    let host_pub = public_key_bytes(&key);
    let minimal = tv::encode_minimal_envelope()?;
    let full = tv::encode_full_envelope()?;

    write_hex(&dir, "host_pub.hex", &host_pub)?;
    write_hex(&dir, "frame_delta_minimal.bin.hex", &minimal)?;
    write_hex(&dir, "frame_delta_full.bin.hex", &full)?;

    eprintln!("wrote FrameDelta golden vectors under {}", dir.display());
    Ok(())
}
