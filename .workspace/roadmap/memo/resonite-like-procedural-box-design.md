# Alchemy メモ — Resonite 風プロシージャル Box 創作：設計図

* **種別**: `memo/` 設計提案（保証・完了条件の正本は [`../slices/world-editing/s-714`](../slices/world-editing/s-714-procedural-box-component-registry.md)–[`s-720`](../slices/world-editing/s-720-dev-tool-create-entity.md)）
* **日付**: 2026-12-15
* **関連**: [`resonite-like-procedural-box-plan.md`](resonite-like-procedural-box-plan.md)（実施計画 · [#714](https://github.com/FRICK-ELDY/alchemy/issues/714)–[#720](https://github.com/FRICK-ELDY/alchemy/issues/720)） · [`inspector-scene-store-sim-arena.md`](inspector-scene-store-sim-arena.md) · [`../scene_store_sim_arena.md`](../scene_store_sim_arena.md) · [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`desktop-vr-controls-slice-plan.md`](desktop-vr-controls-slice-plan.md)（s-701 Dev Tool） · [Resonite Components](https://wiki.resonite.com/Category:Components/ja)
* **目的**: Resonite 相当の「空エンティティ → コンポーネント積み上げ → プロシージャル Box が掴めて見える」最小創作ループを、既存の Scene Store × Sim Arena × Spatial Lens 契約を壊さずに定義する。

---

## 1. 体感ゴール（最小）

ユーザーが次を **手作業で再現できる**こと（プリセット 1 ボタン生成は後続でも可。本設計の正道はコンポーネント積み上げ）。

1. Context（将来は Dev Tool）から **ルート階層に空エンティティ**を作る
2. Inspector 右ペインで **子エンティティ**／**親エンティティ**を作る
3. 右ペイン下部の **コンポーネントを追加**から、Resonite 風カテゴリ一覧を開き、必要コンポーネントを Attach する
4. 次のセットを付けたルートが、見た目付き・掴めるプロシージャル Box になる

| Resonite コンポーネント | 役割（本設計での保証） | Alchemy 側の置き場 |
|:---|:---|:---|
| [ObjectRoot](https://wiki.resonite.com/Component:ObjectRoot) | 「この Slot 以下が 1 オブジェクト」のマーク。Inspector の「オブジェクトルートへ」等の基準 | Ring 1 `ComponentKind::ObjectRoot`（マーカー。フィールドほぼ無し） |
| [Grabbable](https://wiki.resonite.com/Component:Grabbable) | Collider がある Slot を掴める | Ring 1 + Ring 2 `COMP_GRABBABLE` サマリ |
| [BoxMesh](https://wiki.resonite.com/Component:BoxMesh) | プロシージャル立方体メッシュ資産を生成 | Ring 1（Size 等）→ クライアント／host がメッシュ資産ビューを解決 |
| [PBS_Metallic](https://wiki.resonite.com/Component:PBS_Metallic) | Metallic-Roughness 系マテリアル | 既存 `Material` を **PBS Metallic 相当として再ラベル／分割**（MVP は現行 PBS フィールドサブセット） |
| [MeshRenderer](https://wiki.resonite.com/Component:MeshRenderer) | Mesh 参照 + Material 参照で描画 | Ring 1 + Ring 2 `COMP_MESH_RENDER` |
| [BoxCollider](https://wiki.resonite.com/Component:BoxCollider) | 箱当たり | Ring 1 + Ring 2 `COMP_COLLIDER` |

> **Resonite との差分（意図的）**: Resonite は Mesh／Material を「資産コンポーネント」として Slot に置き、`MeshRenderer` が参照で結ぶ。Alchemy MVP は **同一 Entity 上の ComponentRef／同一 Slot 既定解決**で足りる。アセット Slot 分離・BakeMesh・Material リスト複数は非保証。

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

## 3. 現状ギャップ（コード根拠）

| 領域 | 現状 | ギャップ |
|:---|:---|:---|
| `ComponentKind` | `Material` / `Light` / `Logic` のみ（`registry.rs`） | ObjectRoot / Grabbable / BoxMesh / MeshRenderer / BoxCollider が無い。PBS は `Material` に畳み込み |
| SimArena ビット | `COMP_MESH_RENDER` / `COMP_COLLIDER` / `COMP_GRABBABLE` 定数は存在。現行は **`Material` → `COMP_MESH_RENDER`** | `MeshRenderer` 導入後はサマリの持ち主を Renderer 側へ移す必要がある（§8） |
| procedural box | `SimArena::procedural_box` カラムあり。ノード `HALF_EXTENT` / `PRIMITIVE_KIND`・`box_defs` ミラーが併存しうる | 正道は `BoxMesh`（SceneStore）。旧経路は期限付き互換（§5.4） |
| Inspector Attach | `+ Material` / `+ Light` 固定ボタン | カテゴリ付きコンポーネントブラウザが無い |
| CreateNode | Empty / Box / Sphere / Light ショートカットあり（選択下に子作成） | 「Resonite 流のコンポーネント積み上げ」ではない。**親作成**・Context のルート作成が無い |
| Context radial | Undo / Redo / Inspector / Scale /（Grab 時）Save / Duplicate | **新規エンティティ（ルート）**ボタン無し。将来 Dev Tool 移譲を見据えた仮置きが必要 |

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
| **Interaction** | Interaction / Tools 近傍 | `Grabbable` | Grabbable | Collider 必須は実行時保証（無いと Grab 無効） |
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

Resonite ではしばしば **1 Slot に ObjectRoot + Grabbable + Collider + MeshRenderer** を載せ、Mesh／Material 資産は同 Slot または子に置く。Alchemy MVP の推奨:

```text
[Box] Entity  ← ObjectRoot, Grabbable, BoxCollider, MeshRenderer
  （同一 Entity 上） BoxMesh, Material（表示名: PBS Metallic）
```

または学習しやすさ優先で資産を子に分離（将来）:

```text
[Box] Entity          ← ObjectRoot, Grabbable, BoxCollider, MeshRenderer
  └─ [Mesh]           ← BoxMesh
  └─ [Mat]            ← Material（表示名: PBS Metallic）
```

**MVP 既定は同一 Entity 載せ**（Create／Attach 手順が短く、参照解決が単純）。子分離は非保証。

### 5.2 参照の解き方（MVP）

| 参照 | MVP 規則 |
|:---|:---|
| `MeshRenderer.mesh` | `ComponentRef`。未設定（0）時は同一 Entity 上の **attached かつ enabled な `BoxMesh` のうち、`ComponentId` 昇順で最小**を暗黙解決。明示 Ref があればそれを優先（無効・他 Entity なら未解決＝非描画） |
| `MeshRenderer.material` | 同上規則で同一 Entity 上の **`Material`（表示名 PBS Metallic）** |
| `Grabbable` | **MVP は同一 Entity 上**に有効 `BoxCollider` が無ければ Grab ヒット対象にしない。祖先 Collider 参照は非保証 |
| `ObjectRoot` | マーカーのみ。Hierarchy「オブジェクト単位」操作の基準（後続 UI） |

### 5.3 フィールド MVP（Resonite から削る）

| Kind | MVP フィールド | 明示的にやらない |
|:---|:---|:---|
| ObjectRoot | Enabled のみ | RemoveChildrenObjectRoots 等 |
| Grabbable | Enabled, Scalable（既存 Scale 操作と整合する範囲） | Steal / Receivable / UserFilter / SyncDelegate |
| BoxMesh | Size (f32x3)＝ローカル半寸法の正本、任意 UVScale | BakeMesh, ColorProfile, HighPriorityIntegration |
| Material（表示 PBS Metallic） | AlbedoColor, Metallic, Roughness（または Smoothness→Roughness 変換）, EmissiveColor | 全テクスチャマップ、Detail、RenderQueue |
| MeshRenderer | Mesh Ref, Material Ref, Enabled | Material リスト複数、ShadowCast 詳細、Submesh split |
| BoxCollider | **Size (f32x3)＝ローカル半寸法**を Ring 1 正本（`BoxMesh.Size` と同単位。未設定時のみ Entity の Ring 2 Scale を一様スケールとしてフォールバック）。`Size` と Transform Scale の二重駆動はしない | 複合コライダ、トリガー詳細の全オプション |

### 5.4 形状 SSoT と旧経路（S12 整合）

| 経路 | MVP での扱い |
|:---|:---|
| **正道** | `BoxMesh.Size` → SimPatch / procedural メッシュ。描画は `MeshRenderer` 解決結果 |
| **読むことを禁止する（正道ノード）** | Manifest 専用 `box_defs`、ノード `HALF_EXTENT` / `PRIMITIVE_KIND` を新作成ノードの形状正本にしない |
| **期限付き互換** | 旧ワールドで Material のみ・または primitive shortcut 由来のノードは、W1 でフォールバック描画を **明示期限（次々回スライスまで等）**付きで残してよい。新 Attach 経路では使わない |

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

既存の Create Box / Sphere / Light ショートカットは:

- **残す場合**: 「クイック作成（非 Resonite 正道）」として別グループに隔離し、本線のコンポーネント積み上げと混同しない
- **寄せる場合**: Create Box = 上記 6 Kind をバッチ Attach するマクロ（後続スライス）

本設計の **最低限完了**はコンポーネントブラウザ経路。クイック Create Box の内部をコンポーネント積みに置換するのは計画書の後続波。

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
  Resolve["Mesh/Material 解決<br/>同一 Entity 暗黙 Ref"]:::gpu
  Draw["GPU draw + Grab hit"]:::gpu

  UI --> Edit --> Host --> SS
  SS --> Patch --> Arena
  SS --> Resolve
  Arena --> Draw
  Resolve --> Draw
```

1. UI が `InspectorAction` / `ContextItemId` を発火
2. 既存 `inspector_edit` / bus が署名付き `EditOp` を put
3. Host がレジストリ検証 → `SceneStore` 適用 → `EditCommit`
4. `BoxMesh` / `BoxCollider` / `Grabbable` / `MeshRenderer` の Attach・Enabled 変化がサマリビットと procedural パラメータへ投影
5. クライアント描画が `MeshRenderer` + 解決済みメッシュ／PBS でドロー；Grab が Collider+Grabbable を見る

---

## 8. Kind 導入と既存 `Material` / `COMP_MESH_RENDER` の扱い

| 方針 | 内容 |
|:---|:---|
| **A（推奨・段階的）** | 新 Kind: `ObjectRoot`, `Grabbable`, `BoxMesh`, `MeshRenderer`, `BoxCollider`。`Material`（=1）は **ワイヤ名・discriminant 維持**、ブラウザ表示名のみ `PBS Metallic` |
| **B（破壊的）** | `Material` → `PBS_Metallic` リネーム + PROTOCOL_PIN | **本フェーズでは採らない** |

### 8.1 サマリビット移行（自己矛盾の解消）

現行: `Material.arena_summary_bit = COMP_MESH_RENDER`。  
目標: **描画の有無は `MeshRenderer` がサマリを持つ**（有効な MeshRenderer が 1 つ以上 → `COMP_MESH_RENDER`）。

| 段階 | `Material` の `arena_summary_bit` | `MeshRenderer` | 描画条件 |
|:---|:---|:---|:---|
| **W0** | 当面 `COMP_MESH_RENDER` のまま（破壊しない） | Kind・FieldSpec・カテゴリのみ追加。`arena_summary_bit` メタデータは付けてよいが **実行投影・描画パスは切替えない**（SSoT は旧どおり Material） | レジストリのみ。描画挙動変更なし |
| **W1（切替本丸）** | **`None` に変更**（Material 単独では MESH_RENDER を立てない） | `Some(COMP_MESH_RENDER)`；**ここで初めて**投影・描画を Renderer 基準へ切替 | **有効 MeshRenderer + 解決済み mesh/material** のときだけドロー |
| **互換** | — | — | Material のみの旧ノードは **期限付きフォールバック描画**（暗黙 MeshRenderer 相当）。新作成・新 Attach 経路ではフォールバックを使わない |

二重点灯禁止: 同一 Entity に Material と MeshRenderer が両方あっても、`COMP_MESH_RENDER` は Renderer 側の集約結果のみ。Material の Enabled はマテリアル有効性に使い、サマリビットは動かさない（W1 以降）。

---

## 9. 保証する / しない（設計単位）

| 保証する | 保証しない |
|:---|:---|
| Context からルート Empty 作成（後で Dev Tool へ移せる ID 分離） | Dev Tool への移譲実装そのもの（[s-720](../slices/world-editing/s-720-dev-tool-create-entity.md)；前提 [s-701](../slices/world-editing/s-701-dev-tool-tip-open-inspector.md)） |
| Inspector 右ペインの子作成・親作成（親は 2 Commit） | 同一 Proposal 原子バッチ、複雑な階層ウィザード |
| カテゴリ付きコンポーネント追加 UI（レジストリ駆動） | Resonite 全カテゴリ・Hidden・プラグイン |
| 6 種相当の積み上げでセッション内 Late Join 後も見える・掴める Box | BakeMesh、複数 Material、資産 Slot 分離、Save 永続（S12） |
| SoftLease / 検疫を通した共同編集 | ProtoFlux、ユーザー任意スクリプト |
| 単一レジストリへの Kind/Field 追加；W1 で MESH_RENDER サマリを MeshRenderer へ移管 | 新規外部クレート無断追加；祖先 Collider による Grab |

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
