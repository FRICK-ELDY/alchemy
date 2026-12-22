---
id: s-982
slug: crystal-touch
status: done
area: [client, docs]
surface: [desktop]
depends_on: [s-981, s-976]
---

# s-982 — 結晶タッチと最初の足場出現（crystal-touch）

> 対応 Issue: [#982](https://github.com/FRICK-ELDY/alchemy/issues/982)

**届ける結果（体感 1 文）:** ログイン前でも庭の結晶を一度押すだけで最初の足場が現れ、世界を変えられる手応えをすぐ体験できる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§2・§4・§6）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（C. 最初から触れる庭）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 庭専用の可視領域で結晶を指す（ホバー変化）・押す・足場が一つ現れる・やり直す操作を提供する | ドラッグ配置による橋の完成（[s-983](s-983-crystal-bridge.md)） |
| フォーカス中のキーボード操作でも同じ結果を得られる | 画面全体を透明な押下対象にすること |
| 入力欄・モーダル・警告・メニューを庭より優先し、同じクリックで接続・視点ロック・共有編集を起こさない | 庭の状態の永続化や共有ワールドへの持ち出し |

## 完了条件

- [x] `T_touch`（結晶操作可能まで）と入力から最初の視覚変化までの反応時間を計測し、暫定目標（`T_touch - T_menu <= 250ms`、反応 `<= 100ms`）と実測値を記録する
- [x] オフラインでも足場が現れること、同じクリックで接続・視点ロック・共有編集が起きないこと、リサイズ後も結晶の描画位置と hit が一致することをテストで固定する
- [x] モーダル・入力欄・警告が庭入力より優先されることを確認する
- [x] [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) を同一 PR で更新する
- [x] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #982`

## 計測手順と実測値（2026-12-22 実測）

### 基準機・実行条件

| 項目 | 条件 |
|:---|:---|
| OS | Windows 10/11 (win32 10.0.26300) |
| CPU | AMD Ryzen 9 7950X 16-Core Processor |
| GPU | NVIDIA GeForce RTX 4090（Vulkan / wgpu 24.0.5） |
| ビルド | `cargo build -p client --manifest-path client/Cargo.toml --release`（`ALCHEMY_FORCE_DESKTOP=1`） |
| 計測条件 | 初回相当（空 `ALCHEMY_CLIENT_PREFS_DIR`、`ALCHEMY_BOOT_TIMING_EXIT_AFTER_MENU=1`、`ALCHEMY_BOOT_TIMING_JSON`）、ウォームアップ 1 回後に **n = 10 回** |

### 実測結果（`n = 10` 実測、単位: ms）

| 指標 | 区分 | 暫定目標 | p50 | p95 | 最悪 | 判定 |
|:---|:---|---:|---:|---:|---:|:---|
| `T_menu − T0` | 実測（`boot_timing` JSON） | ≤ 2,000 ms | 909.98 | 1,283.88 | 1,283.88 | 達成 |
| `T_touch − T0` | 実測（`boot_timing` JSON） | — | 909.98 | 1,283.88 | 1,283.88 | 達成 |
| `T_touch − T_menu` | 実測（`boot_timing` JSON） | ≤ 250 ms | 0.000 | 0.000 | 0.000 | 達成（同一初回フレームで操作可能） |
| 庭＋メニュー 1 フレーム描画＋present（`first_render`） | 実測（`boot_timing` JSON） | — | 2.367 | 2.609 | 2.609 | — |
| 入力→最初の視覚変化（反応時間、60 Hz VSync 1 周期＋`first_render` 上限推算） | 推算（実機操作時は `gateway_scene_reaction:` で実測出力） | ≤ 100 ms | ≤ 19.1 | ≤ 19.3 | ≤ 19.3 | 達成見込み（実フレーム描画は 2.61 ms 以下） |

- `T_touch` は `BootTiming::mark_touch_ready_at` により初回描画フレームの present 完了時点で `T_menu` と同一単調時計（`T0`）・同一 `Instant` に記録される（GPU フォールバック時は未記録 `None`/`null` のまま、`0` 秒扱いなし）。
- 入力から最初の視覚変化までの反応時間は `GardenInteractionState::on_pointer_move` / `on_pointer_button` / `on_keyboard_action` の状態変化時点で開始し、直後の `DesktopGpu::render` present 完了時に `complete_visual_change` で確定して `gateway_scene_reaction:` へ出力する（事前確保済み uniform バッファの再利用によりフレーム間アロケーション 0；フォーカス喪失・カーソル離脱・モーダル介入時は未完了計測を破棄）。

## 主変更境界

- `client/app/src/gateway_scene/{mod,scene,lifecycle,gpu,hit_test,interaction,tests,interaction_tests}.rs`
- `client/app/src/boot_timing/tracker.rs`
- `client/app/src/surface/desktop/{mod,run,gpu/renderer,winit_handler/{mod,garden_input,pointer,keyboard,lifecycle,redraw}}.rs`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-981](s-981-local-garden.md) / [s-976](s-976-responsive-welcome.md) · 次: [s-983](s-983-crystal-bridge.md)
