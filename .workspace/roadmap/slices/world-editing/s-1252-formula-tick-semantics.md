---
id: s-1252
slug: formula-tick-semantics
status: planned
area: [shared-sim, docs]
depends_on: [s-1057, s-1062]
---

# s-1252 — 同一 tick の代入・派生式・遅延の読み取り時点を固定する

> 対応 Issue: [#1252](https://github.com/FRICK-ELDY/alchemy/issues/1252) · [設計計画](../../memo/protoflux-formula-evolution-plan.md)

**届ける結果：** ボタンを押して変数を書き換えたとき、直後の分岐と次の tick の表示がどの値を読むかを作者が予測できる。

## 保証する / しない

- **保証する**：現在の Dataflow → Impulse の観測時点を、同じ初期状態・入力列・`dt` 列を使った再現可能な試験で示す。
- **保証しない**：代入ごとの即時再評価、`Select` の短絡化、効果の適用順や既存ワールドの意味の変更。

## 実装と完了条件

- [ ] `client/shared-sim/tests/` で、開始時 `x = 0`、派生式 `y = x + 1`、発火後 `x = 10` の回路を作る。直読み 10・既計算の `y` は 1・次 tick は 11 という仮説を検証し、異なる場合は実測と理由を記録して仕様判断を分ける。
- [ ] 連続代入、ダイヤ形の共有式、`If`、`Sequence`、同時発火、0 秒を含む連鎖 `Delay`、予算の直前・超過を検証する。変数、Display、予約数、分岐先、効果の発行元と順序を tick ごとに確認する。
- [ ] DSL から生成したグラフと同じ ID・結線の手組みグラフで結果を照合する。入力配列の列挙順を変えても ID による同順位の解決が変わらないことを確認する。
- [ ] 再現例と観測時点を [実行器の説明](../../../0_doc/architecture/current/12_shared_sim.md) と DSL の説明に反映し、後続の比較に同じ入力を再利用できるようにする。
