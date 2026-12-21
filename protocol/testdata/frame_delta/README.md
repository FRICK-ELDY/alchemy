# FrameDelta FlatBuffers golden vectors (s-897)

Deterministic outer-signed `FrameDelta` FlatBuffers wire envelopes (`[host_sig(64B) || "ALCHFD01" || fb_payload]`, `file_identifier "ALFD"`).

Regenerate from `protocol/` (SSoT: `alchemy_protocol::frame_delta::test_vector`):

```text
cargo run --example gen_frame_delta_vectors
```

Fixed inputs: Ed25519 seed `0x46 × 32`.

| File | Content |
|:---|:---|
| `host_pub.hex` | Host Ed25519 public key (32 B) |
| `frame_delta_minimal.bin.hex` | Signed `FrameDelta` envelope with header scalars only (empty vectors) |
| `frame_delta_full.bin.hex` | Signed `FrameDelta` envelope with 2 `EntityPose` upserts, 2 removes, 3 `acked_intent_seq`, and 2 `VisualOverride` rows |

CI: `cargo test` in `protocol/` (`frame_delta::tests::golden_vectors_match_and_verify`).
