---
id: s-1256
slug: formula-host-observation
status: planned
area: [host, shared-sim]
depends_on: [s-1251, s-1252, s-940]
---

# s-1256 — ホストで値・発火・書き込みの結果を観測する

> 対応 Issue: [#1256](https://github.com/FRICK-ELDY/alchemy/issues/1256) · [設計計画](../../memo/protoflux-formula-evolution-plan.md)

**届ける結果：** 照明が変わらない原因を、入力不成立、未発火、予算切れ、効果の発行、台帳への適用に分けてホスト内で追える。

## 保証する / しない

- **保証する**：[評価時点](s-1252-formula-tick-semantics.md) に沿って既に計算済みの値を読み取る。観測は任意・件数上限付きで、ゲーム内の結果を変えない。
- **保証しない**：全命令の履歴、永続保存完了や各端末への到達、外部配信、失敗理由を利用したグラフの分岐。

## 実装と完了条件

- [ ] `dual_ast/kernel/` で選択対象と記録数の上限を定義し、事前確保した領域に世代・グラフ版・tick・ノード・観測段階を記録する。Dataflow の Display、Impulse の発火、評価不能、観測漏れを区別する。
- [ ] `client/host-server/src/host_loop/tick/dual_ast.rs` で発行順に対応付け、Ring 1 の発行と `apply_logic_ring1_effect` の結果を分ける。発行元と宛先が同じ複数の効果を混同しない。Ring 2 は台帳適用済みと表示しない。
- [ ] 入力不正、レート超過、[ACL 不許可](s-940-formula-ring1-edit-acl.md)、適用成功、記録枠超過を試す。観測の有無で状態、打切り位置、効果列、署名対象、`scene_rev` が一致し、記録枠不足でシミュレーションが待たないことを確認する。
- [ ] 観測値を通常ログや引継ぎ状態に混ぜず、世代変更で破棄する。定常確保の回帰試験と [現行コード地図](../../../0_doc/architecture/current/README.md) の 11・12、該当保証表を更新する。
