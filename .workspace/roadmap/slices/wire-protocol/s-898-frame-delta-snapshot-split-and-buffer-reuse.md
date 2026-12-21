---
id: s-898
slug: frame-delta-snapshot-split-and-buffer-reuse
status: planned
area: [client, host]
surface: [desktop, vr, web]
---

# s-898 — `RenderFrame` デルタ経路の `SceneSnapshot` 分離と AEAD 再利用バッファ（`open_into`）準備

> 対応 Issue: [#898](https://github.com/FRICK-ELDY/alchemy/issues/898)

**届ける結果（体感 1 文）:** 60Hz デルタ経路（`…/frame*`）とフルスナップショット経路（`…/snapshot`）の内部境界および借用適用インターフェースが整理され、送受信ホットパスが再利用バッファ（`open_into` / `seal_shared_into`）経由で動作する受け皿が整う（ワイヤ互換・`PROTOCOL_PIN` 不変・`s-897` と並行着手可）。

根拠: [frame-delta-flatbuffers-plan.md](../../memo/frame-delta-flatbuffers-plan.md)（Slice 2）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/app/src/bus/wire.rs` に再利用バッファ版 AEAD 復号（`open_zenoh_payload_into`、`wire_aead::open_into_current_or_prev` 利用・`bus_generation` 検査と失敗時バッファクリア＆Token リフレッシュ通知を維持）を追加する | ワイヤ形式の変更および `PROTOCOL_PIN` のバンプ（[s-899](s-899-frame-delta-flatbuffers-cutover.md)） |
| `client/app/src/bus/frame/{subscriber.rs,sample_gate.rs,apply.rs,lod.rs,snapshot.rs}` および `client/app/src/scene/{pose_uniforms/world_state.rs,shared_state/grab_prediction.rs}` で、60Hz デルタ適用が所有 `RenderFrame` や連続 `&[u64]` / `&[VolatileVisualOverride]` スライスに依存せず、借用ビュー／イテレータ入力（FlatBuffers `Vector<'a, T>` 互換）で適用できる境界へ整える | `…/snapshot` の Protobuf `RenderFrame`（`SceneSnapshot` 内包）からの変更 |
| `client/app/src/bus/frame/lod.rs` のバッチ `tick` 昇順適用（`apply_lod_drain_frames`）を、複数平文バッファの再利用プール上で借用ビュー適用できる構造へ整える | `WorldView` 内部データ構造（`HashMap` 等）の全面刷新 |
| `client/host-server/src/room_aead.rs`（`seal_shared_into` 追加）と `client/host-server/src/network_worker/publish/`（`room/control.rs`・`room/frame.rs`・`mod.rs`・`cell.rs`・`lod.rs`）に 60Hz 送信用の再利用平文／暗号文スクラッチ経路を整備し、`snapshot_cache`（Protobuf `RenderFrame`）と分離する | 既存 E2E テストや `trust-probe` / `e2e-probe` のワイヤ変更 |
| `client/web-guest/src/guest_session.rs`（および `wasm.rs`）で `open_frame_json`・`verified_frame_tick`（`AeadKind::Frame`）と `open_snapshot_json`（`AeadKind::Snapshot`）のデコード／検証経路を分離し、次スライスの差し替え点を 1 箇所へ集約する | Web Guest の JS/Canvas JSON 契約の変更 |

## 完了条件

- [ ] `client/app/src/bus/wire.rs` に `open_zenoh_payload_into` が実装され、現行の `open_zenoh_payload` と同一のセキュリティ契約（ciphertext 上限・dual-open pending→live・`bus_generation` 不一致拒否・失敗時バッファクリア＆リフレッシュ通知）を単体テストで検証し緑
- [ ] `client/app/src/bus/frame/subscriber.rs` および `sample_gate.rs` で Room / cell デルタ購読ループが再利用バッファ（`&mut Vec<u8>`）を用いて `open_zenoh_payload_into` を呼び出し、`apply.rs` と `scene/`（`VolatileVisualOverrides::apply_wire`・`note_room_acked_intent_seq`・`reconcile_held_on_authority`）が借用／イテレータ入力で動作する（`snapshot.rs` の `SceneSnapshot` 適用経路は不変）
- [ ] `client/app/src/bus/frame/lod.rs` が平文バッファ再利用と `tick` 昇順マージ契約（`x00c7c` / `x00c3`）を保ったまま既存ユニットテストすべて緑
- [ ] `client/host-server/src/room_aead.rs` に再利用バッファ版 `seal_shared_into` が追加され、`network_worker/publish/{mod.rs,room/control.rs,room/frame.rs,cell.rs,lod.rs}` の Room / cell / lod `AeadKind::Frame` 送信が再利用スクラッチ経由の共通エンコード／封緘ヘルパへ集約される（`snapshot_cache`・`queryables.rs`・`boot_resume.rs` は不変）
- [ ] `client/web-guest/src/guest_session.rs` で `open_frame_json`・`verified_frame_tick`（Frame デルタ経路）と `open_snapshot_json`（Snapshot 経路）の検証関数が分離され、`client/web-guest/tests/host_wire.rs` および `node --test client/web-guest/static/room-guest-wasm.test.mjs` を含む既存テストがすべて緑
- [ ] ワイヤ形式・`PROTOCOL_PIN` は不変であり、既存ユニットテスト・`cargo fmt`・`clippy -D warnings`・`check-pr-hygiene.sh`（各変更ファイル 500 行以下）がすべて緑

## 主変更境界

- `client/app/src/bus/wire.rs` · `client/app/src/bus/frame/{subscriber.rs,sample_gate.rs,apply.rs,lod.rs,snapshot.rs,mod.rs}`
- `client/app/src/scene/{pose_uniforms/world_state.rs,shared_state/grab_prediction.rs}`
- `client/host-server/src/room_aead.rs` · `client/host-server/src/network_worker/{types.rs,publish/mod.rs,publish/room/control.rs,publish/room/frame.rs,publish/cell.rs,publish/lod.rs}`
- `client/web-guest/src/{guest_session.rs,canvas_pose_json.rs,wasm.rs}`

← [s-897](s-897-frame-delta-flatbuffers-protocol.md) · [設計計画書](../../memo/frame-delta-flatbuffers-plan.md) · [s-899](s-899-frame-delta-flatbuffers-cutover.md)
