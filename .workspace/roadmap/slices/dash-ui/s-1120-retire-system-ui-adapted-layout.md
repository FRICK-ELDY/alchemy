---
id: s-1120
slug: retire-system-ui-adapted-layout
status: planned
area: [app]
surface: [desktop, vr]
depends_on: [s-1119]
retires: [system_ui/AdaptedLayout]
---

# s-1120 — Dash 残タブ／モーダル UIX 完了と `system_ui/AdaptedLayout` 引退削除

> 対応 Issue: [#1120](https://github.com/FRICK-ELDY/alchemy/issues/1120)  
> 親計画: [foundation-hardening-and-retirement-plan.md](../../memo/foundation-hardening-and-retirement-plan.md) · 参照: [alchemy-uix-plan.md](../../memo/alchemy-uix-plan.md) §8 · [s-1119](s-1119-world-ui-phase-b-widgets-and-first-tabs.md)

**届ける結果（体感 1 文）:** Dash の全画面・オンボーディング・確認モーダルが `world_ui` UIX へ一本化され、`system_ui/` 配下から旧 `AdaptedLayout` / `PageViewBuilder` 並走系統が完全に消えて Dash UI 保守境界が単一になる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 残りの Dash タブ（`worlds` / `inventory` / `home`）・`chrome`・オンボーディング画面・確認モーダルを `UiAction` 境界を維持したまま `world_ui` UIX へ完全移行する | `DashState` や `UiAction` の業務ロジック・接続前確認（`s-966`/`s-1101`）・運営状態隔離（`s-965`）契約の変更 |
| `client/app/src/system_ui/` 配下から `AdaptedLayout`・`AdaptedViewBuilder`・`PageViewBuilder` および旧 Dash 用ブリッジ（`ui_bridge.rs` 内の旧アダプタ）の参照をゼロにして `PageViewBuilder` 等 Dash 専用旧実装を削除する | Dash 外ツール・非 Dash オーバーレイ（`spatial_lens/`・`code_editor/`・`node_browser/`・`surface/desktop/hud_{help,toast}.rs`・`virtual_keyboard/paint.rs`・`nameplate/mod.rs`・`ime_candidates.rs`・`system_ui/overlay_ime.rs`）の UIX 移行（これらが使う共有描画プリミティブはビルドを壊さず共有モジュールへ隔離・残置し、後続スライスで段階移行する） |
| Desktop / XR 両方で全タブ遷移・検索／入力・サムネイルカード・権限不足時ガード・ログアウト／接続切替時の画面状態リセットが既存と同等であることを検証する | Web Guest の DOM UI、新規ビジュアルリデザイン、新規外部クレート追加 |

## 引退条件と目標レビュー期日

- **引退対象**: `system_ui/AdaptedLayout`（`client/app/src/system_ui/` 配下の Dash / オンボーディング / モーダルにおける `AdaptedLayout`・`AdaptedViewBuilder`・`PageViewBuilder` 並走系統）
- **引退条件（[alchemy-uix-plan.md](../../memo/alchemy-uix-plan.md) §8.2 準拠）**:
  1. `settings` / `exit` / `room`（`s-1119`）に加え、`worlds` / `inventory` / `home` / `chrome` / オンボーディング / モーダルがすべて `world_ui` UIX で稼働していること。
  2. Desktop / XR 両方の UI 操作・権限ガード・サムネイル表示・状態リセットの既存テストが緑であること。
  3. `client/app/src/system_ui/{dash/,dash_panel/}`（残置する共有描画モジュール本体および非 Dash の `overlay_ime.rs` を除く）および Dash パネル呼び出し側の `surface/` から `AdaptedLayout` / `AdaptedViewBuilder` / `PageViewBuilder` 参照がゼロであり、Dash 専用の旧ビルダー・ブリッジが削除されていること（Dash 外ツール・非 Dash オーバーレイ向け `paint/` プリミティブは隔離維持してビルドを壊さない）。
- **目標レビュー期日**: **`2027-06-30`**（期日までに条件未達の場合は延期理由と新期日を親計画へ明記する）。

## 完了条件

1. `worlds`（外部案内スタブ／連合表示含む）・`inventory`・`home`・`chrome`・オンボーディング（Welcome / Picker / Auth / Step1）・確認モーダルを `world_ui` UIX へ移行し、`UiAction` 発火とレスポンシブ／XR 表示を検証する。
2. `client/app/src/system_ui/` の Dash / オンボーディング / モーダル側および `dash_panel/` から `AdaptedLayout` / `AdaptedViewBuilder` / `PageViewBuilder` 参照を除去して Dash 専用旧コード・`PageViewBuilder` を削除し、他ツール・非 Dash オーバーレイ（`spatial_lens/`・`code_editor/`・`node_browser/`・`hud_help.rs`・`hud_toast.rs`・`virtual_keyboard/paint.rs`・`nameplate/mod.rs`・`ime_candidates.rs`・`system_ui/overlay_ime.rs`）が依存する最小描画プリミティブのみ共有モジュールへ隔離してビルド破損ゼロであることを確認する（`rg "AdaptedLayout|AdaptedViewBuilder|PageViewBuilder" client/app/src/system_ui/dash client/app/src/system_ui/dash_panel` が 0 件）。
3. 接続切替・ログアウト時の `scope_epoch` クリアおよびサムネイル／入力バッファの残留ゼロを Desktop / XR 双方のテストで確認する。
4. `cargo test -p client` および `cargo clippy --all-targets -- -D warnings` が緑である（テスト削除・無効化で緑にしない）。
5. [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) と [alchemy-uix-plan.md](../../memo/alchemy-uix-plan.md) を実コードへ同期する。

## 主変更境界

- `client/app/src/system_ui/{dash/,dash_panel/,ui_bridge.rs,paint/}`（Dash 旧経路削除＋他ツール向け最小共有描画プリミティブ隔離）
- `client/app/src/world_ui/`・`client/app/src/surface/xr/`
- `.workspace/0_doc/architecture/current/10_client_app.md`・`.workspace/roadmap/memo/alchemy-uix-plan.md`

← [親計画](../../memo/foundation-hardening-and-retirement-plan.md) · [目次](../../README.md)
