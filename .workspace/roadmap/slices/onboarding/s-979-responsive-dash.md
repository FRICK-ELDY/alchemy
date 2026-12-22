---
id: s-979
slug: responsive-dash
status: planned
area: [client, docs]
surface: [desktop]
depends_on: [s-975]
---

# s-979 — 既存 Dash 全ページの可変レイアウト対応（responsive-dash）

> 対応 Issue: [#979](https://github.com/FRICK-ELDY/alchemy/issues/979)

**届ける結果（体感 1 文）:** 入室前後でメニューの倍率が跳ねず、Settings・Room・Inventory・Home・各種モーダルのどのページも画面サイズに合わせて最後まで操作できる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§5）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（B. 画面に合わせる）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Settings / Room / Inventory / Home / 通報・入室モーダルへ共通の可視領域・スクロール・狭幅の戻る操作を適用する（分割 PR 可） | 各タブへの新規機能追加（配置・可変対応のみに限定） |
| HUD・トースト・IME が同じ画面領域に収まり、モーダル表示中は背後の要素を押せない | Desktop 固定板経路の完全撤去（[s-980](s-980-retire-fixed-desktop-dash.md)） |
| 各ページの最終項目（長いデバイス名や警告を含む）と閉じる／戻る操作に到達できる | XR Dash の可変対応（[s-994](s-994-xr-dash-viewport.md)） |

## 完了条件

- [ ] Settings / Room / Inventory / Home / 通報・入室モーダルが可変ビューポート上で動作し、最終項目・閉じる・戻るに到達できる
- [ ] 480×800・960×540・1280×720・1920×1080・3440×1440 でモーダル背後を押せないこと、HUD・トースト・IME が画面内に収まることをテストで固定する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #979`

## 主変更境界

- `client/app/src/system_ui/dash/{metrics,chrome,settings,home,worlds,inventory,room,report}`
- `client/app/src/surface/desktop/winit_handler/redraw.rs`

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-975](s-975-desktop-viewport.md) · 次: [s-980](s-980-retire-fixed-desktop-dash.md)
