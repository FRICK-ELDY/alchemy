# Alchemy メモ — Resonite 風プロシージャル Box 創作：設計図

* **種別**: `memo/` 設計提案（保証・完了条件の正本は Phase1 [`../slices/world-editing/s-714`](../slices/world-editing/s-714-procedural-box-component-registry.md)–[`s-720`](../slices/world-editing/s-720-dev-tool-create-entity.md)／第2波は [`resonite-like-slot-hierarchy-plan.md`](resonite-like-slot-hierarchy-plan.md)）
* **日付**: 2026-12-15（追記 2026-12-16: 第2波 — 資産 Slot 分離・明示 Ref・ObjectRoot 内 Grab）
* **関連**: [`resonite-like-procedural-box-plan.md`](resonite-like-procedural-box-plan.md)（Phase1 · [#714](https://github.com/FRICK-ELDY/alchemy/issues/714)–[#720](https://github.com/FRICK-ELDY/alchemy/issues/720)） · [`resonite-like-slot-hierarchy-plan.md`](resonite-like-slot-hierarchy-plan.md)（第2波 · [#733](https://github.com/FRICK-ELDY/alchemy/issues/733)–[#738](https://github.com/FRICK-ELDY/alchemy/issues/738)） · [`inspector-scene-store-sim-arena.md`](inspector-scene-store-sim-arena.md) · [`../scene_store_sim_arena.md`](../scene_store_sim_arena.md) · [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`desktop-vr-controls-slice-plan.md`](desktop-vr-controls-slice-plan.md)（s-701 Dev Tool） · [Resonite Components](https://wiki.resonite.com/Category:Components/ja)
* **目的**: Resonite 相当の「空エンティティ → コンポーネント積み上げ → プロシージャル Box が掴めて見える」創作ループを、Scene Store × Sim Arena × Spatial Lens 契約の上で定義する。Phase1 で同一 Entity MVP を着陸し、第2波（s-733–s-738）で資産 Slot 分離と明示参照を着陸させた。

---

## 1. 体感ゴール（最小）

ユーザーが次を **手作業で再現できる**こと（+B 階層マクロは [s-736](../slices/world-editing/s-736-create-box-slot-hierarchy-macro.md) で着陸済み・Feel 本線 A。本設計の正道はコンポーネント積み上げまたは +B）。

1. Context（将来は Dev Tool）から **ルート階層に空エンティティ**を作る
2. Inspector 右ペインで **子エンティティ**／**親エンティティ**を作る
3. 右ペイン下部の **コンポーネントを追加**から、Resonite 風カテゴリ一覧を開き、必要コンポーネントを Attach する
4. 資産を子 Slot に置き、`MeshRenderer` が明示参照で結んだルートが、見た目付き・掴めるプロシージャル Box になる

| Resonite コンポーネント | 役割（本設計での保証） | Alchemy 側の置き場 |
|:---|:---|:---|
| [ObjectRoot](https://wiki.resonite.com/Component:ObjectRoot) | 「この Slot 以下が 1 オブジェクト」のマーク。Inspector の「オブジェクトルートへ」等の基準 | Ring 1 `ComponentKind::ObjectRoot`（マーカー。フィールドほぼ無し） |
| [Grabbable](https://wiki.resonite.com/Component:Grabbable) | 同一 ObjectRoot 配下に Collider があれば掴める | Ring 1 + Ring 2 `COMP_GRABBABLE` サマリ |
| [BoxMesh](https://wiki.resonite.com/Component:BoxMesh) | プロシージャル立方体メッシュ資産を生成 | Ring 1（Size 等）→ クライアント／host がメッシュ資産ビューを解決。子 Slot 配置可 |
| [PBS_Metallic](https://wiki.resonite.com/Component:PBS_Metallic) | Metallic-Roughness 系マテリアル | 既存 `Material` を **PBS Metallic 相当として再ラベル／分割**（MVP は現行 PBS フィールドサブセット）。子 Slot 配置可 |
| [MeshRenderer](https://wiki.resonite.com/Component:MeshRenderer) | Mesh 参照 + Material 参照で描画（明示 Ref 必須） | Ring 1 + Ring 2 `COMP_MESH_RENDER` |
| [BoxCollider](https://wiki.resonite.com/Component:BoxCollider) | 箱当たり | Ring 1 + Ring 2 `COMP_COLLIDER`。MeshRenderer と同 Slot でも、ObjectRoot 配下の別 Slot でも可 |

> **Phase1（着陸済み・互換）**: 同一 Entity に 6 Kind を載せる最小ループ。MeshRenderer は第2波以降 **明示 Ref 必須**（`0`＝非描画）。  
> **第2波（着陸済み · s-733–s-738）**: Resonite 同様に Mesh／Material を資産 Slot に置き、`MeshRenderer` が明示参照で結ぶ。BakeMesh・Material リスト複数は引き続き非保証。
---

## 2. 非交渉ルール（既存契約との整合）

[`inspector-scene-store-sim-arena.md`](inspector-scene-store-sim-arena.md) §2 を継承する。

| # | ルール | 本機能での帰結 |
|:---|:---|:---|
| 1 | 疎 SSoT は `SceneStore` のみ | 形状・掴み可否・マテリアルを Manifest 専用テーブルに増やさない |
| 2 | 1 フレーム 1 回凍結ロード | Hierarchy / Attach 一覧 / 描画解決は同一 `FrameViewPair` |
| 3 | Published 非汚染 | Create / Attach は `…/edit` → Commit。UI は Draft/Pending のみ |
| 4 | 主キーは `EntityId` / `ComponentId` | 選択・親子作成・Attach はすべて Ring 1 ID |
| 5 | 単一レジストリ | 新 Kind・カテゴリ・FieldSpec は `shared-sim::scene_store::registry` のみ |
| 6 | 認証・検証を弱めない | SoftLease / 値域検疫 / 署名をスキップしない |
| 7 | 層間インターフェース | NIF／下位層に「Box 作成」固有 API を載せない。汎用 `CreateNode` / `AttachComponent` |

---

## 3. 着陸後スナップショット（Phase1 · 2026-12-15／第2波 · 2026-12-16）

*実装前ギャップ表の後継。残ギャップのみ未着手。第2波 W7–W12（[s-733](../slices/world-editing/s-733-cross-entity-component-ref.md)–[s-738](../slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md)）は着陸済み。*

| 領域 | 現状 | 残ギャップ |
|:---|:---|:---|
| `ComponentKind` | ObjectRoot / Grabbable / BoxMesh / MeshRenderer / BoxCollider 追加済み。PBS は `Material` 表示名（discriminant 維持 · s-714） | Resonite 全 Kind・Hidden・プラグイン |
| SimArena ビット | **s-715:** `COMP_MESH_RENDER` は MeshRenderer 集約のみ（`Material.arena_summary_bit = None`） | — |
| procedural box | 第2波正道は資産 Slot 分離＋明示 Ref＋ObjectRoot Grab（s-733–s-738）。Phase1 同一 Entity 積み上げは互換。Material-only `HALF_EXTENT` 描画は s-737 で削除 | Save／再シード永続（S12）；BakeMesh；複数 Material |
| Inspector Attach | カテゴリ付きコンポーネントブラウザ（s-716） | — |
| CreateNode | Context **New Entity**＋ Inspector 子／親（s-717）。**s-736:** +B は assets/view 階層マクロ（Empty `box` → Create 連鎖 → finalize Attach＋明示 Ref） | 親作成の同一 Proposal 原子化；マクロ全体の単一 Proposal 化 |
| Context radial | **New Entity** 常設（Live ゲート · s-717） | Dev Tool 移譲（s-720；前提 s-701） |
| ComponentRef | **s-733/s-734:** クロス Entity 明示 Ref；MeshRenderer mesh/material は非ゼロ必須（`0`＝未解決＝非描画）。他 Kind の `0` 暗黙は same-entity のまま | — |
| Grab | **s-735:** ObjectRoot exclusive スコープ（移動対象＝ObjectRoot；Phase1 同一 Entity は ObjectRoot 無し時の互換） | ObjectRoot 外の祖先無制限 Collider スキャン |

---

## 4. コンポーネント・カテゴリ（Resonite 準拠の仕分け）

出典: [Category:Components/ja](https://wiki.resonite.com/Category:Components/ja)

MVP で **ブラウザに出すカテゴリ**と、その中の Kind。未実装 Kind は一覧に出さない（空カテゴリを出さない）。

| カテゴリ（表示名） | Resonite 対応 | MVP Kind（ワイヤ名） | ブラウザ表示名 | 備考 |
|:---|:---|:---|:---|:---|
| **Transform** | Transform | （なし／ノード標準 TRS はコンポーネント外） | — | Position/Rotation/Scale は Ring 2。カテゴリ枠だけ将来用に予約可 |
| **Assets** | Assets | `BoxMesh`, **`Material`（=1 維持）** | BoxMesh / **PBS Metallic** | ワイヤ Kind は `Material`。UI だけ PBS Metallic。新 discriminant `PBS_Metallic` は作らない |
| **Rendering** | Rendering | `MeshRenderer` | MeshRenderer | Mesh / Material 参照 |
| **Physics** | Physics（Wiki 上 Permissions/Physics 近傍） | `BoxCollider` | BoxCollider | MVP は Box のみ |
| **Interaction** | Interaction / Tools 近傍 | `Grabbable` | Grabbable | 同一 ObjectRoot 配下に有効 Collider が無ければ Grab 無効（第2波） |
| **Data** | Data | `ObjectRoot` | ObjectRoot | マーカー／メタ。Resonite では Uncategorized 寄りだが「オブジェクト境界」として Data に置く |
| **World** | World | `Light`（既存） | Light | 既存 Kind をブラウザへ載せるためカテゴリを固定 |
| **Uncategorized** | Uncategorized | `Logic`（既存） | Logic | 明確な親カテゴリが無いもの |

```text
コンポーネントを追加
 └─ カテゴリ一覧（Assets / Rendering / Physics / Interaction / Data / …）
     └─ Kind 一覧（表示名 + 短い説明）
         └─ Attach → EditAttachComponent
```

### 4.1 レジストリ拡張（概念）

```rust
// shared-sim::scene_store::registry（概念。実装は既存 ComponentSpec に寄せる）
pub enum ComponentCategory {
    Assets,
    Rendering,
    Physics,
    Interaction,
    Data,
    World,
    Uncategorized,
}

pub struct ComponentSpec {
    pub kind: ComponentKind,
    pub title: &'static str,
    pub category: ComponentCategory,
    pub arena_summary_bit: Option<u64>,
    pub fields: &'static [FieldSpec],
}
```

**保証する**: ブラウザは `ComponentSpec::category` だけで仕分ける（UI にハードコード列挙を増やさない）。  
**保証しない**: Resonite 全カテゴリ・全コンポーネントの網羅、Hidden Components、プラグインカスタム。

---

## 5. プロシージャル Box の階層と参照契約

### 5.1 推奨エンティティ構成（Resonite 学習用の正道）

**第2波の正道（+B 出力階層 · s-736／s-738 着陸済み）:**

```text
box          ← ObjectRoot + Grabbable
├ assets
│ ├ mesh     ← BoxMesh
│ └ material ← Material（表示名: PBS Metallic）
└ view
  └ render   ← MeshRenderer + BoxCollider
```

| owner | 役割 |
|:---|:---|
| `box` | オブジェクト境界。**Grab で動かす Transform の正本**（ObjectRoot + Grabbable）。子孫 Slot は親子 Transform で追随する |
| `assets/mesh`・`assets/material` | 資産コンポーネントのみ（描画・物理の実行面を持たない） |
| `view/render` | 描画（MeshRenderer；**描画 half-extent の正本は解決済み BoxMesh.Size**）と当たり形状（BoxCollider；**ヒット／Cuboid Size の正本は BoxCollider.Size**）。host は当たり Size を Collider から読み、**Cuboid／Grab の移動対象 Entity は ObjectRoot（`box`）に結合**する（Collider 載体だけを動かして ObjectRoot を取り残さない） |
**Phase1 着陸形（互換・学習用の短い積み上げ）** — 第2波完了後も手作業で再現可能だが、+B マクロの出力ではない:

```text
[Box] Entity  ← ObjectRoot, Grabbable, BoxCollider, MeshRenderer, BoxMesh, Material
```

### 5.2 参照の解き方（第2波正本）

| 参照 | 規則 |
|:---|:---|
| `MeshRenderer.mesh` | 明示 `ComponentRef` 必須。`0`／未設定＝未解決＝**非描画**。解決条件: attached・enabled・Kind=`BoxMesh`（**owner は異なってよい**） |
| `MeshRenderer.material` | 同上規則で Kind=`Material`（表示名 PBS Metallic） |
| `Grabbable` | **Grabbable が属する ObjectRoot 部分木**（ObjectRoot 載体自身＋その子孫 Entity）に有効 `BoxCollider` が無ければ Grab ヒット対象にしない。解釈は「ObjectRoot 部分木」で固定（Grabbable 載体の子孫だけ、ではない）。ObjectRoot 外の祖先無制限スキャンは非保証 |
| `ObjectRoot` | マーカー。オブジェクト境界・Grab スコープの上端・**Grab 移動の Transform owner**。Hierarchy「オブジェクト単位」操作の基準（後続 UI） |

**Phase1 互換メモ:** MeshRenderer の mesh／material は第2波で明示 Ref 必須（W8／s-734）。Grab は ObjectRoot スコープが正本（W9／s-735）；ObjectRoot が無い同一 Entity 積み上げは互換として残る。他 Kind の `0`→same-entity min id 暗黙は MeshRenderer 以外で継続。

### 5.3 フィールド MVP（Resonite から削る）

| Kind | MVP フィールド | 明示的にやらない |
|:---|:---|:---|
| ObjectRoot | Enabled のみ | RemoveChildrenObjectRoots 等 |
| Grabbable | Enabled, Scalable（既存 Scale 操作と整合する範囲） | Steal / Receivable / UserFilter / SyncDelegate |
| BoxMesh | Size (f32x3)＝ローカル半寸法の正本、任意 UVScale | BakeMesh, ColorProfile, HighPriorityIntegration |
| Material（表示 PBS Metallic） | AlbedoColor, Metallic, Roughness（または Smoothness→Roughness 変換）, EmissiveColor | 全テクスチャマップ、Detail、RenderQueue |
| MeshRenderer | Mesh Ref, Material Ref, Enabled | Material リスト複数、ShadowCast 詳細、Submesh split |
| BoxCollider | **Size (f32x3)＝ローカル半寸法**を Ring 1 正本（`BoxMesh.Size` と同単位。未設定時のみ Entity の Ring 2 Scale を一様スケールとしてフォールバック）。`Size` と Transform Scale の二重駆動はしない | 複合コライダ、トリガー詳細の全オプション |

**Size 二重:** `BoxMesh.Size` と `BoxCollider.Size` は別正本のまま。同期 UI は本設計の非保証。

### 5.4 形状 SSoT と旧経路（S12 整合）

| 経路 | 扱い |
|:---|:---|
| **正道** | `BoxMesh.Size` → SimPatch / procedural メッシュ。描画は `MeshRenderer`＋明示解決済み mesh/material。物理は `BoxCollider` owner |
| **読むことを禁止する（正道ノード）** | Manifest 専用 `box_defs`、ノード `HALF_EXTENT` / `PRIMITIVE_KIND` を新作成ノードの形状正本にしない |
| **互換（W11／[s-737](../slices/world-editing/s-737-procedural-box-legacy-path-removal.md) · 削除済み）** | Material のみ由来の `HALF_EXTENT` 描画フォールバックは **removed**（`MATERIAL_ONLY_DRAW_FALLBACK_RETENTION="removed"`）。コンポーネント無し Manifest／primitive の `HALF_EXTENT` 読取は互換として残存 |
---

## 6. UI 設計図

### 6.1 Context メニュー（仮置き → Dev Tool 移譲）

```mermaid
flowchart LR
  Ctx["Context Radial"] -->|"今"| NewRoot["新規エンティティ<br/>（ルートに Empty）"]
  NewRoot -->|"EditCreateNode<br/>parent=0"| Store["SceneStore"]
  Dev["Dev Tool 項目<br/>（s-720 · 前提 s-701）"] -.->|"将来移譲"| NewRoot
```

| 項目 | 動作 | 備考 |
|:---|:---|:---|
| **新規エンティティ** | `CreateNode { parent_entity_id: 0, primitive_kind: EMPTY, … }` | ルート直下。ラベルは日本語 UI 方針に合わせ「新規エンティティ」 |
| 配置 | Context radial の常設項目（Save/Duplicate と同様に Live 条件を検討） | **コード上 `ContextItemId::CreateEntity` 等を独立 ID にし、後で Dev Tool へ移すだけにできること** |

**保証しない（本フェーズ）**: Dev Tool 先端からの Create、Create New ウィザード（Box プリセット一式）。

### 6.2 Inspector 右ペイン（選択後）

```text
┌─ Hierarchy（左）─┬─ Inspector（右）─────────────────────┐
│ Root             │ Entity: Box                         │
│  └─ Box  ◀選     │ Name / Active                        │
│                  │ [子にエンティティを作成]               │
│                  │ [親にエンティティを作成]               │
│                  │ ── Components ──                     │
│                  │  ObjectRoot …                        │
│                  │  …                                   │
│                  │ [コンポーネントを追加]                 │
└──────────────────┴─────────────────────────────────────┘
         │                            │
         │                            ▼
         │              ┌─ Component Browser ─┐
         │              │ Assets              │
         │              │  · BoxMesh          │
         │              │  · PBS Metallic     │  ← wire: Material
         │              │ Rendering           │
         │              │  · MeshRenderer     │
         │              │ World · Light       │
         │              │ …                   │
         │              └─────────────────────┘
```

| ボタン | セマンティクス | EditOp |
|:---|:---|:---|
| **子にエンティティを作成** | 選択 Entity を親とする Empty | `CreateNode { parent = selected }` |
| **親にエンティティを作成** | 新しい Empty を作り、選択 Entity をその子へ Reparent（選択の旧親が新ノードの親） | **MVP 正本は 2 Commit 連鎖**: (1) `CreateNode` → `EditCommit.new_entity_id` 待ち (2) その ID で `Reparent`。**Reparent 失敗時は Create を自動 Undo 1 段**し孤児 Empty を残さない（手動 Undo 依存にしない）。**同一 `EditProposal` 内の原子バッチは非保証**（`EditCreateNode.new_entity_id` は提案時 0・ホスト採番のため、後続 `Reparent` が同一バッチで新 ID を参照できない。`SpawnPrefab` 式 local remap 拡張は本鎖の外＝要別スライス） |
| **コンポーネントを追加** | ブラウザを開き、Kind 選択で Attach | `AttachComponent` |

Create Box（+B）:

- **Phase1（s-719）**: Empty + 6 Kind を同一 Entity に Attach（旧マクロ・互換）
- **第2波（W10／[s-736](../slices/world-editing/s-736-create-box-slot-hierarchy-macro.md) 着陸済み）**: §5.1 階層マクロ（assets / view / 明示 Ref）が正本。手作業のコンポーネントブラウザ経路も同等の階層を組めること

Sphere 等の他プリミティブマクロは本設計の非保証（別スライス候補）。

### 6.3 Spatial Lens 制約

- Zero-String / 構造化 `binding_id` を維持。カテゴリ名・ Kind 名はレジストリの `&'static str` を GPU テキストへ載せる既存経路に乗せる
- ブラウザは Lens 内オーバーレイ（モーダル相当）とし、World に UIX Slot を生やさない

---

## 7. データフロー

```mermaid
flowchart TB
  classDef ui fill:#1b4332,stroke:#74c69d,color:#fff
  classDef wire fill:#5c4d7a,stroke:#c4b5fd,color:#fff
  classDef store fill:#005f73,stroke:#94d2bd,color:#fff
  classDef arena fill:#9b2226,stroke:#f4a261,color:#fff
  classDef gpu fill:#b7410e,stroke:#ffd8a8,color:#fff

  UI["Context / Inspector Lens"]:::ui
  Edit["…/edit EditProposal<br/>CreateNode / Reparent / Attach"]:::wire
  Host["host quarantine + LiveEditLedger"]:::store
  SS["SceneStore Ring1"]:::store
  Patch["SimPatch bits / procedural params"]:::arena
  Arena["SimArena Ring2"]:::arena
  Resolve["Mesh/Material 解決<br/>明示 ComponentRef<br/>（クロス Entity 可）"]:::gpu
  Draw["GPU draw + Grab hit<br/>（ObjectRoot 内）"]:::gpu

  UI --> Edit --> Host --> SS
  SS --> Patch --> Arena
  SS --> Resolve
  Arena --> Draw
  Resolve --> Draw
```

1. UI が `InspectorAction` / `ContextItemId` を発火
2. 既存 `inspector_edit` / bus が署名付き `EditOp` を put（階層マクロは Create／Attach／SetField の Commit 連鎖）
3. Host がレジストリ検証 → `SceneStore` 適用 → `EditCommit`
4. `BoxMesh` / `BoxCollider` / `Grabbable` / `MeshRenderer` の Attach・Enabled・Ref 変化がサマリビットと procedural パラメータへ投影
5. クライアント描画が `MeshRenderer` + **明示解決済み** mesh／PBS でドロー；Grab が同一 ObjectRoot 部分木の Collider+Grabbable を見る
6. 描画 half-extent は MeshRenderer owner。当たり Size は BoxCollider。**Grab／host Cuboid の移動対象は ObjectRoot**（Size は子孫 Collider から読む）
---

## 8. Kind 導入と既存 `Material` / `COMP_MESH_RENDER` の扱い

| 方針 | 内容 |
|:---|:---|
| **A（推奨・段階的）** | 新 Kind: `ObjectRoot`, `Grabbable`, `BoxMesh`, `MeshRenderer`, `BoxCollider`。`Material`（=1）は **ワイヤ名・discriminant 維持**、ブラウザ表示名のみ `PBS Metallic` |
| **B（破壊的）** | `Material` → `PBS_Metallic` リネーム + PROTOCOL_PIN | **本フェーズでは採らない** |

### 8.1 サマリビット移行（自己矛盾の解消）

**着陸後（W1 / s-715 完了）:** `Material.arena_summary_bit = None`。描画の有無は **`MeshRenderer` がサマリを持つ**（有効な MeshRenderer が 1 つ以上 → `COMP_MESH_RENDER`）。

| 段階 | `Material` の `arena_summary_bit` | `MeshRenderer` | 描画条件 |
|:---|:---|:---|:---|
| **W0（完了）** | 当面 `COMP_MESH_RENDER` のまま（破壊しない） | Kind・FieldSpec・カテゴリのみ。実行投影は切替えない | レジストリのみ |
| **W1（完了 · s-715）** | **`None`**（Material 単独では MESH_RENDER を立てない） | `Some(COMP_MESH_RENDER)`；投影・描画を Renderer 基準へ切替 | **有効 MeshRenderer + 解決済み mesh/material**（当時は `0` 暗黙可） |
| **第2波 W8（完了 · s-734）** | — | 明示 Ref 必須（`0`＝未解決） | 有効 MeshRenderer + **明示**解決済み mesh/material のみ |
| **第2波 W11（完了 · s-737）** | — | — | Material-only `HALF_EXTENT` フォールバック **削除**（`RETENTION="removed"`） |

二重点灯禁止: 同一 Entity に Material と MeshRenderer が両方あっても、`COMP_MESH_RENDER` は Renderer 側の集約結果のみ。Material の Enabled はマテリアル有効性に使い、サマリビットは動かさない（W1 以降）。

---

## 9. 保証する / しない（設計単位）

| 保証する | 保証しない |
|:---|:---|
| Context からルート Empty 作成（後で Dev Tool へ移せる ID 分離） | Dev Tool への移譲実装そのもの（[s-720](../slices/world-editing/s-720-dev-tool-create-entity.md)；前提 [s-701](../slices/world-editing/s-701-dev-tool-tip-open-inspector.md)） |
| Inspector 右ペインの子作成・親作成（親は 2 Commit） | 同一 Proposal 原子バッチ、複雑な階層ウィザード、SpawnPrefab 式 remap |
| カテゴリ付きコンポーネント追加 UI（レジストリ駆動） | Resonite 全カテゴリ・Hidden・プラグイン |
| Phase1（着陸済み）: 同一 Entity 6 種積み上げでセッション内 Late Join 後も見える・掴める | BakeMesh、複数 Material、Save 永続（S12） |
| 第2波（[s-733](../slices/world-editing/s-733-cross-entity-component-ref.md)–[s-738](../slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md) 着陸済み）: 資産 Slot 分離＋明示 ComponentRef＋ObjectRoot 部分木 Grab（移動は ObjectRoot）；+B が §5.1 階層を生成；Material-only `HALF_EXTENT` 描画フォールバック削除 | ObjectRoot 外の祖先無制限 Collider Grab；BoxMesh/Collider Size 同期 UI；Sphere マクロ；BakeMesh；複数 Material；Save 永続（S12） |
| SoftLease / 検疫を通した共同編集 | ProtoFlux、ユーザー任意スクリプト |
| 単一レジストリへの Kind/Field 追加；W1 で MESH_RENDER サマリを MeshRenderer へ移管 | 新規外部クレート無断追加 |
---

## 10. 関連リンク（Resonite）

- [Category:Components/ja](https://wiki.resonite.com/Category:Components/ja)
- [ObjectRoot](https://wiki.resonite.com/Component:ObjectRoot)
- [Grabbable](https://wiki.resonite.com/Component:Grabbable)
- [BoxMesh](https://wiki.resonite.com/Component:BoxMesh)
- [PBS Metallic](https://wiki.resonite.com/Component:PBS_Metallic)
- [MeshRenderer](https://wiki.resonite.com/Component:MeshRenderer)
- [BoxCollider](https://wiki.resonite.com/Component:BoxCollider)
- [Dev Tool](https://wiki.resonite.com/Dev_Tool)（Create 移譲先の将来像）
