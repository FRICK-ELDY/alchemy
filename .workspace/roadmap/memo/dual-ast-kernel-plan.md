# Alchemy メモ — Dual-AST Kernel 本格化・Formula DSL・空間ノードエディタ（Pack/Unpack）設計・実施計画書

* **種別**: `memo/` 設計＆実装分割（正本は各 [`../slices/world-editing/s-*`](../slices/world-editing/)）
* **日付**: 2026-12-21
* **親本線**: [`../../0_doc/architecture/overview.md`](../../0_doc/architecture/overview.md) · [`../scene_store_sim_arena.md`](../scene_store_sim_arena.md) · [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`grabbable-inspector-and-shared-ui-plan.md`](grabbable-inspector-and-shared-ui-plan.md) · [`inspector-grab-ref-and-hierarchy-plan.md`](inspector-grab-ref-and-hierarchy-plan.md)

---

## 1. 背景と目的

現行の `client/shared-sim/src/dual_ast/`（S15 / S20 / S28 + `s-789` / `s-868`）は、Pure Rust・`#![forbid(unsafe_code)]`・定常 tick ゼロアロケーション・Ring 1（レート制限 CRDT）/ Ring 2（60Hz volatile オーバーライド）分離・Host Handover スナップショット（`DualAstRuntimeState`）という堅牢なサンドボックス基盤をすでに備えている。

一方で、本格的な空間ギミック制作および Dual Representation（ノード ⇄ テキスト両対応）を実現する上では、以下の制約が残っている。

1. **実行モデルの制約（① Kernel コア）**:
   - 値が単一スカラー `f32` 前提、入力ポートも `LOGIC_SOURCE_COMPONENT` の 1 本のみ。
   - 連続評価（Dataflow）と離散イベント発火（Impulse：ボタン押下・タイマー・Grab 立ち上がり等）が未分離で、汎用的なレジストリ駆動も `SetComponentFieldF32`（`Driver` 限定）に留まる。
2. **言語面の制約（② Formula DSL ⇄ 共通 AST）**:
   - 現行 `dsl.rs` はデバッグ／シリアライズ用の S 式であり、人間が直接読み書きする宣言的 Formula 構文や、テキスト編集結果から `SceneStore` へ差分適用する経路がない。
3. **空間編集面の制約（③ 空間ノードエディタ ＆ ワイヤー可視化）**:
   - 3D 空間上でノードを配置・結線し、複数人で同時編集しつつ、完成後に格納（Pack）して空間を軽く保つ仕組みが未実装。

本計画では、**「Resonite ProtoFlux のように 1 ノード = 1 子 Slot でヒエラルキー表示・Pack/Unpack できる体験」**と**「3D 空間の快適さ（VR 90〜120Hz・Slot 爆発回避・複数人同時編集・Dual Representation 往復）」**を両立する 6 つの縦スライス（Phase 1〜3）を定義する。

---

## 2. 設計原則（Alchemy の基盤との整合）

### 2.1 SSoT と Pack/Unpack 構造（案 B：1 ノード = 1 子 Slot × Zero-SubSlot 3D インスタンシング描画）

