//! Regenerate `testdata/audio/*.hex` (x0149 cross-language test vector).
//! Run from `protocol/`: `cargo run --example gen_audio_vector`.
//! Not part of the public API.

use alchemy_protocol::audio_wire::{
    audio_checkpoint_signing_bytes, audio_frame_signing_bytes, sign_audio_checkpoint,
    sign_audio_frame, test_vector as tv, AudioSpanDigest, AudioStreamCtx,
};
use alchemy_protocol::wire_crypto::SigningKey;

fn write_hex(dir: &std::path::Path, name: &str, bytes: &[u8]) {
    std::fs::write(dir.join(name), format!("{}\n", hex::encode(bytes))).expect("write");
}

fn main() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/audio");
    std::fs::create_dir_all(&dir).expect("mkdir");

    let key = SigningKey::from_bytes(&tv::SEED);
    let pub_bytes = key.verifying_key().to_bytes();
    let ctx = AudioStreamCtx {
        room_id: tv::ROOM_ID,
        sender_sub: tv::SENDER_SUB,
        session_pub: &pub_bytes,
        epoch: tv::EPOCH,
    };

    let mut frame = tv::frame(42, 1000);
    sign_audio_frame(&key, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut frame).expect("sign");

    let mut span = AudioSpanDigest::new();
    for (seq, tick) in tv::CKPT_FRAMES {
        span.push_frame(&ctx, &tv::frame(seq, tick)).expect("push");
    }
    let mut ckpt = span.to_checkpoint().expect("checkpoint");
    sign_audio_checkpoint(&key, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut ckpt).expect("sign");

    write_hex(&dir, "session_pub.hex", &pub_bytes);
    write_hex(
        &dir,
        "frame_canonical.hex",
        &audio_frame_signing_bytes(&ctx, &frame).expect("canon"),
    );
    write_hex(&dir, "frame_sig.hex", &frame.sig);
    write_hex(
        &dir,
        "checkpoint_canonical.hex",
        &audio_checkpoint_signing_bytes(&ctx, &ckpt).expect("canon"),
    );
    write_hex(&dir, "checkpoint_sig.hex", &ckpt.sig);
    write_hex(&dir, "checkpoint_digest.hex", &ckpt.frames_digest);
    println!("wrote {}", dir.display());
}
