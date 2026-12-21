---
id: s-899
slug: frame-delta-flatbuffers-cutover
status: done
area: [protocol, world, host, client, ci]
surface: [desktop, vr, web]
depends_on: [s-897, s-898]
---

# s-899 — 60Hz `…/frame*` デルタの FlatBuffers 一括切替・`PROTOCOL_PIN` バンプ・ホットパス検証

> 対応 Issue: [#899](https://github.com/FRICK-ELDY/alchemy/issues/899)

**届ける結果（体感 1 文）:** 60Hz の Room / cell / lod フレームデルタが FlatBuffers 固定長 `struct` 配列＋ドメイン分離付き外側署名＋再利用バッファのゼロコピー経路で送受信されるようになり、デコード・署名検証のコピーとヒープ確保が排除される。

根拠: [frame-delta-flatbuffers-plan.md](../../memo/frame-delta-flatbuffers-plan.md)（Slice 3）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `AeadKind::Frame` 上の 60Hz デルタ（`…/frame`・`…/frame/cell/*`・`…/frame/lod/*`）を `host-server`（送信）・`client/app`（Room / cell / lod 受信）・`client/web-guest`（WASM 受信：`open_frame_json` / `verified_frame_tick`）・`client/trust`（`trust-probe`：`hermetic.rs` / `wan.rs`）・`client/e2e-probe` で一括して FlatBuffers `FrameDelta` へ切り替える | `…/snapshot`（`AeadKind::Snapshot`・`SceneSnapshot` 内包）の FlatBuffers 化（引き続き Protobuf `RenderFrame` を維持） |
| `protocol/src/frame_tick.rs` の `PROTOCOL_PIN` を新世代へバンプ（旧ピン `alchemy-protocol/0.29.0-s24` を `PREVIOUS_PROTOCOL_PIN` へ繰り上げ）し、`world-server` の `protocol_pin`・DemoScene 共有ベクタと完全同期させたうえで、旧ピンとの混在を Manifest / Presence 入口で fail-closed 拒否する | 旧ピン（Protobuf デルタ）と新ピン（FlatBuffers デルタ）の実行時デュアルプロトコル同時運用 |
| 受信側の全検証経路（`client/app`・`client/web-guest`・`client/trust`）で `AEAD 復号 → サイズ検査 → domain_hdr 一致 → 外側 64B Ed25519 署名検証 → FlatBuffers Verifier & file_identifier & decode_limits & finite/quat 検査 → ゼロコピー適用` の fail-closed 順序を保証する | `InputEvent` / `AudioFrame` / `EditCommit` 等、他メッセージの形式変更 |
| Protobuf vs FlatBuffers（エンコード・署名・検証・デコード）のマイクロベンチマーク計測結果（スループット・ワイヤサイズ・アロケーション回数）を記録し、移行効果と今後の横展開判断材料を残す | ネットワーク帯域圧縮（ビットパック・量子化・予測符号化） |
| コード変更と同じ PR で `architecture/` 正本および `protocol/peer-delivery.md` を更新する | `wt-gateway` のフレーム内容検査（引き続き opaque 中継） |

## 完了条件

- [x] `protocol/src/frame_tick.rs` の `PROTOCOL_PIN` がバンプされ、`PREVIOUS_PROTOCOL_PIN` による旧ピン fail-closed 拒否テスト（`protocol/tests/render_frame_pin_compat.rs` および FlatBuffers ゴールデンベクタ検証）が緑
- [x] `world-server` および共有 DemoScene ベクタが新 `PROTOCOL_PIN` と完全同期される（`world-server/config/config.exs`・`world-server/test/world/canonical_manifest_test.exs`・`world-server/` 内で `mix run scripts/regen_demo_scene_vector.exs` を実行した `world-server/lib/world/demo_scene_vector.ex` / `protocol/testdata/demo_scene_seal.json` / `protocol/src/demo_scene_vector.rs` 更新、`mix format` 済み、`world-server-ci` 緑）
- [x] `client/host-server/src/network_worker/publish/` が再利用 `FlatBufferBuilder`＋ドメイン分離外側署名＋`seal_shared_into` で Room / cell / lod の `AeadKind::Frame` デルタを配信し、`…/snapshot`（`queryables.rs`）と `boot_resume.rs` は Protobuf `RenderFrame` のまま回帰なし
- [x] `client/app/src/bus/frame/{subscriber.rs,sample_gate.rs,lod.rs,apply.rs}` が `open_zenoh_payload_into` → ドメイン＆外側署名検証 → FlatBuffers Verifier ゼロコピー読み取りでデルタ適用し、既存単体テスト・owned prediction・Spatial Interest（cell / lod / Moore prune）テストがすべて緑
- [x] `client/web-guest/src/{guest_session.rs,canvas_pose_json.rs,wasm.rs}` の `open_frame_json` および `verified_frame_tick` が FlatBuffers `FrameDelta` を検証・適用し、`open_snapshot_json`（Protobuf 維持）とともに `client/web-guest/tests/host_wire.rs`・`node --test client/web-guest/static/room-guest-wasm.test.mjs`・`rust-ci` の `ui-core-wasm-check` が緑
- [x] `client/trust/src/bin/trust-probe/{hermetic.rs,wan.rs}` および `client/e2e-probe/` が FlatBuffers `FrameDelta` へ追従し（`e2e-probe` は構造・サイズ・不正ペイロード否定、`trust-probe` と `protocol` テストで署名・ドメイン・Verifier 否定を担保）、`e2e-compose`（`hermetic-e2e` + `wan-host-e2e`）がすべて緑
- [x] 典型フレーム（例: 16 / 128 / 1024 エンティティ）で旧 Protobuf デルタ vs 新 FlatBuffers デルタのシリアライズ＋署名＋検証＋デコード時間・ワイヤサイズ・アロケーション回数を計測し、結果を PR 本文またはスライスへ記録する
- [x] `architecture/` 正本（および必要に応じ `protocol/peer-delivery.md`）を同一 PR で更新する:
  - [`protocol.md`](../../../0_doc/architecture/protocol.md)（新 `PROTOCOL_PIN`・`FrameDelta` FlatBuffers 契約・`…/snapshot` との分離）
  - [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md)（ドメイン分離外側署名・Verifier 境界）
  - [`current/07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md)・[`current/09_client_workspace.md`](../../../0_doc/architecture/current/09_client_workspace.md)・[`current/10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)・[`current/11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md)
- [x] `cargo fmt` / `clippy -D warnings` / 全関連テスト / `check-pr-hygiene.sh`（各変更ファイル 500 行以下）がすべて緑

## マイクロベンチマーク実測結果（`--release`）

実行コマンド: `cargo test --release --manifest-path protocol/Cargo.toml --test frame_delta_bench -- --ignored --nocapture`

| entities | codec | plain_bytes | aead_bytes | tx_us | rx_us | total_us | allocs/frame |
|---:|:---|---:|---:|---:|---:|---:|---:|
| 16 | Protobuf | 1507 | 1547 | 23.82 | 35.52 | 59.33 | 26.0 |
| 16 | FlatBuffers | 1944 | 1984 | 23.65 | 36.14 | 59.79 | 0.0 |
| 128 | Protobuf | 11252 | 11292 | 76.24 | 84.62 | 160.86 | 29.0 |
| 128 | FlatBuffers | 13592 | 13632 | 72.20 | 66.48 | 138.68 | 0.0 |
| 1024 | Protobuf | 90100 | 90140 | 470.32 | 418.54 | 888.85 | 32.0 |
| 1024 | FlatBuffers | 106776 | 106816 | 482.37 | 310.99 | 793.36 | 0.0 |

- 両者ウォームアップ＋事前構築入力の対称条件で、送受信ヒープアロケーション: 毎フレーム 26〜32 回 → **0.0 回**
- 1024 エンティティ時の受信（AEAD 復号＋ドメイン＋署名検証＋Verifier）: **418.54 µs → 310.99 µs（-25.7%）**、128 エンティティ時も受信 **-21.4%**・往復 **-13.8%**
- ワイヤサイズ: 固定長 `struct` 配列（104B/entity）のトレードオフで +18〜29%（`MAX_FRAME_BYTES = 256 KiB` 内に収束）

## 主変更境界

- `protocol/src/{frame_tick.rs,demo_scene_vector.rs,lib.rs}` · `protocol/testdata/demo_scene_seal.json` · `protocol/tests/render_frame_pin_compat.rs` · `protocol/peer-delivery.md`
- `world-server/config/config.exs` · `world-server/lib/world/demo_scene_vector.ex` · `world-server/test/world/canonical_manifest_test.exs`
- `client/host-server/src/network_worker/publish/`
- `client/app/src/bus/frame/`
- `client/web-guest/src/` · `client/web-guest/tests/host_wire.rs` · `client/web-guest/static/room-guest-wasm.test.mjs`
- `client/trust/src/bin/trust-probe/{hermetic.rs,wan.rs}` · `client/e2e-probe/src/`
- `.workspace/0_doc/architecture/{protocol.md,trust-boundary.md,current/07_protocol.md,current/09_client_workspace.md,current/10_client_app.md,current/11_host_server.md}`

← [s-898](s-898-frame-delta-snapshot-split-and-buffer-reuse.md) · [設計計画書](../../memo/frame-delta-flatbuffers-plan.md)
