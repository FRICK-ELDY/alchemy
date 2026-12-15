# Alchemy メモ — Resonite 風プロシージャル Box 創作：実施計画書

* **種別**: `memo/` 実装分割（正本は着手時に [`../slices/world-editing/`](../slices/world-editing/) へ切り出す）
* **日付**: 2026-12-15
* **設計図**: [`resonite-like-procedural-box-design.md`](resonite-like-procedural-box-design.md)
* **親本線**: [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`inspector-scene-store-sim-arena.md`](inspector-scene-store-sim-arena.md) · [`co-creation-platform-next-gaps.md`](co-creation-platform-next-gaps.md)（S12 形状 SSoT）
* **状態**: 計画のみ（Issue / スライス未発行）
* **参考**: [Resonite Components](https://wiki.resonite.com/Category:Components/ja) · [Dev Tool](https://wiki.resonite.com/Dev_Tool)

---

## 1. 背景と届ける結果

Resonite のような創作体験の **最低限**として、プリミティブ shortcut に頼らず、

1. エンティティを階層に作り、
2. Inspector からカテゴリ付きでコンポーネントを足し、
3. ObjectRoot / Grabbable / BoxMesh / PBS Metallic / MeshRenderer / BoxCollider の積み上げで **見える・掴める Box** を得る

ループを Alchemy の Scene Store 共同編集上で再現する。

| ユーザー要望 | 本計画での扱い |
|:---|:---|
| プロシージャル Box | コンポーネント積み上げを正道。クイック Create Box の内部置換は後続 |
| Inspector からコンポーネント追加 | カテゴリブラウザ必須 |
| 仕分けは Resonite 参考 | Assets / Rendering / Physics / Interaction / Data … |
| Context にルート新規エンティティ | 常設ボタン。**将来 Dev Tool へ移譲**前提で ID 分離 |
| 右ペイン：子作成・親作成 | Inspector 選択時 |
| 右ペイン下：コンポーネント追加 → 一覧 | 同上 |

---

## 2. 固定した配送方針

| 項目 | 内容 |
|:---|:---|
| **主担当領域** | `world-editing`（体験）／実装は `shared-sim` + `host-server` + `client/app`（Spatial Lens / Context） |
| **1 PR ≈ 1 スライス** | 依存順。UI のみと Kind 導入を混ぜすぎない |
| **レジストリ単一化** | 新 Kind・カテゴリは `client/shared-sim/src/scene_store/registry.rs` のみ |
| **ワイヤ** | 既存 `EditCreateNode` / `EditReparent` / `EditAttachComponent` を優先。**親作成・新規 Empty への直後 Attach はホスト採番 ID 待ちの Commit 連鎖**（同一 Proposal 原子化／SpawnPrefab 式 remap は本鎖外の別スライス） |
| **Material** | discriminant `Material=1` 維持。UI 表示名を PBS Metallic 相当に（破壊的リネームはしない） |
| **Dev Tool** | 本鎖では Context に仮置き。移譲は s-701 完了後の別スライス |
| **Guardrails** | 検証スキップ禁止。新規依存は人承認。テスト削除で緑にしない |

---

## 3. 依存関係（波）

```mermaid
flowchart TB
  design["設計図 memo"]
  design --> W0["W0 レジストリ<br/>Kind + Category + FieldSpec"]
  W0 --> W1["W1 実行投影<br/>SimPatch / 描画 / Grab"]
  W0 --> W2["W2 Component Browser UI"]
  W0 --> W3["W3 Hierarchy 作成 UI<br/>Context ルート / 子 / 親"]
  W1 --> W4["W4 積み上げ E2E<br/>手動 Box 再現"]
  W2 --> W4
  W3 --> W4
  W4 --> W5["W5 任意: Create Box マクロ置換"]
  W3 -.->|"移譲"| W6["W6 Dev Tool へ Create 移譲<br/>s-701 後"]
```

| 波 | 仮 ID | 目的 | 依存 |
|:---|:---|:---|:---|
| **W0** | `procedural-box-component-registry` | Kind / Category / 最小 FieldSpec | — |
| **W1** | `procedural-box-runtime-projection` | Attach → 描画・Collider・Grab | W0 |
| **W2** | `inspector-component-browser` | 「コンポーネントを追加」一覧 | W0（描画は W1 と並行可だが E2E は W1 後） |
| **W3** | `entity-create-context-inspector` | Context ルート作成 + 右ペイン子/親 | 既存 CreateNode；親作成は **2 Commit 連鎖**（原子バッチ非保証） |
| **W4** | `procedural-box-authoring-e2e` | 手順書＋結合テストで積み上げ保証 | W1–W3 |
| **W5** | `create-box-macro`（任意） | 旧 Create Box を Empty+Attach 連鎖に | W4 |
| **W6** | `dev-tool-create-entity`（任意） | Context ボタンを Dev Tool 項目へ | W3 + [s-701](../slices/world-editing/s-701-dev-tool-tip-open-inspector.md) |

---

## 4. 各波の詳細

### W0 — コンポーネントレジストリ

**やること**

1. `ComponentKind` に `ObjectRoot`, `Grabbable`, `BoxMesh`, `MeshRenderer`, `BoxCollider` を追加（`COUNT` / `from_u16` / `arena_summary_bit` 更新）
2. `ComponentCategory` と `ComponentSpec.category` を追加。既存 `Light`→World、`Logic`→Uncategorized、`Material`→Assets（表示名 PBS Metallic）を固定
3. MVP フィールドのみ FieldSpec 登録（設計図 §5.3）
4. Host 検疫が未知 Kind を fail-closed のまま、新 Kind を通すことを単体テストで固定
5. W0 時点では `Material.arena_summary_bit = COMP_MESH_RENDER` を維持し、**W1 で `None` へ移す**ことをレジストリコメント／設計図 §8.1 にリンク

**DoD**

- [ ] レジストリからカテゴリ→Kind 一覧を列挙できる純関数テスト（Light / Logic / Material 含む）
- [ ] Attach / SetField の値域テスト（Size・Metallic 等）
- [ ] **出荷時の文書正本（W0 範囲）**: Kind／Category 追加を `.workspace/0_doc/architecture/current/`（該当保証表）へ追記。**描画 SSoT の Renderer 移管は書かない**（それは W1）。feel 追記は任意であり architecture の代替にしない

**主変更境界**: `client/shared-sim/src/scene_store/registry.rs`（必要なら protocol の kind 定数のみ）

---

### W1 — 実行面投影（見える・当たる・掴める）

**やること**

1. `BoxMesh` → procedural メッシュパラメータ（既存 `procedural_box` 列または同等）へ SimPatch。正道ノードは `HALF_EXTENT` / `box_defs` を形状正本にしない（設計図 §5.4）
2. `MeshRenderer` + 解決済み Mesh/`Material` → クライアント描画。**`Material.arena_summary_bit` を `None` にし、`COMP_MESH_RENDER` は MeshRenderer 集約のみ**（§8.1）
3. `BoxCollider.Size`（Ring 1）→ `COMP_COLLIDER` / 物理形状
4. `Grabbable` → `COMP_GRABBABLE`；**同一 Entity** に Collider 無しはヒット対象外
5. `ObjectRoot` はマーカー（実行コストゼロ）。将来 Hierarchy 操作のフックのみ
6. Material のみ旧ノードの期限付きフォールバック描画を実装するか、テストワールド移行するかをこの PR で二者択一し文書化

**DoD**

- [ ] SceneStore に 6 種相当を Attach したノードが、**同一セッションの Late Join（`…/snapshot` ミラー収束）後**も描画・Grab 可能（結合またはホスト＋クライアントテスト）
- [ ] **非保証（明示）**: Room Save／再シード後の永続復元は S12（`session_*` 除外解消）側。本波はセッション内ミラーまで
- [ ] Material 単独の旧互換方針（フォールバック有無と期限）をテストまたは文書で固定
- [ ] architecture 保証表に「描画は MeshRenderer サマリ」を反映

**主変更境界**: `shared-sim` SimPatch、`host-server` live_edit、`client/app` material/scene/grab

---

### W2 — Inspector コンポーネントブラウザ

**やること**

1. 右ペイン下部を **「コンポーネントを追加」** に統一（`+ Material` / `+ Light` 直置きはブラウザ経由へ）
2. 押下でカテゴリ → Kind 一覧（レジストリ駆動。World/Light・Uncategorized/Logic・Assets/Material 表示名 PBS Metallic を含む）
3. 選択で既存 `InspectorAction::AttachComponent` 経路へ
4. Zero-String / binding_id 規約を維持

**DoD**

- [ ] extract テスト: ブラウザから各 MVP Kind の AttachAction が発火
- [ ] 空カテゴリを表示しない

**主変更境界**: `client/app/src/spatial_lens/`

---

### W3 — エンティティ作成 UI（Context / 子 / 親）

**やること**

1. `ContextItemId` に **新規エンティティ**を追加し、ルート `CreateNode(EMPTY, parent=0)` を発火
2. コメント／モジュール文書に「**将来 Dev Tool へ移譲**」を明記（実装は移さない）
3. Inspector 右ペインに **子にエンティティを作成** / **親にエンティティを作成**
4. 親作成: **2 Commit 連鎖**（`CreateNode` → Commit の `new_entity_id` → `Reparent`）。同一 Proposal 原子バッチは非保証（ホスト採番 ID）
5. **失敗補償（自動）**: Reparent が Reject／送信失敗したら、直前の Create を **Undo 1 段**（Despawn/Trash 相当の逆操作）で消し、孤児 Empty を残さない。ユーザー手動 Undo に依存しない
6. 有効条件: 既存の **Live セッション**および当該操作の SoftLease／権限ゲートに従う（ルート Create は親 SoftLease 対象外になり得る点を実装時に既存 `CreateNode` と揃える）。Save（保持メッシュ blake3）条件とは混同しない

**DoD**

- [ ] Context → ルートに Empty が増える（Live 等、既存 CreateNode と同条件）
- [ ] 子作成・親作成（2 Commit）の extract / undo テスト
- [ ] Reparent 失敗時に Create が自動 Undo され孤児が残らないテスト
- [ ] 親作成後も Hierarchy 選択が意図どおり（新親または元ノード）

**主変更境界**: `context_radial/`、`spatial_lens/extract`、`inspector_edit`

---

### W4 — 積み上げ E2E

**やること**

1. 手動手順を feel または client README に短く記載（Context 作成 → Attach 6 種 → 見える・掴める）
2. 自動テストで同手順を SceneStore 操作として再現
3. 設計図の「保証する／しない」をスライス YAML に落とす

**DoD**

- [ ] 手順どおりの Box が Desktop またはヘッドレス相当で検証可能（セッション内）
- [ ] Issue / `slices/world-editing/s-NNN-*.md` 発行済みなら status 更新

---

### W5 — Create Box マクロ（任意）

旧 `INSPECT_ACTION_CREATE_BOX` を Resonite 正道（Empty + 6 Kind Attach）へ置換する。  
**同一 Entity への直後 Attach**は、親作成と同じく **Create Commit の `new_entity_id` 待ち → Attach 連鎖**とする（同一 Proposal で未採番 ID へ Attach しない）。SpawnPrefab 式 local remap 原子化が欲しくなったら別スライス。

### W6 — Dev Tool 移譲（任意）

s-701（先端選択 → Open Inspector）の後、Context の「新規エンティティ」を Dev Tool 項目へ移し、Context から外す。

---

## 5. 推奨実施順序（最短で体感）

1. **W0 → W3**（作成導線を先に出し、空の階層操作を触れる）
2. **W2**（ブラウザで Light/Material 既存 Kind からでも一覧体験）
3. **W1**（新 Kind が効いて Box が実体化）
4. **W4** で閉じて出荷
5. W5 / W6 は体感が安定してから

並行可能: W2 ∥ W3（W0 後）、W1 は W0 必須。

---

## 6. スライス発行時のテンプレ（1 本分）

`.workspace/roadmap/slices/world-editing/s-NNN-<slug>.md` に切り出すときの欄:

```markdown
---
id: s-NNN
slug: …
status: planned
area: [client, shared-sim]  # 必要に応じ host / protocol
surface: [desktop, vr]
depends_on: […]
---

# s-NNN — …

**届ける結果（体感 1 文）:** …

## 保証する / しない
| 保証する | 保証しない |
| … | … |

## 完了条件
- [ ] …
```

Issue 化・PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。`architecture/` 更新要否は設計図 §9 と Kind 追加の有無で判断。

---

## 7. リスクと先送り

| リスク | 緩和 |
|:---|:---|
| `Material` と `MeshRenderer` 二重化で旧ワールドが消える | W1 で互換フォールバック期限を明示 |
| 親作成が 2 Commit のため途中失敗で中途半端 | 失敗時 Undo。原子化は SpawnPrefab 式 remap の別スライス |
| Context 項目過多で Radial が詰まる | ラベル短縮。移譲予定を UI コピーに出さない（文書のみ） |
| Resonite カテゴリ名の揺れ（Physics の Wiki 位置など） | Alchemy 表示名を設計図表で固定し、Wiki は参考と明記 |
| S12「形状の Manifest 二重管理」と衝突 | W1 は SceneStore/`BoxMesh` を SSoT にする方向で S12 と整合。Manifest/`box_defs` へ戻さない |
| Save 後に消える／見えない | W1/W4 の保証はセッション内 Late Join まで。永続は S12 |

---

## 8. 非保証（本鎖全体）

- ProtoFlux / 実行可能ユーザーコード
- Resonite 全コンポーネント・Hidden・プラグイン
- BakeMesh、複数 Material スロット、完全な資産 Slot 分離
- Dev Tool への Create 移譲（W6 まで非保証）
- 親作成の同一 Proposal 原子バッチ（ホスト採番 ID 制約）
- Room Save／再シード後の永続復元（S12）
- Web Guest 表面での創作パリティ
- 新規クレート追加なしでの実装（必要なら人に回す）

---

## 9. 次アクション（人間／エージェント）

1. 本 memo（計画 + [設計図](resonite-like-procedural-box-design.md)）の方針合意
2. W0 から Issue + `slices/world-editing/s-*` を発行
3. 実装は W0 →（W2∥W3）→ W1 → W4

← [設計図](resonite-like-procedural-box-design.md) · [Feel/Edit](../feel_edit_experience.md)
