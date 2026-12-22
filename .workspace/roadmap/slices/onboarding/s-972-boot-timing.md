---
id: s-972
slug: boot-timing
status: done
area: [client, docs]
surface: [desktop, vr]
---

# s-972 — 起動区間計測（boot-timing）

> 対応 Issue: [#972](https://github.com/FRICK-ELDY/alchemy/issues/972)

**届ける結果（体感 1 文）:** 起動からメニュー操作可能・庭操作可能までの区間別時間を分離計測でき、何を待っているかを実測値で判断できる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§4）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（A. 待たせない起動）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| プロセス起動（`T0`）・設定／Vault・運営照合／復元・JWKS・GPU 初期化・初回 present（`T_present`）・メニュー操作可能時点（`T_menu`）を同じ時計で分離計測できる | 起動順の変更や非同期化そのもの（後続 [s-973](s-973-async-world-keys.md)・[s-974](s-974-async-restore.md)） |
| 庭の追加後に `T_touch` も同じ時計で計測できる拡張点を用意する | 外部分析サービス・テレメトリ送信の導入 |
| 欠測を `0` 秒と誤記録しない | 新規依存パッケージの追加 |
| 計測ログに資格情報・入力内容・接続履歴を含めない | |

## 完了条件

- [x] `main.rs`・`surface/desktop/{run,winit_handler/lifecycle,gpu}.rs`・初回入力処理に区間計測ポイントを入れ、`T0` / `T_present` / `T_menu` と各準備区間を分離出力できる
- [x] release ビルドで初回相当・再訪（復元あり）を別々に再現し、通常・オフライン・応答 10 秒保留の条件で計測手順と基準値（端末条件・p50/p95/最悪値・暫定予算 2 秒の採否）を記録する
- [x] 欠測時に `0` 秒扱いしないこと、および出力に資格・入力内容・接続履歴が含まれないことをテストで固定する
- [x] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る
- [x] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #972` を記載する

## 計測手順と基準値（2026-12-22 実測）

### 計測手段

- 起動時（`T_menu` 初回描画完了時・および終了時）に `log::info!` へ構造化 1 行ログ `boot_timing: ...` を出力する（未記録項目は `missing`、絶対に `0` 秒扱いしない）。
- 任意のローカル計測用環境変数:
  - `ALCHEMY_BOOT_TIMING_JSON=<path>`: `BootTimingSnapshot`（schema v1、未記録項目は JSON `null`）をローカルファイルへ出力する。
  - `ALCHEMY_BOOT_TIMING_EXIT_AFTER_MENU=1`: 初回 `T_menu` 描画完了直後にログ／JSON を出力してクリーン終了する。
  - `ALCHEMY_CLIENT_PREFS_DIR=<dir>`: 本番 prefs を汚さず初回相当（空ディレクトリ）と再訪（確認済み `operator_id`＋OS Vault 保存済み refresh）を分離再現する。

### 基準機・実行条件

| 項目 | 条件 |
|:---|:---|
| OS | Windows 10/11 (win32 10.0.26300) |
| CPU | AMD Ryzen 9 7950X 16-Core Processor |
| GPU | NVIDIA GeForce RTX 4090（Vulkan / wgpu 24.0.5） |
| RAM | 63.1 GiB |
| ビルド | `cargo build -p client --release`（sibling `host-server --release` 事前ビルド済み、`ALCHEMY_FORCE_DESKTOP=1`） |
| 初期ウィンドウ解像度 | 960×540（論理サイズ） |
| キャッシュ条件 | GPU シェーダキャッシュ温め済み、各条件 **n = 20 回**（再訪・通常は OS Vault 移行ウォームアップ 1 回後に計測） |
| ネットワーク模擬 | 通常＝ローカルループバック HTTP 即答（`200 OK`、有効な RS256 JWKS＋`/api/v1/operator`＋`/api/v1/auth/refresh`）、オフライン＝未使用ループバックポート接続拒否、10 秒保留＝TCP accept 後 10 秒無応答 |

### 実測結果（`T_menu − T0` および区間 p50、単位: ms）

| 条件 | n | restore / jwks | `T_menu` p50 | `T_menu` p95 | `T_menu` 最悪 | `prefs_vault` p50 | `operator_restore` p50 | `jwks_refresh` p50 | `gpu_init` p50（device / pipe） | `first_render` p50 | Peak WS (MiB) |
|:---|---:|:---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 初回相当 × 通常 | 20 | `skipped` / `ok` | 555.14 | 574.98 | 580.09 | 0.08 | 0.01 | 1.37 | 506.60（488.68 / 18.42） | 0.68 | 281.3 |
| 初回相当 × オフライン | 20 | `skipped` / `err` | 2,602.34 | 2,645.37 | 2,651.92 | 0.08 | 0.01 | 2,037.38 | 518.12（498.66 / 19.11） | 0.66 | 281.3 |
| 初回相当 × 10 秒保留 | 20 | `skipped` / `err` | 2,571.51 | 2,614.86 | 2,624.72 | 0.08 | 0.01 | 2,008.11 | 518.07（498.26 / 18.46） | 0.70 | 281.3 |
| 再訪（復元あり）× 通常 | 20 | `restored` / `ok` | 567.56 | 609.08 | 622.57 | 0.16 | 4.69 | 0.33 | 514.37（496.02 / 18.70） | 1.18 | 282.9 |
| 再訪（復元あり）× オフライン | 20 | `blocked` / `err` | 4,644.26 | 4,678.40 | 4,688.96 | 0.14 | 2,038.41 | 2,028.35 | 525.75（508.04 / 18.65） | 0.70 | 281.5 |
| 再訪（復元あり）× 10 秒保留 | 20 | `blocked` / `err` | 5,590.04 | 5,609.98 | 5,620.77 | 0.14 | 3,008.46 | 2,004.98 | 526.06（508.04 / 18.03） | 0.68 | 281.6 |

- `T_touch` は庭（s-981 / s-982）未導入のため全条件で `null`（欠測、`0` 秒扱いなし）。
- `T_present` は `T_menu` と同一初回フレームで完了（差 < 0.05 ms）。

### 暫定予算（`T_menu − T0` p95 ≤ 2,000 ms）の採否

- **判定: 採択（2,000 ms を維持）**
- 根拠: ネットワーク待ちを除いた基礎コスト（`prefs_vault` + `surface_setup` + `window_create` + `gpu_init` + `ui_initial_rebuild` + `first_render`）は p95 で **約 575〜610 ms** であり、2,000 ms に対して十分な余裕がある。
- 現状で 2,000 ms を超過している全 4 条件（オフライン／10 秒保留）の主因は起動経路上の同期 HTTP 2 箇所（`jwks_refresh` 約 2.0 秒［`JWKS_HTTP_TIMEOUT=2s` または Windows TCP 接続拒否再送］、`operator_restore` 約 2.0〜3.0 秒［`PRE_CONNECT_TIMEOUT=3s`］）と特定できた。後続の [s-973](s-973-async-world-keys.md)・[s-974](s-974-async-restore.md) でこれらを表示経路から外すことで、オフライン・10 秒保留でも p95 ≤ 2,000 ms を達成できる見通し。

## 主変更境界

- `client/app/src/boot_timing/{mod,model,tracker,tests}.rs`
- `client/app/src/main.rs`
- `client/app/src/scene/shared_state/state.rs`
- `client/app/src/surface/desktop/{run,gpu,winit_handler/{lifecycle,redraw,pointer,keyboard}}.rs`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 次: [s-973](s-973-async-world-keys.md)
