# RenderFrame pin / signature compat vectors (P0-1 / W1)

Cross-version regression for `RenderFrame.visual_overrides` entering `frame_signing_bytes`.

Regenerate from `protocol/` (SSoT: `alchemy_protocol::render_frame_compat`):

```text
cargo run --example gen_render_frame_compat
```

Fixed inputs: Ed25519 seed `0x52 × 32`, tick `42`, one upsert entity id `7`, optional two
`VolatileVisualOverride` rows (LightIntensity + MaterialEmissive).

| File | Content |
|:---|:---|
| `host_pub.hex` | Host Ed25519 public key (32 B) |
| `pre_s24_frame.pb.hex` | Signed `RenderFrame` **wire shape without field 11** (empty `visual_overrides`) |
| `s24_frame_with_overrides.pb.hex` | Signed `RenderFrame` **with** non-empty `visual_overrides` |

`pre_s24_frame` is the pre-bump **shape** (field 11 tags absent), not a blob copied from an old
git commit. CI asserts the golden omits field tag `0x5a` and still verifies under the current schema.

CI: `cargo test --test render_frame_pin_compat` (dedicated job in `protocol-ci.yml`).
