# x0149 audio wire test vector

Shared Rust / OTP vector for the sender signature contract (`alchemy_protocol::audio_wire`).
Regenerate from `protocol/`: `cargo run --example gen_audio_vector` (Ed25519 is deterministic).

Fixed inputs: seed `0x49 × 32`, `room_id = "demo-room"`, `sender_sub = "11111111-2222-3333-4444-555555555555"`,
`epoch = 3`, frame `seq 42 / capture_tick 1000 / timestamp_ms 1700000000123 / Opus / payload 0..60`.
Checkpoint span: seq 42..=44 (ticks 1000, 1001, 1005 — DTX gap before 44, seq still consecutive).

| File | Content |
|:---|:---|
| `session_pub.hex` | Ed25519 public key (32 B) |
| `frame_canonical.hex` / `frame_sig.hex` | `alchemy/audio/v1\|…` signed bytes / signature (64 B) |
| `checkpoint_canonical.hex` / `checkpoint_sig.hex` | `alchemy/audio-ckpt/v1\|…` signed bytes / signature |
| `checkpoint_digest.hex` | BLAKE3-32 over the 3 frames' canonical bytes, seq order |

Weak keys: Rust uses `verify_strict`, which rejects small-order / non-canonical public keys; OTP/OpenSSL
`:crypto.verify` may accept them. Reject any `session_pub` that fails `verify_strict` (or is not a
canonical 32-byte point) **before** trusting it (x014d Presence / x0153 intake), so both sides agree.

OTP check: `:crypto.verify(:eddsa, :none, canonical, sig, [session_pub, :ed25519])` → `true`.
Layout (little-endian) is documented in `protocol/src/audio_wire.rs`.
