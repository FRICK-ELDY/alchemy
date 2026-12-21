---
id: s-910
slug: formula-dataflow-impulse-kernel
status: planned
area: [protocol, shared-sim, host, docs]
depends_on: [s-909]
---

# s-910 — Dual-AST Kernel の Dataflow / Impulse 2 レーン SoA 実行器・汎用レジストリ駆動・Handover 拡張

> 対応 Issue: [#910](https://github.com/FRICK-ELDY/alchemy/issues/910)

**届ける結果（体感 1 文）:** Dataflow（連続評価・Ring 2 60Hz 駆動）と Impulse（離散イベント・Ring 1 レート制限書込）の 2 レーン SoA 実行器が `DualAstKernel` 上で動作し、`Button` / `Checkbox` / `Slider` / `Timer` / `Grab` 立ち上がりから任意コンポーネントの型検証済みフィールドおよび Transform オーバーライドを安全に駆動できる。

根拠: [dual-ast-kernel-plan.md](../../memo/dual-ast-kernel-plan.md)（Slice 2）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `FormulaGraph` を `logic_mutation_rev` 更新時のみフラットな SoA 評価配列へコンパイルし、外部コンポーネントの汎用レジストリ読取（`FORMULA_NODE_SOURCE_FIELD_ID`）は毎 tick `SceneStore` からゼロアロケーションで直接参照することで、定常 60Hz tick をヒープ確保ゼロ・`#![forbid(unsafe_code)]` で評価する | クライアント側での楽観的ローカル予測評価（権威評価は `host-server` のみ） |
| **Dataflow レーン**（算術・比較・論理・`Lerp`/`Clamp`/`Select`・`Vec3`/`Quat` 合成・チャネル抽出・UIX/Scene 値購読）と **Impulse レーン**（`Button` パルス・`Timer` 周期・`FORMULA_NODE_SOURCE_ENTITY` 監視の `Grab` 立ち上がり／立ち下がり・`SetVar` による `StateVar` フィードバック更新・離散出力）を分離し、固定予算（`MAX_LOGIC_OPS_PER_TICK` / `MAX_IMPULSE_STEPS_PER_TICK` / `MAX_LOGIC_EFFECTS_PER_TICK`）で打ち切る | 物理接触・視線レイキャスト・音声レベルなど外部サブシステム起点のトリガーノード（後続スライスで Impulse 基盤へ追加） |
| Ring 2（`VolatileRing2Effect`）は既存 `protocol/proto/render_frame.proto` の契約に従い連続 Transform Delta および `VolatileVisualOverride`（`LightIntensity` / `MaterialEmissive`）を `scene_rev` 非更新で 60Hz 配信し、それ以外の汎用コンポーネント書込および Impulse 起点の離散出力は Ring 1 へレート制限（`MAX_RING1_WRITES_PER_SEC_PER_COMPONENT`）付きで発行する | `protocol/proto/render_frame.proto` の `VolatileVisualOverride` を任意コンポーネントフィールドへ汎用拡張すること（別スライス扱い） |
| 汎用レジストリ読取・書込（`Bool` / `U32Enum` / `U32Range` / `F32Range` / `F32Positive` / `F32x3` / `F32x4` / `ColorRgba`）を `known_field_id` + `ComponentSpec` + `(spec.validate)` で fail-closed 検証し、`FORMULA_NODE_FIELD_CHANNEL` による 4 要素プロパティの単一チャネル抽出・部分駆動（他チャネル保持）と、`live_edit/snapshot.rs` の `apply_logic_ring1_effect` における `PropValue::F32x3` エンコードをサポートする。`Logic` / `FormulaRoot` / `FormulaNode` への自己書換は拒否する | ユーザー定義の再帰関数・任意ループ・動的配列・ネットワーク/ファイル I/O、および Formula テキスト DSL パース（[s-911](s-911-formula-dsl-parser-and-formatter.md)） |
| `DualAstRuntimeState` と `protocol/proto/sim_state.proto`（`DualAstNodeState`）を型付きランタイム値（`FormulaValue`）およびエッジ検知状態（`StateVar` / `Grab` 前 tick 状態）へ後方互換拡張し、計画的 Host Handover 後に非有限値サニタイズ付きで決定論的に継続実行する | 既存 `ComponentKind::Logic`（discriminant = 3）の挙動破壊（並存評価を維持） |

## 完了条件

- [ ] `client/shared-sim/src/dual_ast/kernel/` に SoA コンパイル済み IR・Dataflow レーン・Impulse レーン（`Button` / `Timer` / `Grab` 立ち上がり検知 + `StateVar`/`SetVar` フィードバックトグル回路 + 有限ステップ予算）が実装され、定常 tick ゼロアロケーションおよび決定論性テストが緑
- [ ] 型不一致ポート接続・ゼロ除算・`NaN`/`inf` 発生・自己書換（`Logic`/`FormulaRoot`/`FormulaNode` ターゲット）・未知 `field_id`・範囲外値に対してすべて fail-closed（当該エフェクト抑止、パニックなし、他グラフ継続）する単体テストが緑
- [ ] 汎用レジストリ読取／書込（`Bool` / `U32Enum` / `U32Range` / `F32Range` / `F32Positive` / `F32x3` / `F32x4` / `ColorRgba`）、`FORMULA_NODE_FIELD_CHANNEL` による単一チャネル抽出・部分駆動（例：`LIGHT_COLOR_RGBA.w` 駆動時に RGB 保持）、および Ring 1 レート制限／Ring 2 volatile 分離のテストが緑（連続 Dataflow で `scene_rev` が進まないことを検証）
- [ ] `client/host-server/src/live_edit/snapshot.rs` の `apply_logic_ring1_effect` に `PropValue::F32x3`（`encode_f32x3`）エンコード対応が追加され、Ring 1 汎用書込テストが緑
- [ ] `protocol/proto/sim_state.proto`（`DualAstNodeState`）・`protocol/src/decode_limits/`・`client/host-server/src/sim_state/` で型付きランタイム状態の export/import および非有限値 fail-closed サニタイズの往復テストが緑
- [ ] `client/host-server/src/host_loop/tick/dual_ast.rs` に新 Kernel 出力（`Grab` 状態供給・Ring 1 汎用適用・Ring 2 オーバーライド配信）が結線され、既存 `ComponentKind::Logic` テスト群を含め全テストが緑
- [ ] `architecture/current/07_protocol.md`・`11_host_server.md`・`12_shared_sim.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/shared-sim/src/dual_ast/kernel/`
- `protocol/proto/sim_state.proto` · `protocol/src/decode_limits/`
- `client/host-server/src/host_loop/tick/dual_ast.rs` · `client/host-server/src/live_edit/snapshot.rs` · `client/host-server/src/sim_state/`
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/dual-ast-kernel-plan.md) · [s-909](s-909-formula-components-and-typed-ir.md) · [s-912](s-912-formula-dsl-scene-diff-apply.md)