| 項目 | 設計方針 | 根拠・快適さへの効果 |
|:---|:---|:---|
| **グラフ境界（SSoT）** | 1 グラフ = 1 つの `FormulaRoot` コンポーネントを持つ親 Slot。その直下に **1 ノード = 1 子 Slot**（`FormulaNode` コンポーネント）を配置する。ノードの識別子・表示名は子 Slot の既存 `NODE_NAME`（`edit_field_id::NODE_NAME = 8`、`Utf8Name` ≤ 64B）を単一利用し二重管理しない | ・ヒエラルキー上でノードが 1 個ずつ見え、`s-904` の折りたたみで一発で畳める<br>・ノード単位の `EntityId` / `ComponentId` を持つため、**複数人が同じグラフの別ノードを同時編集しても `SceneStore` の Property-level LWW / SoftLease / 個人別 Undo が衝突せずそのまま効く**<br>・Prefab 化・複製（`scene_store/duplicate`）・権限 ACL が既存経路で動く |
| **Zero-SubSlot 3D 描画** | ノードカード（タイトル・ポート・型色・定数／接続状態）やワイヤーを表現するための UI 子 Slot（`Canvas` / `Image` / `Text` 等）を `SceneStore` に**一切生成しない**。描画は 2D パネル単位の `SpatialLensGpu`（1 パネル = 2 ドローコール、非共面 3D ワイヤー不可）を流用せず、**`client/app/src/dual_editor/` 専用の 3D インスタンシングパス**（① 3D ノードカード＆ポートドット ② 非共面 3D ベジェワイヤーリボン ③ MSDF ラベル＝**計 3 ドローコール固定**）で行う | ・100 ノード展開してもヒエラルキーは 100 行のまま（UI 子 Slot による 500〜1000 Slot 爆発を防ぐ）<br>・異なる 3D Transform を持つ子 Slot ポート間を 3D 空間ベジェリボンで直接結べ、ノード数が増えても定数ドローコールで VR 90〜120Hz を維持できる |
| **Packed vs Unpacked** | ・**Packed（`FORMULA_ROOT_UNPACKED == false`）**: 子 Slot には論理コンポーネントのみ。描画 0・物理/Collider 0・当たり判定 0・動かないため 30Hz `RenderFrame` の `wire_dirty` 帯域 0<br>・**Unpacked（`FORMULA_ROOT_UNPACKED == true`）**: 各子 Slot の Transform（ワールド `POS_X/Y/Z`＋既存の Depth Bucket 階層伝播 `x00ef` により親 `FormulaRoot` 移動へ追従）を 3D 配置座標として空間上にノードカードと 3D ベジェワイヤーを描画 | ・普段のワールド実行時は 3D 空間コストほぼゼロ<br>・Unpacked 時の表示はクライアント側の編集表示トグルでも絞れるため、非編集者の視界を邪魔しない |
| **物理非干渉ピッキング** | ノード子 Slot に `RigidBody` や物理 `BoxCollider` を付けず、Unpacked 時のノード掴み移動・ポート結線はクライアント側の軽量ノード専用ピッキングで処理し、移動確定は既存の 3 軸ワールド座標 POS バッチ（`POS_X/Y/Z`・最大 3 Op の 1 `EditProposal`）、結線確定は既存の署名付き `EditSetField` で同期する | ・ノードが物理オブジェクトと衝突せず、通常オブジェクトの Grab やレーザー操作を阻害しない |

### 2.2 実行モデル（① Kernel コア：Dataflow × Impulse 2 レーン SoA）

既存の `DualAstKernel` サンドボックス契約（Pure Rust、`#![forbid(unsafe_code)]`、新規外部クレート追加なし、定常 tick ゼロアロケーション、Ring 1 / Ring 2 分離、決定論的循環隔離、tick 予算）を継承し、以下へ拡張する。

- **型付き値（`FormulaValue`、`Copy`・ヒープ確保なし）**:
  - `Bool(bool)` / `I32(i32)` / `F32(f32)` / `Vec3([f32; 3])` / `Quat([f32; 4])` / `EntityRef(EntityId)` / `ComponentRef(ComponentId)`
  - すべての浮動小数点は境界で `is_finite()` を検査し、非有限値（`NaN` / `±inf`）は fail-closed で抑制（Ring 1 / Ring 2 へ出力しない）。
- **グラフ再コンパイル境界と外部値参照**:
  - `SceneStore::apply`（`scene_store/store/apply.rs`）の `logic_mutation_rev` 更新対象に `ComponentKind::FormulaRoot` / `ComponentKind::FormulaNode` および配下子 Slot の構造変化を追加し、グラフ構造が変わった tick のみフラットな SoA IR へ再コンパイルする。
  - 外部コンポーネントの汎用レジストリ読取（`FORMULA_NODE_SOURCE_FIELD_ID`）はグラフ抽出時にキャッシュせず、**毎 tick 評価時に `SceneStore` から対象コンポーネントの現在プロパティをゼロアロケーションで直接参照**する（外部値更新のたびにグラフ全体を再コンパイルしない）。
