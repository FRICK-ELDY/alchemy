---
id: s-1095
slug: ci-headless-wgpu-vulkan-render-tests
status: done
area: [ci, client, docs]
surface: [desktop]
---

# s-1095 — Linux CI におけるヘッドレス `wgpu`（Vulkan 1.4）描画回帰テスト基盤の構築

> 対応 Issue: [#1095](https://github.com/FRICK-ELDY/alchemy/issues/1095)

**届ける結果（体感 1 文）:** GPU がない Linux CI 上でも `wgpu` の実シェーダ実行とオフスクリーン描画結果（ピクセル読み戻し）が PR ごとに自動検証され、黒画面・NaN 汚染・シェーダバインド崩れをマージ前に機械的に検出できる。

根拠: [vrooom-inspired-engine-optimizations-plan.md](../../memo/vrooom-inspired-engine-optimizations-plan.md)（Slice 5）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/app`（`[[bin]]` クレート）直下に独立したテスト専用モジュール **`client/app/src/headless_gpu_tests/`**（`#[cfg(all(test, feature = "headless-gpu-tests"))]`、既定ビルドに影響なし、既存の未結線モジュール `render_wgpu/` 配下の `#![allow(dead_code)]` には置かない）を新設し、ウィンドウ・WSI なしで内部描画パイプラインを直接呼び出し `wgpu` オフスクリーン `Texture` へ描画・ピクセル読み戻しする自動検証ハーネスを追加する | 実機 GPU ベンダー固有ドライバの性能ベンチマークや 90Hz VR フレームタイム保証 |
| 検証対象として最低限以下をカバーする: ① `shader_toon.wgsl`（lilToon コア＋アウトライン＋Alpha モード）のパイプライン生成＆描画、② `Dual-AST` 生成 WGSL（`s-1049`）の実描画＆動的パラメータ更新、③ `gateway_scene`（錬成の庭）および `SpatialLensGpu` / UIX プリミティブ（`OutlinedArc` 等）のオフスクリーン描画と色・非 NaN・非全黒アサーション | 厳密な 1-ULP 単位のプラットフォーム横断ピクセル完全一致（ソフトウェアラスタライザ間での許容誤差ベース検証とする） |
| GitHub Actions Linux ランナー上で、OS パッケージ由来で安定運用可能な **Mesa Lavapipe** を基準バックエンドとして必須ヘッドレス描画テストを実行する。あわせて `google/vrooom` ICD（`libvulkan_vrooom.so` + `VK_DRIVER_FILES` + `VK_EXT_headless_surface`）の比較検証ジョブを設ける場合は、**コミット SHA ピン留め・チェックサム／ソースビルド再現性・外部障害時や CTS 未認証差異で必須 CI を壊さない任意ジョブ隔離**を守り、外部ビルドツール導入が必要なら [`guardrails.mdc`](../../../../.cursor/rules/guardrails.mdc) の承認手順を踏む | 既存のオフライン `wgpu::naga` 検証や clippy / unit test ゲートの削除・緩和、および CTS 未認証ドライバ（`0.0.0.0`）を単独の必須マージブロッカーにすること |
| Windows / macOS / Android 実機 GPU ランナーに依存せず、Linux 標準ランナーのみで再現可能な手順を [ci.md](../../ci.md) へ明文化する | Windows / macOS / Android 実機 GPU ランナーの常設 |

## Phase 構成

### Phase 1: オフスクリーン `wgpu` 描画テストハーネス整備
1. `client/app/src/headless_gpu_tests/` に `wgpu` ヘッドレスアダプタ取得・オフスクリーンレンダーターゲット作成・バッファ読み戻し共通テストヘルパを実装する（`client/` ワークスペースで `--features headless-gpu-tests` により選択実行可能）。
2. `shader_toon.wgsl`・Dual-AST 生成 WGSL・錬成の庭・UIX プリミティブの回帰テストケース（代表ピクセル色範囲・非全黒・`NaN` なし・validation error なし）を実装する。

### Phase 2: Linux CI 統合＆ソフトウェア Vulkan ICD（Lavapipe 基準 / VROOOM 比較）検証
1. GitHub Actions Linux ワークフローに Mesa Lavapipe 実行環境を組み込み、Phase 1 のヘッドレス描画テストを自動実行する。
2. `google/vrooom`（コミット SHA 固定ソースビルドによる `libvulkan_vrooom.so` + `VK_DRIVER_FILES`）と Mesa Lavapipe の双方でテスト結果・実行時間・安定性を比較記録し、必須 CI ゲート（Lavapipe）と任意比較ジョブ（VROOOM）の役割分担を確定する。

## 完了条件

- [x] `client/app/src/headless_gpu_tests/` にウィンドウ非依存の `wgpu` オフスクリーン描画＋ピクセル読み戻しテストハーネスが実装され、リポジトリルートから `cargo test --manifest-path client/Cargo.toml -p client --features headless-gpu-tests`（または `client/` ディレクトリで `cargo test -p client --features headless-gpu-tests`）で実行できる
- [x] `shader_toon.wgsl`・Dual-AST 生成 WGSL・錬成の庭・UIX プリミティブの最低 4 系統で、実パイプライン生成・描画・ピクセル検証テストが緑
- [x] Linux CI ワークフロー（`.github/workflows/`）上で GPU なし環境からヘッドレス描画テストが安定通過し、意図的に壊したシェーダ／バインドで fail-closed に落ちることを確認する
- [x] Lavapipe とコミット SHA ピン留めした `google/vrooom` ICD での比較検証結果（対応範囲・実行時間・既知差異）を本スライスに記録する
- [x] [ci.md](../../ci.md) および必要な `architecture/current/10_client_app.md`・`architecture/client.md` を確認し、構成・保証が変わる箇所を同一 PR で更新する
- [x] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## Lavapipe vs `google/vrooom` ICD 実測比較（Linux CI `ubuntu-latest`）

計測条件: GitHub Actions `ubuntu-latest`（Ubuntu 26.04 LTS / Vulkan Loader `1.4.341` / `wgpu 24`、`cargo test -p client --features headless-gpu-tests headless_gpu_tests -- --test-threads=1`）。

| バックエンド | 取得・設定 | `vulkaninfo` 認識デバイス | テスト結果 | 実行時間 | 既知差異・役割分担 |
|:---|:---|:---|:---|:---|:---|
| **Mesa Lavapipe**（`rust-headless-gpu-test`） | OS パッケージ `mesa-vulkan-drivers`（`/usr/share/vulkan/icd.d/lvp_icd*.json` 自動検出、Ubuntu 26.04 では `lvp_icd.json`） | `llvmpipe (LLVM 22.1.2, 256 bits)` / `Mesa 26.2.4` | **10 / 10 passed**（Toon 9 バリアント・Opaque+Outline・Cutout/Transparent・NaN・破損 WGSL/未設定バインド fail-closed、Dual-AST、錬成の庭、`SpatialLensGpu`） | テスト本体 **1.89s**（ビルド込み `2m33.8s`、ジョブ全体 `3m33s`） | **必須 CI ゲート（`ci-gate` 連携）** として確定。OS パッケージ由来で再現性が高く、全 4 系統＋異常系 fail-closed が安定通過 |
| **`google/vrooom` ICD**（`rust-headless-gpu-vrooom`） | コミット SHA `cf2c4ab843e73f35e0e6b9fbb77a34255262ed87` 固定ソースビルド（`cargo build --release -p vrooom-icd`、`VK_DRIVER_FILES` 指定、`ALCHEMY_HEADLESS_WGPU_ALLOW_NONCOMPLIANT=1`、`actions/cache@v4` キャッシュ対象） | `VROOOM (Vulkan Rust Out-of-Order Machine, W=64)`、`apiVersion = 1.4.369`、`conformanceVersion = 0.0.0.0`、`VK_EXT_headless_surface` 公開 | **10 / 10 passed**（Toon 9 バリアント・Opaque+Outline・Cutout/Transparent・NaN・破損 WGSL/未設定バインド fail-closed、Dual-AST、錬成の庭、`SpatialLensGpu`） | テスト本体 **2.73s**（ICD 初回ビルド約 `2m10s`、キャッシュヒット時はさらに短縮） | **任意比較ジョブ（`continue-on-error: true`、非ブロッカー）** として維持。`conformanceVersion = 0.0.0.0` のため `wgpu 24` 既定ではアダプタが隠蔽されるが、比較ジョブ限定で `InstanceFlags::ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER` を許可することで全 10 テストが通過。CTS 未認証ドライバのため単独ゲート化はせず、Lavapipe との相互検証に利用 |

> ローカル実機参考値（Windows / Vulkan 実機 GPU）でも同一コマンドで **10 / 10 passed** を確認済み。

## 主変更境界

- `.github/workflows/`（ヘッドレス `wgpu` 描画テストジョブ追加）
- `client/app/Cargo.toml`（`headless-gpu-tests` feature 追加）
- `client/app/src/main.rs`（`#[cfg(all(test, feature = "headless-gpu-tests"))] mod headless_gpu_tests;` 結線）
- `client/app/src/headless_gpu_tests/`（ヘッドレス `wgpu` オフスクリーン描画回帰テスト群）
- [ci.md](../../ci.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`client.md`](../../../0_doc/architecture/client.md)

← [設計計画書](../../memo/vrooom-inspired-engine-optimizations-plan.md)
