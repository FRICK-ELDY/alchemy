---
id: s-980
slug: retire-fixed-desktop-dash
status: planned
area: [client, docs]
surface: [desktop]
depends_on: [s-978, s-979]
retires: [desktop-fixed-dash-canvas]
---

# s-980 — Desktop 固定 960×540 Dash 板の撤去（retire-fixed-desktop-dash）

> 対応 Issue: [#980](https://github.com/FRICK-ELDY/alchemy/issues/980)

**届ける結果（体感 1 文）:** Desktop の起動から退出まで単一の可変寸法契約で動き、非整数 DPI でも表示・IME・クリックのズレや無駄な再ベイクが起きない。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§1・§5）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（B. 画面に合わせる）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Desktop Dash の移行用固定 `UI_CANVAS_*` 参照・整数倍率 fit・二重座標変換を撤去する | 独立した座標系を持つ Context Radial・仮想キーボードの撤去 |
| 最大寸法でも静的 surface cache の割当上限を守り、変更のないフレームで再ベイクしない | 960×540 の検証ケース自体の削除（回帰テストの一例として維持） |
| 非整数 DPI（125% / 150%）でも表示・IME・クリック位置が一致する | XR 側固定板の撤去（[s-994](s-994-xr-dash-viewport.md)） |

## 引退条件と目標レビュー期日（`desktop-fixed-dash-canvas`）

- **引退条件**: 全 Desktop Dash ページの可変移行完了、描画・hit・IME・キャッシュ回帰テスト全緑、Desktop Dash 経路から旧固定板参照がゼロ。
- **目標レビュー期日**: **2027-03-31**。

## 完了条件

- [ ] Desktop Dash 経路から固定 `UI_CANVAS_*` と旧 `desktop_dash_screen_fit` 二重変換を撤去する
- [ ] 非整数 DPI での表示・IME・クリック一致、最大寸法でのキャッシュ上限、クリーンフレームでの再ベイクゼロをテストで固定する
- [ ] [`client.md`](../../../0_doc/architecture/client.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) を同一 PR で更新する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #980`

## 主変更境界

- `client/app/src/surface/desktop/{mod,gpu,app_frame/ownership_peers,winit_handler/}.rs`
- `client/app/src/system_ui/dash_panel/screen_fit.rs`

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-978](s-978-responsive-auth.md) / [s-979](s-979-responsive-dash.md)