- **2 レーン評価と循環隔離の厳密分離**:
  1. **Dataflow レーン（連続評価）**: 純粋 Dataflow 依存辺（`IN_A` / `IN_B` / `IN_C`）に対して Kahn トポロジカルソートと循環隔離を行い、定常 60Hz tick をゼロアロケーションで評価する。
  2. **Impulse レーン（離散イベント駆動）**: `OnButtonPress`（`UI_BUTTON_PULSE` 変化）・`OnTimer`（周期到達）・`OnGrabStart` / `OnGrabEnd`（`FORMULA_NODE_SOURCE_ENTITY` の Grab 状態立ち上がり／立ち下がり）・`OnPulse`（手動トリガー）を起点に、有限ステップ予算（`MAX_IMPULSE_STEPS_PER_TICK`）内で発火する。
  3. **`StateVar` フィードバック辺の扱い（トグル回路の成立）**: `StateVar` ノードは「現 tick の保持値を読む Dataflow 出力」と「Impulse 発火時に新値を書き込む `SetVar` 副作用」を分離する。`SetVar → StateVar` の書込辺は **Impulse フィードバック辺** として Kahn の Dataflow 循環検査から除外する（同一 tick の Dataflow 評価は更新前の `StateVar` 値を参照し、後続の Impulse レーンが `StateVar` を更新する）。これにより `door_open = !door_open` のようなトグル回路が循環隔離されず決定論的に動作する。
- **Ring 1 / Ring 2 出力ルーティングと汎用レジストリ検証（fail-closed）**:
  - 汎用レジストリ読取・書込（`Bool` / `U32Enum` / `F32Range` / `F32Positive` / `F32x3` / `F32x4` / `ColorRgba`）は `known_field_id` + `ComponentSpec` + `(spec.validate)` で fail-closed 検証し、`FORMULA_NODE_FIELD_CHANNEL` 指定時は対象プロパティの他チャネルを保持したまま指定チャネルのみ抽出・部分書込する。
  - `Logic` / `FormulaRoot` / `FormulaNode` 自身への自己書換は従来どおり fail-closed 拒否する。
  - **Ring 2（`VolatileRing2Effect`）**: 既存 `protocol/proto/render_frame.proto` の契約に従い、連続 Transform Delta および `VolatileVisualOverride`（`LightIntensity` / `MaterialEmissive`）を `scene_rev` 非更新で 60Hz 配信する。
  - **Ring 1（`Ring1DiscreteEffect`）**: 上記以外の汎用コンポーネント書込および Impulse 起点の離散遷移は `MAX_RING1_WRITES_PER_SEC_PER_COMPONENT` でレート制限し、`apply_logic_ring1_effect`（`PropValue::F32x3` エンコードを含む）で適用する。
- **既存 `ComponentKind::Logic`（discriminant = 3）との互換**:
  - 既存 S15/S20/S28 の `ComponentKind::Logic` ノードは同一 `DualAstKernel` 内で並存評価し、既存ワールド・テスト・デモを破壊しない。

### 2.3 Dual Representation（② Formula テキスト DSL ⇄ 子 Slot 群）

```text
// Formula DSL 構文イメージ（宣言的・正規化可能）
bind slider_val = comp(1042).SLIDER_VALUE;
bind lamp_light = comp(2010);
bind btn_pulse  = comp(1050).UI_BUTTON_PULSE;
bind door_slot  = entity(3001);

var door_open: bool = false;

drive lamp_light.LIGHT_COLOR_RGBA.w = lerp(0.2, 4.0, slider_val);

on pulse(btn_pulse) {
    door_open = !door_open;
    set door_slot.NODE_ACTIVE = door_open;
}
```

