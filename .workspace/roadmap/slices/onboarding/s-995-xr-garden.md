---
id: s-995
slug: xr-garden
status: planned
area: [client, docs]
surface: [vr]
depends_on: [s-994, s-984]
---

# s-995 — XR での「錬成の庭」両眼描画と両手操作（xr-garden）

> 対応 Issue: [#995](https://github.com/FRICK-ELDY/alchemy/issues/995)

**届ける結果（体感 1 文）:** VR でもログイン前から目の前の結晶を手で選んで台座に置き、橋を完成させる体験を両眼・両手で試せる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§2・§5・§6）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（F. XR での体験）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| XR 両眼描画と左右手入力で「錬成の庭」の結晶選択・台座配置・橋完成を提供する | 頭部追従の背景移動・自動カメラ演出（VR 酔い防止） |
| 共有ワールドの Grab 経路を呼ばず、Dash 越しの誤掴みや hotswitch 所有権交代時の押し残りを防ぐ | 庭の状態の共有・永続化 |
| 対象 HMD のフレーム予算を実測し、装飾を落としても操作性を保つ | |

## 完了条件

- [ ] 左右眼で結晶・台座・橋の位置が一致し、左右どちらの利き手でも橋を完成できることをエミュレーターおよび実機で確認する
- [ ] Dash 越しの誤掴みがないこと、hotswitch 所有権交代時に入力や掴みが残らないこと、共有ワールド Grab を呼ばないことをテストで固定する
- [ ] 対象 HMD のフレーム予算を実測記録し、[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) を同一 PR で更新する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #995`

## 主変更境界

- `client/app/src/gateway_scene/`
- `client/app/src/surface/xr/`（両眼描画・左右手入力・hotswitch）

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-994](s-994-xr-dash-viewport.md) / [s-984](s-984-garden-handoff.md)
