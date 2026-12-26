# 依存監査メモ — `fearless_simd`（2026-12-26）

> 対象スライス: [s-1096](../../roadmap/slices/world-editing/s-1096-portable-simd-audio-and-physics.md) · Issue [#1096](https://github.com/FRICK-ELDY/alchemy/issues/1096)
> 人の承認対象（[`guardrails.mdc`](../../../.cursor/rules/guardrails.mdc)・新規 Cargo 依存）。
> 前回エージェントが Issue に要点を残し実装を停止したあと、本ファイルは作業ツリーに残っていなかったため、公開クレート情報と現行ツリーを再監査して再配置した。

## 対象

| パッケージ | 状態 | 用途 |
|:---|:---|:---|
| `wide` 0.7 | workspace 承認済み（2026-11-14）だが **現行ソースから未使用** | 旧 `sim_pages/inertia.rs`（s-1122 で引退）向け SoA SIMD |
| `fearless_simd` 1.4.0 | Phase 0 時点は未導入。承認後に workspace へ導入済み | 音声ミキサー・リミッタ、shared-sim の AABB merge |

Phase 0 時点では `client/shared-sim/Cargo.toml` が `wide` を宣言していたが、`*.rs` からの `wide::` 参照は 0 件だった。承認後に workspace / `shared-sim` から `wide` 宣言を外した。

## 比較

| 観点 | `wide` 0.7 | `fearless_simd` 1.4.0 |
|:---|:---|:---|
| ライセンス | Zlib OR Apache-2.0 OR MIT | Apache-2.0 OR MIT（`client/deny.toml` 許可集合内） |
| 推移依存 | あり（版による） | コアは **ゼロ依存**。`fearless_simd_macros` は任意で、本スライスでは導入しない |
| Safe API | Safe SIMD 型 | 公開 API は Safe。内部 `unsafe` はクレート側に閉じる |
| `forbid(unsafe_code)` | 呼び出し側は維持可 | 呼び出し側は維持可（我々のクレートに `unsafe` を書かない） |
| NaN パリティ | `min`/`max` の NaN 扱いは実装依存になり得る | `min_precise` / `max_precise`（片方だけ NaN なら非 NaN を選ぶ） |
| wasm32 | スカラー／SIMD は版依存 | **simd128 なしはスカラー fallback**。承認どおり CI に simd128 は足さない |
| NEON / AVX2 | 対応 | aarch64 は NEON 基線、x86-64 は実行時ディスパッチ（SSE2〜AVX2。AVX-512 は必須にしない） |
| MSRV | 本リポジトリ既存 | **1.89**。ローカル / CI は stable（監査時点 rustc 1.99） |
| 現行利用 | 宣言のみ | これから導入 |

## `audio-core` 契約

現行: `#![forbid(unsafe_code)]`・**外部依存なし**（`client/audio-core/Cargo.toml`・`09_client_workspace.md`）。

採択方針（下記承認）: **既定は依存ゼロを維持**し、optional feature `simd` のときだけ `fearless_simd` をリンクする。本番ミックス経路（`voice-bus`）と GUI（`app`）は `simd` を有効化する。

## `shared-sim` 契約

既に複数の外部依存がある。`wide` を外し、常時 `fearless_simd` に置き換える。`#![forbid(unsafe_code)]` は維持する。

## wasm32 / Android

- Web Guest の wasm32 ビルドは simd128 なしでも `fearless_simd` のスカラー fallback でコンパイルできることを要求する。
- Quest 向け `aarch64-linux-android` の `shared-sim` check は NEON 基線で通ること。

## 推奨（承認対象）

1. SIMD クレート: **`fearless_simd` 1.4.0 を新規導入**
2. `wide`: **引退**（workspace / `shared-sim` から削除。`retires: [wide]`）
3. `audio-core`: **既定依存ゼロ + optional `simd`**
4. wasm32: **スカラー fallback で足りる**（CI に simd128 を追加しない）

## 人間承認

- 2026-12-26、Issue #1096 でリポジトリ所有者が推奨案に対し **「承認します。」** と記録した。
- これにより Phase 1 / 2 の実装と `fearless_simd` 追加が許可された。
- 承認範囲外: `fearless_simd_macros` の追加、wasm simd128 の CI 必須化、`audio-core` の常時外部依存化。

## リリースマイクロベンチ（2026-12-26 · Windows x86-64 · rustc 1.99.1）

計測: `cargo test -p alchemy-audio-core --release --features simd --lib -- --ignored --nocapture microbench` および default / `alchemy-shared-sim` 同様。単位は 1 回あたり。

| 経路 | SIMD / dispatch | スカラー参照 | 備考 |
|:---|---:|---:|:---|
| mix 960（1 peer accumulate） | 461 ns | 543 ns | `simd` feature |
| `Mixer::mix_frame` 16 peers | 8748 ns | 20719 ns（default feature） | 本番ミックスホットパス。約 2.4 倍 |
| limiter apply+clamp 960 | 161 ns | 85 ns | 単体はスカラーが速い。フレーム全体では mix が支配 |
| distances_batch 256 peers | 186 ns | 146 ns | AoS gather。本番はスカラー |
| AABB overlap | 2.1 ns | 1.4 ns | 単発 SIMD が遅いので本番 overlap はスカラー |
| AABB merge | 1.9 ns | 5.6 ns | 約 2.9 倍。本番 merge は SIMD |

AVBD 並進 4 幅 SIMD は gather 込みでスカラーより遅かったため、本番 `predict` はスカラーのまま。選定ホットパスは AABB merge。

Desktop x86-64 および wasm32（shared-sim / audio-core `--features simd` / web-guest）の release ビルドは成功。ローカル `aarch64-linux-android` check は NDK clang 不在で未実施（CI の既存 job に委譲）。

## 非保証

- クロスアーキテクチャの bit-identical 物理決定論
- AVX-512 / SVE / FP16 の必須化
- wasm ブラウザが simd128 を持つこと
- 全カーネルがスカラーより速いこと（limiter / distance batch / AABB overlap の単体計測）
- AVBD / XPBD 積分の SIMD 化