- **グラフ → テキスト（決定論的フォーマット）**: `FormulaRoot` 配下の子 Slot 群から一意の順序（`ComponentId` 昇順／トポロジカル順）で正規化 Formula テキストをいつでも生成する。各子 Slot の `NODE_NAME` が空・DSL 非識別子文字を含む・グラフ内重複している場合は、`n_<component_id>` へ決定論的に正規化する。
- **テキスト → グラフ（AST Diff + 現行プロトコル整合 2 段階適用）**:
  - テキスト編集を確定（Apply）すると、パーサ＋型検証器が AST を構築する。構文エラー・型不一致・未解決参照・予算超過時は **fail-closed で拒否し、Op を 1 件も発行せず既存 `SceneStore` および他グラフへ影響を与えない**。
  - Diff マッチングは子 Slot の `NODE_NAME`（有効な一意識別子）の一致を優先し、重複・未命名ノードは `ComponentId` 昇順で決定論的にタイブレークして、既存ノードの `EntityId` / `ComponentId` および Unpack 時の 3D 配置座標を維持する。
  - 現行 `client/host-server/src/edit/batch.rs` は `CreateNode` の `new_entity_id != 0` を `PAYLOAD` 拒否（ホスト側採番）し、かつ 1 バッチ上限が `MAX_EDIT_BATCH_OPS = 32` であるため、差分適用は次の 2 経路を明確に使い分ける（`protocol/` のワイヤ変更不要）：
    1. **既存ノードの変更・結線変更・削除のみ**: S13 `apply_batch`（`SetField` / `Despawn` のみ、最大 32 Op）で **1 `scene_rev`** に原子的適用（32 Op 超は上限エラーで fail-closed 拒否）。
    2. **新規ノード追加を含む場合**:
       - **フェーズ A（新規子 Slot 群の一括原子生成）**: 新規ノード子 Slot＋`FormulaNode`＋初期プロパティ＋新規ノード間内部参照リマップを **1 回の `EditSpawnPrefab`**（`parent_entity_id = formula_root_entity_id`）で原子生成し、ホスト確定 `EditCommit` の `entity_remap` / `component_remap` から実 ID を取得する（グラフ丸ごと新規作成はフェーズ A のみで完全原子完了）。
       - **フェーズ B（既存ノードとの結線更新・不要ノード削除）**: 取得した実 ID を使って既存ノードの `SetField` と不要ノードの `Despawn` を S13 `apply_batch`（最大 32 Op）で適用する（フェーズ A 失敗時は即中止・無変更。フェーズ B が失敗した場合は診断を表示し、既存 Undo / 再 Apply で復旧する）。
- **権限・セキュリティ境界の維持**:
  - `FormulaRoot` / `FormulaNode` の作成・移動・結線・Pack/Unpack・テキスト Apply はすべて既存の署名付き `EditProposal` → `host-server/src/edit/` の通常シーン編集権限 **`EDIT_SCENE`**（＋ `SCENE_FLAG_LOCKED` / SoftLease / CAS）で検証する。共有 `SceneInspector` パネル上の操作（選択切替等）のみ従来どおり **`OPERATE_INSPECTOR`** で検証し、検証スキップや権限緩和は一切行わない。

---

## 3. コンポーネント Discriminant・`edit_field_id` 割り当て

`protocol/src/edit_field_ids.rs` の `k * 100 ..= k * 100 + 99` 規約に従い、現行最大 `ContextRadialRoot = 30` に続く `31`・`32` を割り当てる。あわせて `client/shared-sim/src/scene_store/components/spec.rs` の `FieldValueKind` へ `U32Range { min: u32, max: u32 }` を追加し、汎用 `u32` フィールド（スキーマバージョン・`field_id`・整数定数）を型安全に表現する。

| `ComponentKind` | Discriminant | `ComponentRole` | 追加フィールド / 帯域 | `FieldValueKind`・仕様（fail-closed 検証） | 導入スライス |
|:---|---:|:---|:---|:---|:---|
| `FormulaRoot`（新規） | `31` | `ComponentRole::Logic` | 帯域 `3100..=3199`<br>・`FORMULA_ROOT_UNPACKED = 3100`<br>・`FORMULA_ROOT_ENABLED = 3101`<br>・`FORMULA_ROOT_SCHEMA_VERSION = 3102` | ・`Bool`（既定 `false`＝Packed）<br>・`Bool`（既定 `true`＝評価有効）<br>・`U32Range { min: 1, max: 1 }`（既定 `1`、未知バージョンは評価拒否） | [s-909](../slices/world-editing/s-909-formula-components-and-typed-ir.md) |
| `FormulaNode`（新規） | `32` | `ComponentRole::Logic` | 帯域 `3200..=3299`<br>・`FORMULA_NODE_OP = 3200`<br>・`FORMULA_NODE_VALUE_TYPE = 3201`<br>・`FORMULA_NODE_IN_A = 3202`<br>・`FORMULA_NODE_IN_B = 3203`<br>・`FORMULA_NODE_IN_C = 3204`<br>・`FORMULA_NODE_IMPULSE_IN = 3205`<br>・`FORMULA_NODE_SOURCE_ENTITY = 3206`<br>・`FORMULA_NODE_SOURCE_FIELD_ID = 3207`<br>・`FORMULA_NODE_TARGET_ENTITY = 3208`<br>・`FORMULA_NODE_TARGET_COMPONENT = 3209`<br>・`FORMULA_NODE_TARGET_FIELD_ID = 3210`<br>・`FORMULA_NODE_FIELD_CHANNEL = 3211`<br>・`FORMULA_NODE_CONST_F32X4 = 3212`<br>・`FORMULA_NODE_CONST_U32 = 3213` | ・`U32Enum`（ノード演算種別）<br>・`U32Enum`（`FormulaValueType`）<br>・`ComponentRef { accepts: None }`（入力ポート A/B/C・Impulse）<br>・`EntityRef`（入力監視対象 Entity：`OnGrabStart`/`OnGrabEnd` 等）<br>・`U32Range { min: 0, max: 100_000 }`（外部読取 `field_id`、`0` = ノード出力）<br>・`EntityRef` / `ComponentRef { accepts: None }`（出力先）<br>・`U32Range { min: 0, max: 100_000 }`（出力先 `field_id`、`known_field_id` 検証）<br>・`U32Enum`（チャネル：`0=Whole, 1=X/R, 2=Y/G, 3=Z/B, 4=W/A`）<br>・`F32x4 { labels, min, max }`（定数ペイロード、finite 検証）<br>・`U32Range { min: 0, max: u32::MAX }`（整数・Enum・フラグ定数） | [s-909](../slices/world-editing/s-909-formula-components-and-typed-ir.md) |

