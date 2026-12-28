---
id: s-1212
slug: compact-frame-delta-pose
status: planned
area: [protocol, host, client]
surface: [desktop, vr, web]
depends_on: [s-899]
---

# s-1212 — FrameDelta のポーズ表現を小さくする

> 対応 Issue: [#1212](https://github.com/FRICK-ELDY/alchemy/issues/1212)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)

**届ける結果（体感 1 文）:** 多くの物体が動く場面でも通信量が減り、Web Guest でも datagram に収まりやすくなる。

## 背景

- `protocol/fbs/frame_delta.fbs` の `EntityPose` は 104 バイトで、位置・回転・スケールがすべて f64 である。
- `client/host-server/src/sim/wire_dirty.rs` は量子化済みの回転と f32 のスケールを f64 に広げている。
- クライアントは受信直後に f32 へ変換している（`client/app/src/bus/frame/apply.rs`）。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 回転とスケールを精度を落とさずに小さい形式で運ぶ | 位置精度の引き下げ |
| 受信側のゼロコピー読み取りと非有限値の拒否を維持する | 旧形式との互換 |
| Protobuf の snapshot と FlatBuffers の delta で、回転とスケールの精度と意味をそろえる | snapshot の FlatBuffers 化 |

## 設計方針

- `PROTOCOL_PIN` を更新する。s-1206 と同時期なら 1 回にまとめてよい。

## 完了条件

- [ ] `EntityPose` のサイズが削減され、往復変換のテストが緑
- [ ] host・client・web-guest が新形式に追従する
- [ ] 同じポーズを snapshot と delta から読んだ結果が一致するテストがある
- [ ] 変更前後のフレームサイズを記録する
- [ ] [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[protocol.md](../../../0_doc/architecture/protocol.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `protocol/fbs/frame_delta.fbs`
- `protocol/src/frame_delta/`
- `protocol/proto/render_frame.proto`
- `client/host-server/src/sim/wire_dirty.rs`
- `client/app/src/bus/frame/apply.rs`
- `client/web-guest/src/guest_session.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
