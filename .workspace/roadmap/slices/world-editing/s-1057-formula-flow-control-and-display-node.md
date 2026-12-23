---
id: s-1057
slug: formula-flow-control-and-display-node
status: planned
area: [protocol, shared-sim, client, host, docs]
surface: [desktop, vr]
depends_on: [s-1056, s-913]
---

# s-1057 — Formula Flow 制御ノード（`If` / `Sequence` / `Delay`）と `Display`（値観察）ノード

> 対応 Issue: [#1057](https://github.com/FRICK-ELDY/alchemy/issues/1057)

**届ける結果（体感 1 文）:** 条件分岐（`If`）・順次発火（`Sequence`）・時間遅延（`Delay`）を Impulse レーンで安全に組めるようになり、`Display` ノードで Dataflow 評価値を 3D 空間のノードカード上に直接観察できる。

根拠: [protoflux-node-and-text-plan.md](../../memo/protoflux-node-and-text-plan.md)（Slice 2）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `protocol/src/edit_field_ids.rs` の `FormulaNode` 帯域に `FORMULA_NODE_IMPULSE_IN_SLOT = 3214`（`U32Range { min: 0, max: 1 }`：`0=Primary/True`, `1=Alt/False`）を追加し、既存の「入力ポート側が上流を参照する」構造を壊さず 2 出力 Impulse 分岐・順次発火を表現する | 動的ループ（`While` / 任意回 `For`）や再帰 Impulse 呼び出し（tick 予算保護のため禁止） |
| `FormulaOp` と `DualAstKernel` の Impulse レーンへ `If`（`in_a: Bool` で True=0 / False=1 分岐）、`Sequence`（0 → 1 の決定論的順序発火）、`Delay`（`in_a: F32` 秒後発火、固定上限保留キュー・ゼロアロケーション・非有限／負値 fail-closed・Host Handover スナップショット永続化）を実装し、`MAX_IMPULSE_STEPS_PER_TICK` 予算を厳守する | `Display` ノードの評価値を 60Hz で全クライアントへネットワーク配信する専用ワイヤプロトコル（クライアント側ローカル評価または既存状態から表示し Ring 1 書き込みを発生させない） |
| `Display` ノードを `FormulaOp` / `NodeCatalog` に追加し、`client/app/src/dual_editor/` の 3D ノードカード上 MSDF ラベルに現在の型付き値（`Bool`/`I32`/`F32`/`Vec3`/`Quat`/参照 ID）を 3 ドローコール契約を崩さず表示する | Formula テキスト DSL の `if / else`・`delay`・`display` ブロック構文（[s-1062](s-1062-formula-dsl-flow-syntax-and-catalog-completion.md)） |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs`・`protocol/src/edit_field/{known.rs,band_checks.rs}` および `formula_node.rs` に `FORMULA_NODE_IMPULSE_IN_SLOT = 3214` が登録され、範囲外値（`>= 2`）が fail-closed 拒否されるテストが緑
- [ ] `If`（True/False 分岐）・`Sequence`（0→1 順序保証）・`Delay`（遅延到達・固定上限超過時の fail-closed 隔離・負値/`NaN` 拒否・Host Handover 往復維持）および `MAX_IMPULSE_STEPS_PER_TICK` 予算超過保護の単体テストが緑
- [ ] `Display` ノードが `SceneStore` への Ring 1 書き込みを一切起こさず、`client/app/src/dual_editor/` の MSDF ラベルへフォーマット済み現在値を描画（Packed 時は 0 インスタンス・0 ドローコール維持）するテストが緑
- [ ] `client/shared-sim/src/dual_ast/ast/formula_connect/` が `If` / `Sequence` の 2 本の Impulse 出力スロット結線を型安全・循環検査付きで検証するテストが緑
- [ ] `architecture/current/{07_protocol.md,10_client_app.md,11_host_server.md,12_shared_sim.md}` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/{known.rs,band_checks.rs,tests.rs}`
- `client/shared-sim/src/scene_store/components/world/formula_node.rs`
- `client/shared-sim/src/node_catalog/`
- `client/shared-sim/src/dual_ast/ast/{formula_types.rs,formula_graph.rs,formula_connect/}`
- `client/shared-sim/src/dual_ast/kernel/{formula_ir.rs,formula_impulse.rs,formula_eval.rs,engine.rs}`
- `client/host-server/src/sim_state/{handover.rs,tests.rs}`（`Delay` 保留キューの Handover 往復）
- `client/app/src/dual_editor/{extract.rs,instances.rs,label_pack.rs,colors.rs,tests.rs}`
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/protoflux-node-and-text-plan.md) · [s-1056](s-1056-node-catalog-and-formula-math-time-ops.md) · [s-913](s-913-formula-spatial-node-renderer-and-wires.md)