※ ノード識別子／表示名は子 Slot の既存 `NODE_NAME`（`edit_field_id::NODE_NAME = 8`）を単一利用する。`SimArena` の `arena_summary_bit` は双方とも `Some(crate::sim_arena::COMP_LOGIC)` を投影し、描画・物理・Grab サマリビット（`COMP_MESH_RENDER` / `COMP_COLLIDER` / `COMP_GRABBABLE` / `COMP_RIGID_BODY`）は一切立てない。

---

## 4. 依存関係とスライス一覧（1 PR ≈ 1 スライス）

```mermaid
flowchart TB
  P["前提: 既存 dual_ast (S15–S28 / s-868)"]
  P905["前提: s-905（参照グラブ）"]

  S1["s-909 #909<br/>Slice 1 (Phase 1): FormulaRoot / FormulaNode 登録・型付き複数ポート AST 基盤"]
  S2["s-910 #910<br/>Slice 2 (Phase 1): Dataflow / Impulse 2 レーン SoA Kernel・汎用駆動・Handover 拡張"]
  S3["s-911 #911<br/>Slice 3 (Phase 2): Formula テキスト DSL パーサ・型検証・正規化フォーマッタ"]
  S4["s-912 #912<br/>Slice 4 (Phase 2): Formula テキスト ⇄ 子 Slot 群の双方向 Diff Apply・テキスト面 UI"]
  S5["s-913 #913<br/>Slice 5 (Phase 3): Unpacked Zero-SubSlot 3D インスタンシングノード＆ワイヤー描画"]
  S6["s-914 #914<br/>Slice 6 (Phase 3): 空間ノード掴み移動・ポート結線・Pack/Unpack・複数人同時編集統合"]

  P --> S1
  S1 --> S2
  S1 --> S3
  S1 --> S5
  S2 --> S4
  S3 --> S4
  S2 --> S6
  S4 --> S6
  S5 --> S6
  P905 --> S6
```

