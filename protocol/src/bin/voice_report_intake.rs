//! x0153: bounded `VoiceReportClip` intake Port for `world-server` (`--serve` only).
//!
//! `{:packet, 4}` loop: each request is the raw protobuf body of a `VoiceReportClip`; each reply is
//! either the binary intake reply (`"VR1"…`, see `alchemy_protocol::voice_report_intake`) or a soft
//! error (`"!code: detail"`). Kept separate from `manifest-seal-hash`: different trust surface and
//! a different (much larger) packet ceiling.
//!
//! Guarantees: request packets above the ceiling are a hard error (the process exits and the
//! Elixir pool reopens it); the ceiling never exceeds `MAX_VOICE_REPORT_BYTES`.
//! Non-guarantees: signature verification and issuance attribution (OTP side).

use std::io;
use std::process::ExitCode;

use alchemy_protocol::decode_limits::MAX_VOICE_REPORT_BYTES;
use alchemy_protocol::port_framing::{serve_loop, ServeReply};
use alchemy_protocol::voice_report_intake::intake;

fn max_len() -> u32 {
    let ceiling = MAX_VOICE_REPORT_BYTES as u32;
    std::env::var("VOICE_REPORT_INTAKE_MAX_LEN")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .map_or(ceiling, |v| v.min(ceiling))
}

fn main() -> ExitCode {
    if !std::env::args().any(|a| a == "--serve") {
        eprintln!("usage: voice-report-intake --serve (Erlang {{:packet, 4}} Port)");
        return ExitCode::from(2);
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    let result = serve_loop(&mut reader, &mut writer, max_len(), |payload| {
        match intake(payload) {
            // The reply starts with "VR1", never the soft-error prefix, so `ok_bytes` cannot fail;
            // fall back to a soft error rather than panicking in a long-lived Port.
            Ok(bytes) => ServeReply::ok_bytes(bytes)
                .unwrap_or_else(|e| ServeReply::soft_error(format!("internal: {e}"))),
            Err(e) => ServeReply::soft_error(e.to_string()),
        }
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("voice-report-intake: {err}");
            ExitCode::from(2)
        }
    }
}
