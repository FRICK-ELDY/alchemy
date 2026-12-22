---
id: s-975
slug: desktop-viewport
status: planned
area: [client, docs]
surface: [desktop]
depends_on: [x00fa]
retires: [desktop-fixed-dash-canvas]
---

# s-975 — Desktop 可変ビューポートと座標統一（desktop-viewport）

> 対応 Issue: [#975](https://github.com/FRICK-ELDY/alchemy/issues/975)

**届ける結果（体感 1 文）:** ウィンドウの大きさや DPI を変えても、メニューが画面に合わせて組み替わり、表示した位置をそのまま正確に押せる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§1・§5）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（B. 画面に合わせる）· [dash_ui_foundation.md](../dash_ui_foundation.md#7-レスポンシブ)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Desktop の初期ウィンドウサイズを作業領域に収まる寸法から決定し、作成・`Resized`・`ScaleFactorChanged` を単一の寸法更新へ集約する | 既存全 Dash ページのレスポンシブ移植（[s-976](s-976-responsive-welcome.md)〜[s-979](s-979-responsive-dash.md)） |
| 物理 px・OS 倍率・論理 dp・配置矩形を同じスナップショットから描画・ポインター逆変換・クリップ・IME・静的 surface cache へ渡す | 固定板経路の完全削除（全ページ切替後の [s-980](s-980-retire-fixed-desktop-dash.md)） |
| リサイズ連打の再レイアウトを 1 フレーム最大 1 回に抑え、最小化中の 0 サイズでは描画・入力を安全に休止する | XR Dash の可変ビューポート（[s-994](s-994-xr-dash-viewport.md)） |

## 引退条件と目標レビュー期日（`desktop-fixed-dash-canvas`）

- 本スライスで可変ビューポート経路を導入し、未移行ページ向けの固定板境界を明示的に並走させる。
- **引退条件**: 全 Dash ページが可変寸法へ移行し、描画・hit・IME・キャッシュ回帰が通った時点で [s-980](s-980-retire-fixed-desktop-dash.md) にて旧固定板を撤去する。
- **目標レビュー期日**: **2027-03-31**。

## 完了条件

- [ ] Desktop のウィンドウ作成・`Resized`・`ScaleFactorChanged` を一つの寸法更新に集約し、論理サイズ（物理 px ÷ OS 倍率）を描画・hit・クリップ・IME・静的キャッシュへ共有する
- [ ] 100 / 125 / 150 / 200% の DPI、モニター間移動、最小化復帰、連続リサイズで四隅・中央の座標往復誤差が 1 物理 px 以内であることをテストで固定する
- [ ] 再配置が 1 フレーム最大 1 回であり、古い描画位置に hit が残らないことを確認する
- [ ] [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) を同一 PR で更新する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #975`

## 主変更境界

- `client/app/src/surface/desktop/{mod,gpu,winit_handler/lifecycle,app_frame/ownership_peers}.rs`
- `client/app/src/system_ui/{pointer,dash_panel/screen_fit}.rs`

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 次: [s-976](s-976-responsive-welcome.md) / [s-979](s-979-responsive-dash.md)
