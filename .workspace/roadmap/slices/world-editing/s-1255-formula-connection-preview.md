---
id: s-1255
slug: formula-connection-preview
status: planned
area: [shared-sim, client]
surface: [desktop, vr]
depends_on: [s-1250, s-1253]
---

# s-1255 — ワイヤから接続候補と明示変換を選ぶ

> 対応 Issue: [#1255](https://github.com/FRICK-ELDY/alchemy/issues/1255) · [設計計画](../../memo/protoflux-formula-evolution-plan.md)

**届ける結果：** 線を引きながら接続できるノードを探し、変換が必要なら変更内容を確認してから確定できる。

## 保証する / しない

- **保証する**：FluxTool と Node Browser は [ポート規則](s-1250-formula-timer-port-parity.md) と既存の接続判定を共有する。変更候補と確定済みの編集を区別する。
- **保証しない**：暗黙の型変換、周辺ノードの一括置換、動的な型登録、Shader への拡張。

## 実装と完了条件

- [ ] `client/shared-sim/src/{node_catalog,dual_ast/ast/formula_connect}/` で直結可、明示変換、拒否理由を返す。合致度が同じ候補は安定した順序で並べ、未確定の型を勝手に決めない。
- [ ] `Vec3` から `F32` には `ExtractChannel` の X/Y/Z 選択を示す。挿入ノード、置換する線、[初期化される状態](s-1253-formula-state-compatibility.md) を表示する。取消時は編集操作を送らない。
- [ ] 確定直前に版・対象・型・循環・Root を再検査し、他者の変更時は再計画する。既存の編集提案とホスト検証を通し、変換だけが残る部分適用を防ぐ。個人別 Undo で他者の変更を戻さない。
- [ ] Desktop・XR で候補選択、取消、拒否、競合、Undo と DSL 再整形を確認し、[現行コード地図](../../../0_doc/architecture/current/README.md) の 10・12 と該当保証表を更新する。
