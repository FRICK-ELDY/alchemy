---
id: s-982
slug: crystal-touch
status: planned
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

- [ ] `T_touch`（結晶操作可能まで）と入力から最初の視覚変化までの反応時間を計測し、暫定目標（`T_touch - T_menu <= 250ms`、反応 `<= 100ms`）と実測値を記録する
- [ ] オフラインでも足場が現れること、同じクリックで接続・視点ロック・共有編集が起きないこと、リサイズ後も結晶の描画位置と hit が一致することをテストで固定する
- [ ] モーダル・入力欄・警告が庭入力より優先されることを確認する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #982`

## 主変更境界

- `client/app/src/gateway_scene/`
- `client/app/src/surface/desktop/`（ポインター・キー入力調停）

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-981](s-981-local-garden.md) / [s-976](s-976-responsive-welcome.md) · 次: [s-983](s-983-crystal-bridge.md)
