---
id: s-1096
slug: portable-simd-audio-and-physics
status: done
area: [audio, shared-sim, docs]
surface: [desktop, vr, web]
retires: [wide]
---

# s-1096 — ポータブル SIMD（`fearless_simd`・NEON/AVX2 パリティ規約）の音声ミキサー・物理ホットパス導入

> 対応 Issue: [#1096](https://github.com/FRICK-ELDY/alchemy/issues/1096)

**届ける結果（体感 1 文）:** 同時発話人数が増えたときの音声ミキシング・リミッタ処理や、多数オブジェクトの物理・空間計算が、Windows（x86-64 AVX2）と ARM64（Android XR / Apple Silicon NEON）の両方で安全かつ一貫した数値挙動のまま高速に動作する。

根拠: [vrooom-inspired-engine-optimizations-plan.md](../../memo/vrooom-inspired-engine-optimizations-plan.md)（Slice 6）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| **Phase 0（必須評価・承認ゲート）**: ① すでに `client/shared-sim/Cargo.toml` に導入済みの Safe SIMD クレート `wide`（`sim_pages/inertia.rs`）と新規候補 `fearless_simd` の比較評価（`wide` 継続拡張 vs `fearless_simd` へ一本化［置換時は本スライスへ `retires` と引退条件を追記］）、② `client/audio-core/` の現行「外部依存なし（no external dependencies）」契約（`client/audio-core/Cargo.toml`・`09_client_workspace.md`）を維持したまま optional `simd` feature 化するか契約改定するかの境界判断、③ `fearless_simd` 採択時の依存監査（ライセンス・推移依存・`unsafe` 範囲・`forbid(unsafe_code)` 互換・`wasm32` 挙動・MSRV）を `.workspace/0_doc/evaluation/` に記録し、人間の明示的な承認を得てから実装へ進む（[`guardrails.mdc`](../../../../.cursor/rules/guardrails.mdc) 準拠） | 人の承認なしでの新規依存追加、既存 `wide` との無方針な二重依存放置、または手書き `core::arch` イントリンシクスへの全面依存 |
| `client/audio-core/`（ミキサー・ハードリミッタ・距離減衰）および `client/shared-sim/`（AVBD/XPBD・空間クエリのホットパス）へ承認済みポータブル SIMD カーネルを導入し、ホットパス割り当てゼロおよび `audio-core` の `#![forbid(unsafe_code)]` 契約を維持する | Opus コーデックや OS デバイス I/O（`audio-io`）の置換 |
| `google/vrooom` 由来のクロスアーキテクチャ安全規約を徹底する: ① ARM64 NEON と x86-64 の NaN 挙動差を防ぐため浮動小数点クランプは `.max_precise()` / `.min_precise()`（または同等の NaN 決定論演算）を使用、② 外部バッファからの未アライン `&[u32]`/`&[f32]` 変換禁止、③ スカラー参照実装との等価性（許容 ULP・`NaN`/`±Inf`/端数長テール処理）を単体テストで固定 | AVX-512 専用最適化や SVE/FP16 拡張の必須化 |
| Web Guest（`wasm32`）ビルド経路でもスカラー／ポータブルフォールバックで破綻なくコンパイル・テスト通過することを保証する | クロスアーキテクチャの bit-identical 物理決定論 |

## Phase 構成

### Phase 0: 既存 `wide` 比較・依存監査・`audio-core` 契約判断（実装着手前の人間承認ゲート）
1. `client/shared-sim` 既存の `wide` と `fearless_simd` の機能・ARM64 NEON NaN パリティ・`wasm32` 互換・推移依存を比較し、依存監査レポートを `.workspace/0_doc/evaluation/deps-audit-fearless-simd-*.md` として作成する。
2. `client/audio-core/` の「外部依存なし」契約（`client/audio-core/Cargo.toml`・`09_client_workspace.md`）の扱い（例: 既定は依存ゼロ維持＋optional `simd` feature、または契約改定して保証文書を同時更新）を明記し、人間の承認を取得する。
3. 採択結果に応じて必要なら `retires`（例: `wide` 引退時）を本スライス frontmatter へ追記する。不承認時は `deferred` とし実装へ進まない。

**Phase 0 結果（2026-12-26）:** 監査は [`deps-audit-fearless-simd-2026-12-26.md`](../../../0_doc/evaluation/deps-audit-fearless-simd-2026-12-26.md)。Issue #1096 で所有者が推奨案を承認（`fearless_simd` 1.4.0 導入、未使用 `wide` 引退、`audio-core` は既定依存ゼロ + optional `simd`、wasm32 はスカラー fallback）。

**`wide` 引退条件:** workspace / `shared-sim` から `wide` 宣言と参照が消え、`fearless_simd` が音声・空間ホットパスの正本になった時点で完了。目標レビュー期日: 本スライス PR マージ時。

### Phase 1: `audio-core` 音声ミキサー・リミッタ SIMD 化
1. 複数ストリームの加算ミックス・距離減衰ゲイン適用・ハードリミッタへ承認済みポータブル SIMD カーネルを導入する。
2. 48 kHz / 20 ms（960 サンプル）フレーム・端数長・`NaN`/`Inf`・クリッピング境界のスカラー一致テストとベンチマークを追加する。

**Phase 1 選定:** ミックス accumulate / master とリミッタ sanitize・gain apply。距離バッチ SIMD は x86-64 release でスカラーより遅かったため本番はスカラー。`spatialize` の減衰式は `powf` を含むスカラーのまま（監査メモの計測表）。

### Phase 2: `shared-sim` 物理／空間ホットパス SIMD 化
1. プロファイルに基づき、AVBD / XPBD のバッチ積分・距離制約または空間クエリの最も効果の高いホットパスへ承認済みポータブル SIMD カーネルを適用する。
2. スカラー版との等価テスト・NEON/x86-64 NaN パリティテスト・ベンチマークを追加する。

**Phase 2 選定:** 空間 `Aabb::merge`。`Aabb::overlaps` と AVBD 並進の SIMD は x86-64 release でスカラーより遅かったため本番はスカラーのまま（監査メモの計測表）。

## 完了条件

- [x] Phase 0: `.workspace/0_doc/evaluation/` に `wide` 比較・`audio-core` 依存境界方針を含む依存監査レポートが作成され、人間の承認記録が得られている
- [x] Phase 1: `client/audio-core/` のミキサー・リミッタ・減衰パスが `#![forbid(unsafe_code)]`・ゼロアロケーションを維持したまま SIMD 化され、スカラー参照実装との一致テスト（端数長・`NaN`/`±Inf`・NaN パリティ境界含む）が緑
- [x] Phase 2: `client/shared-sim/` の選定ホットパスが SIMD 化され、既存物理・空間全テストおよびスカラー一致テストが緑
- [x] Desktop（x86-64）および `web-guest`（`wasm32` 経路）のビルドが通り、リリースビルドのマイクロベンチマークで改善結果を記録する
- [x] `architecture/current/{09_client_workspace.md,12_shared_sim.md}` および保証表 `architecture/client.md`（特に `audio-core` の外部依存契約変更がある場合）をコードと同じ PR で更新する
- [x] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `.workspace/0_doc/evaluation/`（Phase 0 依存監査・比較レポート）
- `client/audio-core/src/`（ミキサー・リミッタ・減衰カーネル）
- `client/shared-sim/src/`（物理・空間ホットパス）
- `client/Cargo.toml`・各クレート `Cargo.toml`（Phase 0 承認後のみ）
- [`09_client_workspace.md`](../../../0_doc/architecture/current/09_client_workspace.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md) · [`client.md`](../../../0_doc/architecture/client.md)

← [設計計画書](../../memo/vrooom-inspired-engine-optimizations-plan.md)
