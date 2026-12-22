---
id: s-983
slug: crystal-bridge
status: planned
area: [client, docs]
surface: [desktop]
depends_on: [s-982]
---

# s-983 — 結晶配置による橋の完成体験（crystal-bridge）

> 対応 Issue: [#983](https://github.com/FRICK-ELDY/alchemy/issues/983)

**届ける結果（体感 1 文）:** 結晶を台座に置くと小さな足場が順に並んで橋が完成し、対岸の灯りがともる小さな創作体験をログイン前に完結できる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§2）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（C. 最初から触れる庭）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| ドラッグ・選択後のクリック・キーボードの 3 経路で結晶を台座へ配置し、順番に橋が完成して対岸が光る可逆な状態遷移を提供する | 自動カメラ移動・強制チュートリアル・完成ダイアログによる操作遮断 |
| 途中でも主操作（「はじめる」等）へそのまま移れ、やり直しもできる | 物理シミュレーションや自由移動 |
| 動きを減らす設定でも完成状態が視覚的に分かる | XR 両手操作（[s-995](s-995-xr-garden.md)） |

## 完了条件

- [ ] ドラッグ・クリック・キーボードの 3 経路で橋が完成し、やり直しで初期状態へ戻ることをテストで固定する
- [ ] 途中解放・範囲外・フォーカス喪失・復元成功時に掴みが残らないこと、途中でも主操作へ進めることを確認する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #983`

## 主変更境界

- `client/app/src/gateway_scene/`
- `client/app/src/surface/desktop/`（入力所有・フォーカス喪失処理）

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-982](s-982-crystal-touch.md) · 次: [s-984](s-984-garden-handoff.md)
