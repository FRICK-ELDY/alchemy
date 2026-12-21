---
id: s-897
slug: frame-delta-flatbuffers-protocol
status: done
area: [protocol, ci]
surface: [desktop, vr, web]
---

# s-897 — FlatBuffers `FrameDelta` スキーマ・外側署名エンベロープ・ゼロコピーデコード基盤（`protocol`）

> 対応 Issue: [#897](https://github.com/FRICK-ELDY/alchemy/issues/897)

**届ける結果（体感 1 文）:** `alchemy-protocol` に 60Hz フレームデルタ専用の FlatBuffers 契約（固定長 `struct` 配列・ドメイン分離付き外側 64B Ed25519 署名・Verifier＋上限検査・ゼロアロケーション検証テスト）が既存 Protobuf と並存して整備され、切替前に安全性とゼロコピー性能を単体で実証できる。

根拠: [frame-delta-flatbuffers-plan.md](../../memo/frame-delta-flatbuffers-plan.md)（Slice 1）

---

## 着手前ゲート（Guardrails）

実装着手前に以下の人間承認が必要（[計画書 §5](../../memo/frame-delta-flatbuffers-plan.md#5-着手前ゲートguardrails人間承認事項)）:

- 新規依存 `flatbuffers`（`Apache-2.0`）追加および `client/`・`wt-gateway/`・`relay-agent/` の `Cargo.lock` / `deny.toml` 整合の承認
- `protocol/src/lib.rs` の `#![forbid(unsafe_code)]`（`forbid-unsafe-roots` CI ゲート）との両立方式（方式 1: 生成コード専用 `Apache-2.0` クレート分離 vs 方式 2: 完全 Safe な固定長ゼロコピービュー代替）の採択
- 方式 1 採択時の `.fbs` コード生成方式（案 A: `flatc --rust --rust-module-root-file` による 500 行以下分割コミット＋CI 差分ゼロ検証 vs 案 B: `build.rs` `OUT_DIR` 生成）の採択

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `protocol/fbs/frame_delta.fbs`（`EntityPose` 104B・`VisualOverride` 24B の 8B 相対アライン固定長 `struct` 配列、`file_identifier "ALFD"`）と Rust バインディングを `Apache-2.0` 境界・`protocol/src/lib.rs` の `#![forbid(unsafe_code)]` を維持したまま提供する | `SceneSnapshot`・`SceneManifest`・`InputEvent`・`AudioFrame` 等の FlatBuffers 化 |
| ドメイン分離付き外側署名エンベロープ `[host_sig(64B) || domain_hdr(8B) || fb_payload]` によるゼロコピー Ed25519 署名／検証（`clone`・再シリアライズなし、検証前に `domain_hdr` 一致を fail-closed 強制）を提供する | 既存 `RenderFrame`（Protobuf）の削除および `PROTOCOL_PIN` のバンプ（[s-899](s-899-frame-delta-flatbuffers-cutover.md)） |
| `flatbuffers::root_with_opts`（明示 `VerifierOptions`）＋`file_identifier`＋既存 `decode_limits`（`MAX_FRAME_BYTES`・`MAX_FRAME_UPSERTS`・`MAX_FRAME_REMOVES`・`MAX_VISUAL_OVERRIDES`・`USER_ROOT_SLOTS_MAX`・`holder` 範囲・`is_finite`・非ゼロ quat）をすべて fail-closed 強制する（`root_unchecked` 禁止） | `host-server` / `client/app` / `web-guest` / `trust-probe` / `e2e-probe` のワイヤ送受信切替（[s-899](s-899-frame-delta-flatbuffers-cutover.md)） |
| ウォームアップ後の送受信ホットパス（`FlatBufferBuilder::reset` → ドメイン分離署名 → `seal_into` → `open_into_current_or_prev` → ドメイン＆署名検証 → Verifier 付きゼロコピー読み取り）が 0 ヒープアロケーションであることを `CountingAlloc` テストで固定する | ライブ Zenoh 輸送層（`ZBytes` 内部）や `WorldView` 側のアロケーション削減 |
| ゴールデンテストベクタ（`protocol/testdata/frame_delta/`）および `cargo-fuzz` ターゲット（`decode_frame_delta`）で未信頼入力・改ざん入力に対する耐性を検証する | 長時間ファジングキャンペーン |

## 完了条件

- [x] 着手前ゲート（`flatbuffers` 依存追加・`forbid(unsafe_code)` 両立方式・コード生成方式）の人間承認が記録されている（[#897](https://github.com/FRICK-ELDY/alchemy/issues/897): `flatbuffers` 追加・方式 1 `protocol/fb/`・案 A コミット＋CI 差分ゼロ検証）
- [x] `protocol/src/lib.rs` の `#![forbid(unsafe_code)]` と `.github/workflows/rust-ci.yml` の `forbid-unsafe-roots` ゲートを維持したまま、`protocol/fbs/frame_delta.fbs` および `protocol/src/frame_delta/`（`mod.rs` 配線専用＋encode / verify / decode 責務分割、全 `.rs` ファイル 500 行以下）が追加され、`wasm32-unknown-unknown` ターゲットでもビルドが通る
- [x] `root_unchecked` を一切使用せず、`domain_hdr` 一致・外側 Ed25519 署名検証・`VerifierOptions`・`file_identifier`・`decode_limits`（byte / count / `holder` / finite / 非ゼロ quat）の正常系・異常系（切り詰め・不正ドメインヘッダ・不正オフセット・循環テーブル・上限超過・NaN/Inf・ゼロ quat・署名 1bit 反転）単体テストがすべて緑
- [x] `protocol/tests/frame_hot_path_alloc.rs`（`audio_hot_path_alloc.rs` と同型の `CountingAlloc` テスト）で、ウォームアップ後 200 フレーム連続の送信→受信ホットパスがヒープアロケーション 0 回であることを検証し緑
- [x] `protocol/testdata/frame_delta/` のゴールデンベクタと `protocol/fuzz/fuzz_targets/decode_frame_delta.rs`（シードコーパス・`protocol/fuzz/Cargo.toml`・`.scripts/ci-fuzz.sh` 登録含む）が追加され、`.github/workflows/protocol-ci.yml` で `.fbs` 検証と fuzz スモークが通る
- [x] `PROTOCOL_PIN` と既存 `RenderFrame`（Protobuf）のテスト（`render_frame_pin_compat` 含む）に回帰がない
- [x] `client/`・`wt-gateway/`・`relay-agent/` の `cargo deny check`（`rust-ci.yml` 相当）がすべて緑
- [x] `architecture/current` を同一 PR で更新する: [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md)（`fbs/`・`frame_delta` モジュール・並存位置づけ）
- [x] `cargo fmt` / `clippy -D warnings` / `cargo test` / `check-pr-hygiene.sh` がすべて緑

## 主変更境界

- `protocol/Cargo.toml` · `protocol/fbs/frame_delta.fbs` · `protocol/src/frame_delta/` · `protocol/src/decode_limits/` · `protocol/src/lib.rs`（＋方式 1 採択時の生成コード専用サブクレート `protocol/fb/`）
- `protocol/testdata/frame_delta/` · `protocol/tests/frame_hot_path_alloc.rs` · `protocol/fuzz/Cargo.toml` · `protocol/fuzz/fuzz_targets/decode_frame_delta.rs` · `protocol/fuzz-tools/`
- `.scripts/ci-fuzz.sh` · `.github/workflows/protocol-ci.yml`
- `client/{Cargo.lock,deny.toml}` · `wt-gateway/{Cargo.lock,deny.toml}` · `relay-agent/{Cargo.lock,deny.toml}`（必要時）
- `.workspace/0_doc/architecture/current/07_protocol.md`

← [設計計画書](../../memo/frame-delta-flatbuffers-plan.md) · [s-898](s-898-frame-delta-snapshot-split-and-buffer-reuse.md)