| 順 | Phase | スライス | Issue | 目的 | 主変更境界 | 依存 |
|:---|:---|:---|:---|:---|:---|:---|
| 1 | Phase 1（① Kernel） | [s-909](../slices/world-editing/s-909-formula-components-and-typed-ir.md) | [#909](https://github.com/FRICK-ELDY/alchemy/issues/909) | `FormulaRoot` / `FormulaNode` 登録、`FieldValueKind::U32Range`、`logic_mutation_rev` 更新、型付き複数ポート AST 抽出 | `protocol` / `shared-sim` / `client/app` / `host-server` / `architecture` | — |
| 2 | Phase 1（① Kernel） | [s-910](../slices/world-editing/s-910-formula-dataflow-impulse-kernel.md) | [#910](https://github.com/FRICK-ELDY/alchemy/issues/910) | Dataflow / Impulse 2 レーン SoA 実行器、チャネル部分駆動、汎用レジストリ読取/書込、Ring 1/2 分離、Handover 拡張 | `protocol` / `shared-sim` / `host-server` / `architecture` | s-909 |
| 3 | Phase 2（② DSL） | [s-911](../slices/world-editing/s-911-formula-dsl-parser-and-formatter.md) | [#911](https://github.com/FRICK-ELDY/alchemy/issues/911) | 宣言的 Formula テキスト DSL のパーサ・型検証器・正規化フォーマッタ（fail-closed 隔離） | `shared-sim` / `architecture` | s-909 |
| 4 | Phase 2（② DSL） | [s-912](../slices/world-editing/s-912-formula-dsl-scene-diff-apply.md) | [#912](https://github.com/FRICK-ELDY/alchemy/issues/912) | `FormulaRoot` 子 Slot 群 ⇄ Formula テキストの双方向 Diff Apply（`EditSpawnPrefab`＋S13 `apply_batch`）とテキスト面 UI | `shared-sim` / `client/app` / `host-server` / `architecture` | s-910, s-911 |
| 5 | Phase 3（③ Editor） | [s-913](../slices/world-editing/s-913-formula-spatial-node-renderer-and-wires.md) | [#913](https://github.com/FRICK-ELDY/alchemy/issues/913) | Unpacked ノードの Zero-SubSlot 3D インスタンシング描画（カード・ポート・非共面 3D ベジェワイヤー・MSDF＝定数 3 パス） | `client/app` / `architecture` | s-909 |
| 6 | Phase 3（③ Editor） | [s-914](../slices/world-editing/s-914-formula-spatial-node-wiring-and-pack-unpack.md) | [#914](https://github.com/FRICK-ELDY/alchemy/issues/914) | 3D 空間ノード掴み移動・ポート結線（`shared-sim` 接続事前検証）・`s-905` 参照グラブ連携・Pack/Unpack・複数人編集統合 | `shared-sim` / `client/app` / `host-server` / `architecture` | s-910, s-912, s-913, s-905 |

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライスの `status` のみ更新する。

---

## 5. 非保証（本計画全体）

- シェーダー用 Dual Representation（WGSL ノードグラフ ⇄ WGSL テキスト / Naga 検証・Async PSO ビルド）との AST 統合（別ロードマップ [`lighting-materials-dual-ast.md`](lighting-materials-dual-ast.md) で扱う）
- クライアント側の楽観的ローカル予測評価（Kernel の権威評価は `host-server` 60Hz tick のみに限定する）
- `protocol/proto/render_frame.proto` の `VolatileVisualOverride` への汎用任意フィールド配信拡張（現行 2 種 `LightIntensity` / `MaterialEmissive`＋Transform Delta のみ Ring 2 とし、その他フィールドは Ring 1 レート制限へルーティング）
- テキスト同時編集用の文字単位テキスト CRDT 導入（テキスト面はローカル編集中バッファ → Apply 時 AST Diff 適用で既存 `SceneStore` CRDT へ統合する）
- `EditSpawnPrefab` と S13 `apply_batch` を跨ぐ 2 フェーズテキスト Apply 全体の単一 `scene_rev` 原子性（グラフ丸ごと新規作成・既存ノードのみの変更は 1 `scene_rev` 原子的。新規追加＋既存変更の混在時はフェーズ A 失敗＝無変更、フェーズ B 失敗時は診断＋Undo／再 Apply で復旧）
- 物理接触・視線レイキャスト・音声レベルなど外部サブシステム起点のトリガーノード群（本計画の Impulse 基盤へ後続スライスとして追加する）
- ユーザー定義の再帰関数・任意ループ・動的ヒープ配列・外部ネットワーク／ファイル I/O（サンドボックスおよび tick 予算の厳守）
- 新規外部クレートの追加（全スライスとも Pure Rust・既存依存のみで実装し、必要になった場合は `guardrails.mdc` に従い人承認へ回す）
- 認証・認可・署名検証・SoftLease・CAS・権限ゲート・ライセンス境界（MPL-2.0 / Apache-2.0）の緩和

---

← [`README.md`](../README.md) · [Grabbable 共有インスペクター計画](grabbable-inspector-and-shared-ui-plan.md) · [参照グラブ＆ヒエラルキー計画](inspector-grab-ref-and-hierarchy-plan.md)
