---
id: s-994
slug: xr-dash-viewport
status: done
area: [client, docs]
surface: [vr]
depends_on: [s-979, s-978]
retires: [xr-fixed-dash-canvas]
---

# s-994 — XR Dash の物理寸法ベース可変ビューポート（xr-dash-viewport）

> 対応 Issue: [#994](https://github.com/FRICK-ELDY/alchemy/issues/994)

**届ける結果（体感 1 文）:** VR でも板の物理寸法と距離に応じた無理のない文字サイズで Dash を読め、左右のレーザーで四隅から中央まで正確に指せる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§5）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（F. XR での体験）· [dash_ui_foundation.md](../dash_ui_foundation.md#7-レスポンシブ)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| XR Dash の論理寸法を板の物理寸法と距離から dmm で決め、描画とレイ判定で同じ板を参照する | Desktop のウィンドウサイズを XR へ複製すること |
| VR 密度（`Density::Vr`）と仮想キーボードの可視領域を考慮し、Desktop 専用の認証操作には誘導を表示する | XR での「錬成の庭」描画・操作（[s-995](s-995-xr-garden.md)） |
| Desktop ⇄ XR の hotswitch 後も論理画面が一致し、入力所有者は片側だけに保たれる | 視点を自動移動させる演出 |

## 引退条件と目標レビュー期日（`xr-fixed-dash-canvas`）

- **引退条件**: XR Dash の全ページで物理寸法ベース dmm 描画・左右レイ判定・仮想キーボード・hotswitch 回帰テストが通り、XR Dash 経路から旧固定板参照がゼロ。
- **目標レビュー期日**: **2027-03-31**。

## 完了条件

- [x] `surface/xr/core/{mod,frame/lifecycle,frame/ui_pack,frame/dash_actions}.rs` で物理寸法・距離ベースの論理寸法を描画とレイ判定で共有する
- [x] 左右レイでの四隅・中央ヒット一致、Desktop ⇄ XR 切替後の論理画面一致と片側入力所有をテストで固定する（XR エミュレーター／実機確認は環境依存のため手動確認枠）
- [x] [`client.md`](../../../0_doc/architecture/client.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) を同一 PR で更新する
- [x] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #994`

## 主変更境界

- `client/app/src/surface/xr/core/{mod,frame/lifecycle,frame/ui_pack,frame/dash_actions}.rs`
- レイ判定・hotswitch 同期経路

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-978](s-978-responsive-auth.md) / [s-979](s-979-responsive-dash.md) · 次: [s-995](s-995-xr-garden.md)
