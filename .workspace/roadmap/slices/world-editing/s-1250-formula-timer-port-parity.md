---
id: s-1250
slug: formula-timer-port-parity
status: planned
area: [shared-sim, client]
surface: [desktop, vr]
depends_on: [s-1060, s-1062]
---

# s-1250 — OnTimer の周期を 3D と DSL の両方で結線する

> 対応 Issue: [#1250](https://github.com/FRICK-ELDY/alchemy/issues/1250) · [設計計画](../../memo/protoflux-formula-evolution-plan.md)

**届ける結果：** スライダーで変わる点滅周期を 3D でつなぎ、テキストで調整してから同じワイヤを引き直せる。

## 保証する / しない

- **保証する**：既存 `in_a` を任意の `F32` 周期入力として扱う。未結線時だけ定数を使い、結線済みの評価失敗時は発火しない。周期下限 0.1 秒と既存の発火規則を維持する。
- **保証しない**：新しいタイマー種別、暗黙の数値変換、全演算の再設計、ワイヤ形式の変更。

## 実装と完了条件

- [ ] `client/shared-sim/tests/formula_dsl.rs` の `on timer(clamped)` を題材に、DSL で作れる辺が `can_connect_port` で拒否される現状を再現する。カタログとポート数の相互一致だけを合格条件にしない。
- [ ] `node_catalog/`、`dual_ast/ast/formula_connect/{port,spawn_plan}.rs`、`app/src/dual_editor/` で入力 A の型、Const 引き出し、描画と当たり判定を揃える。トリガーの出力は Impulse のままとし、`Bool`・別 Root・循環を拒否する。
- [ ] `on timer(0.5)` を DSL から `SceneStore` に適用し、保存・再抽出・再整形後も周期が `F32(0.5)` であることを検証する。制御出力と定数の型を混同しない。累積 0 から `dt = 0.125` 秒で 8 回進め、4 回目と 8 回目だけ発火することを確認する。
- [ ] 動的な周期、切断後の既定値、未解決・上流失敗を試す。結線の有無と既定値の扱いを明記し、DSL → 3D → 再結線 → DSL で等価なグラフの発火 tick 列を比較する。
- [ ] Desktop・XR で引き出し・切断・Undo を確認し、[現行コード地図](../../../0_doc/architecture/current/README.md) の 10・12 と該当保証表を実装と同時に更新する。
