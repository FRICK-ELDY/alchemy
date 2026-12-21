---
id: s-909
slug: formula-components-and-typed-ir
status: planned
area: [protocol, shared-sim, client, host, docs]
---

# s-909 — `FormulaRoot` / `FormulaNode` コンポーネント登録と型付き複数ポート AST 基盤

> 対応 Issue: [#909](https://github.com/FRICK-ELDY/alchemy/issues/909)

**届ける結果（体感 1 文）:** `FormulaRoot` 配下の各子 Slot（1 ノード = 1 子 Slot）に型付き複数ポートの `FormulaNode` を配置でき、Packed 状態では描画・物理・30Hz Frame 負荷を増やさずに決定論的 DAG 抽出と循環隔離が機能する。

根拠: [dual-ast-kernel-plan.md](../../memo/dual-ast-kernel-plan.md)（Slice 1）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `protocol/src/edit_field_ids.rs` の `k * 100 ..= k * 100 + 99` 規約に従い、`ComponentKind::FormulaRoot = 31`（帯域 `3100..=3199`）および `ComponentKind::FormulaNode = 32`（帯域 `3200..=3299`、`3200..=3213` の 14 フィールド：入力ポート A/B/C・Impulse・入力監視 `SOURCE_ENTITY` / `SOURCE_FIELD_ID`・出力 `TARGET_ENTITY` / `TARGET_COMPONENT` / `TARGET_FIELD_ID`・チャネル `FIELD_CHANNEL`・定数 `CONST_F32X4` / `CONST_U32`）を宣言的レジストリ（`components/catalog.rs`）・`known_field_id`・`band_checks.rs` へ登録する | Dataflow / Impulse の 60Hz 本番評価および Ring 1 / Ring 2 エフェクト発行（[s-910](s-910-formula-dataflow-impulse-kernel.md)） |
| `scene_store/components/spec.rs` に `FieldValueKind::U32Range { min: u32, max: u32 }` を追加して `spatial_lens/extract/inspector_fields/` の網羅ディスパッチを更新し、`FormulaValue`（`Bool`/`I32`/`F32`/`Vec3`/`Quat`/`EntityRef`/`ComponentRef` の `Copy` 値型）と `FormulaValueType` を定義して非有限値・未知 discriminant・未知 `FORMULA_ROOT_SCHEMA_VERSION` を fail-closed 拒否する | 宣言的 Formula テキスト DSL のパーサ・フォーマッタ（[s-911](s-911-formula-dsl-parser-and-formatter.md)） |
| `FormulaRoot` 配下の子 Slot（`1 ノード = 1 子 Slot`、識別子／表示名は既存 `NODE_NAME` を単一利用）から複数ポートを持つ決定論的 `FormulaGraph` を抽出し、**純粋 Dataflow 依存辺**への Kahn トポロジカルソート・循環ノード隔離・ノード数上限（`MAX_LOGIC_NODES_PER_TICK`）と、**`SetVar → StateVar` 等の Impulse フィードバック辺分離**（トグル回路が循環隔離されない構造）を保証する | 3D 空間ノード描画・ワイヤー描画・Pack/Unpack UI 操作（[s-913](s-913-formula-spatial-node-renderer-and-wires.md)・[s-914](s-914-formula-spatial-node-wiring-and-pack-unpack.md)） |
| `SceneStore::apply`（`scene_store/store/apply.rs`）の `logic_mutation_rev` 更新対象に `FormulaRoot` / `FormulaNode` の Attach・Detach・SetEnabled・SetProperty および配下子 Slot の構造変化を追加する。また双方とも `ComponentRole::Logic` かつ `arena_summary_bit = Some(COMP_LOGIC)` のみを投影し、描画・物理・Grab サマリビットを立てない（Packed 時の負荷ゼロ） | 既存 `ComponentKind::Logic`（discriminant = 3）の廃止・破壊的変更（後方互換として並存維持） |
| `host-server` の `EditSetField` / `AttachComponent` / `RoomSnapshot` 検疫ゲートで新コンポーネントと全フィールドの型・範囲・`EDIT_SCENE` 権限境界を fail-closed 検証する | 新規外部クレート追加、および認証・認可・SoftLease・CAS・ACL の緩和 |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs`・`protocol/src/edit_field/known.rs`・`protocol/src/edit_field/band_checks.rs` に `FORMULA_ROOT_*`（`3100..=3102`）・`FORMULA_NODE_*`（`3200..=3213`）が追加され、帯域衝突・未知 ID の fail-closed テストが緑
- [ ] `client/shared-sim/src/scene_store/components/spec.rs` に `FieldValueKind::U32Range { min, max }` が追加され、`client/app/src/spatial_lens/extract/inspector_fields/` の全 `FieldValueKind` 網羅分岐がビルド・テスト緑
- [ ] `client/shared-sim/src/scene_store/components/` に `FormulaRoot`（31）・`FormulaNode`（32）の `ComponentSpec` / `FieldSpec` が登録され、`ComponentKind::from_u16`・`lookup_field_spec`・wire encode/decode・`category_path` テストが緑
- [ ] `client/shared-sim/src/scene_store/store/apply.rs` で `FormulaRoot` / `FormulaNode` の追加・削除・有効切替・プロパティ変更および配下子 Slot 移動時に `logic_mutation_rev` が進むこと、かつ `COMP_MESH_RENDER` / `COMP_COLLIDER` / `COMP_GRABBABLE` / `COMP_RIGID_BODY` が立たず Packed 状態で物理・描画投影に乗らないテストが緑
- [ ] `client/shared-sim/src/dual_ast/ast/` に `FormulaValue` / `FormulaValueType` / `FormulaOp` / `FormulaFieldChannel` / `FormulaGraph`（複数ポート DAG 抽出・トポロジカル順・循環隔離・`SetVar → StateVar` フィードバック辺分離・予算打ち切り・未知 `schema_version` 隔離）が実装され、決定論性テストが緑
- [ ] `client/host-server/src/edit/` で `FormulaRoot` / `FormulaNode` の `AttachComponent`・`SetField`（範囲外・非有限値・未知 Enum の fail-closed 拒否）および `RoomSnapshot` 往復テストが緑
- [ ] `architecture/current/07_protocol.md` と `architecture/current/12_shared_sim.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/{known.rs,band_checks.rs,tests.rs}`
- `client/shared-sim/src/scene_store/components/{spec.rs,catalog.rs,world/}` · `client/shared-sim/src/scene_store/store/apply.rs`
- `client/shared-sim/src/dual_ast/ast/`
- `client/app/src/spatial_lens/extract/inspector_fields/`（`FieldValueKind::U32Range` 網羅対応）
- `client/host-server/src/edit/` · `client/host-server/src/live_edit/`
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/dual-ast-kernel-plan.md) · [s-910](s-910-formula-dataflow-impulse-kernel.md)
