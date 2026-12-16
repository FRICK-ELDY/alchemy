# Alchemy メモ — Resonite 風プロシージャル Box 創作：実施計画書

* **種別**: `memo/` 実装分割（正本は各 [`../slices/world-editing/s-*`](../slices/world-editing/)）
* **日付**: 2026-12-15（追記 2026-12-16: W4.5／W5.5 切り分け；第2波へ引き継ぎ）
* **設計図**: [`resonite-like-procedural-box-design.md`](resonite-like-procedural-box-design.md)
* **第2波**: [`resonite-like-slot-hierarchy-plan.md`](resonite-like-slot-hierarchy-plan.md)（資産 Slot・明示 Ref・旧経路分解 · [#733](https://github.com/FRICK-ELDY/alchemy/issues/733)–[#738](https://github.com/FRICK-ELDY/alchemy/issues/738)）
* **親本線**: [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`inspector-scene-store-sim-arena.md`](inspector-scene-store-sim-arena.md) · [`co-creation-platform-next-gaps.md`](co-creation-platform-next-gaps.md)（S12 形状 SSoT）
* **状態**: Phase1 W0–W5 着陸（[#714](https://github.com/FRICK-ELDY/alchemy/issues/714)–[#719](https://github.com/FRICK-ELDY/alchemy/issues/719)／[#728](https://github.com/FRICK-ELDY/alchemy/issues/728)）。任意 [#720](https://github.com/FRICK-ELDY/alchemy/issues/720)／[#729](https://github.com/FRICK-ELDY/alchemy/issues/729)。第2波（s-733–s-738）**着陸済み**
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
| プロシージャル Box | コンポーネント積み上げを正道。Live Grab を閉じてから Create Box マクロ置換（W4.5→W5） |
| 物理のコンポーネント化 | 最小は Collider／Grabbable の host ミラー（W4.5）。深い Rigidbody 等は W5.5 |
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
| **Dev Tool** | 本鎖では Context に仮置き。移譲は [s-720](../slices/world-editing/s-720-dev-tool-create-entity.md)（前提 [s-701](../slices/world-editing/s-701-dev-tool-tip-open-inspector.md)） |
| **Guardrails** | 検証スキップ禁止。新規依存は人承認。テスト削除で緑にしない |

---

## 3. 依存関係（波）

```mermaid
flowchart TB
  design["設計図 memo"]
  design --> W0["s-714 レジストリ<br/>Kind + Category + FieldSpec"]
  design --> W3["s-717 Hierarchy 作成 UI<br/>Context ルート / 子 / 親"]
  W0 --> W1["s-715 実行投影<br/>SimPatch / 描画 / Grab"]
  W0 --> W2["s-716 Component Browser UI"]
  W0 -.->|"推奨順のみ"| W3
  W1 --> W4["s-718 積み上げ E2E<br/>手順＋単体固定"]
  W2 --> W4
  W3 --> W4
  W4 --> W45["s-728 Live Grab<br/>host Cuboid 昇格"]
  W45 --> W5["s-719 Create Box<br/>マクロ置換"]
  W5 --> W55["s-729 任意: 物理<br/>コンポーネント SSoT"]
  W3 -.->|"移譲"| W6["s-720 Dev Tool へ Create 移譲<br/>s-701 後"]
```

| 波 | スライス | 目的 | 依存 |
|:---|:---|:---|:---|
| **W0** | [s-714](../slices/world-editing/s-714-procedural-box-component-registry.md) **done** | Kind / Category / 最小 FieldSpec | — |
| **W1** | [s-715](../slices/world-editing/s-715-procedural-box-runtime-projection.md) **done** | Attach → 描画・Collider・Grab | s-714 |
| **W2** | [s-716](../slices/world-editing/s-716-inspector-component-browser.md) **done** | 「コンポーネントを追加」一覧 | s-714 |
| **W3** | [s-717](../slices/world-editing/s-717-entity-create-context-inspector.md) **done** | Context ルート作成 + 右ペイン子/親 | 既存 CreateNode；親は **2 Commit** |
| **W4** | [s-718](../slices/world-editing/s-718-procedural-box-authoring-e2e.md) **done** | 手順書＋SceneStore 結合テスト | s-715–s-717 |
| **W4.5** | [s-728](../slices/world-editing/s-728-procedural-box-live-grab-host-sync.md) | Live で見える箱を掴める（host 昇格） | s-718 |
| **W5** | [s-719](../slices/world-editing/s-719-create-box-macro.md) | 旧 Create Box を Empty+Attach 連鎖に | s-718 + **s-728** |
| **W5.5** | [s-729](../slices/world-editing/s-729-physics-component-ssot.md)（任意） | 物理／Grab のコンポーネント正本化 | s-728 + s-719 |
| **W6** | [s-720](../slices/world-editing/s-720-dev-tool-create-entity.md)（任意） | Context ボタンを Dev Tool 項目へ | s-717 + [s-701](../slices/world-editing/s-701-dev-tool-tip-open-inspector.md) |

---

## 4. 各波の詳細

### W0 — [s-714](../slices/world-editing/s-714-procedural-box-component-registry.md) コンポーネントレジストリ

詳細・DoD はスライス正本。要約:

1. `ComponentKind` に `ObjectRoot`, `Grabbable`, `BoxMesh`, `MeshRenderer`, `BoxCollider` を追加
2. `ComponentCategory` と既存 Kind のカテゴリ固定（Material 表示名 PBS Metallic）
3. MVP FieldSpec（設計図 §5.3）；Host 検疫は fail-closed 維持
4. W0 では `Material.arena_summary_bit = COMP_MESH_RENDER` 維持 → **s-715 で `None` へ**

---

### W1 — [s-715](../slices/world-editing/s-715-procedural-box-runtime-projection.md) 実行面投影

`BoxMesh` / `MeshRenderer` / `BoxCollider` / `Grabbable` / `ObjectRoot` の SimPatch・描画・Grab。セッション内 Late Join まで。Save 永続は非保証（S12）。

---

### W2 — [s-716](../slices/world-editing/s-716-inspector-component-browser.md) Inspector コンポーネントブラウザ

「コンポーネントを追加」→ カテゴリ → Kind → `AttachComponent`。空カテゴリ非表示。

---

### W3 — [s-717](../slices/world-editing/s-717-entity-create-context-inspector.md) エンティティ作成 UI

Context ルート Empty；Inspector 子／親。親は 2 Commit＋Reparent 失敗時自動 Undo。Dev Tool 移譲は s-720。

---

### W4 — [s-718](../slices/world-editing/s-718-procedural-box-authoring-e2e.md) 積み上げ E2E **done**

手動手順＋ SceneStore／Late Join 自動テスト。**Live host_loop Grab は非保証**（→ W4.5）。

---

### W4.5 — [s-728](../slices/world-editing/s-728-procedural-box-live-grab-host-sync.md) Live Grab／host 昇格

**次の着手。** Create Empty → Attach 後に `sync_procedural_box_projection` が Live で確実に走り、Desktop RMB Grab が旧 Create Box と同水準になる。host_loop 結合テストを正とする。Inspector Position／Epoch 即時保証は本波に含めない。

---

### W5 — [s-719](../slices/world-editing/s-719-create-box-macro.md) Create Box マクロ

旧 Create Box を Empty + 6 Kind Attach 連鎖へ。ホスト採番 ID 待ち。原子 remap は別スライス。**s-728 完了が前提**（先に置換すると動く旧 shortcut を壊す）。

---

### W5.5 — [s-729](../slices/world-editing/s-729-physics-component-ssot.md) 物理コンポーネント SSoT（任意）

新規作成の物理／Grab を Collider／Grabbable 投影のみ正本に。FLAGS／`half_extent` 特例を新規から排除。Rigidbody 質量・摩擦・複合コライダは非保証（さらに後続）。

---

### W6 — [s-720](../slices/world-editing/s-720-dev-tool-create-entity.md) Dev Tool 移譲（任意）

[s-701](../slices/world-editing/s-701-dev-tool-tip-open-inspector.md) 後、Context の「新規エンティティ」を Dev Tool へ移す。W4.5–W5 と独立に進められるが、体感優先は Grab／マクロ側。

---

## 5. 推奨実施順序（最短で体感）

1. ~~s-714 → s-718~~ **done**
2. ~~**s-728**（Live Grab／host Cuboid 昇格）~~
3. ~~**s-719**（Create Box を正道マクロに）~~
4. s-729（任意・物理 SSoT 深化）／s-720（任意・Dev Tool 移譲）
5. **創作本線の第2波**: [第2波計画](resonite-like-slot-hierarchy-plan.md)（s-733–s-738）**着陸済み** — Feel／architecture は [s-738](../slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md)

並行可能: s-720 ∥ s-729（第2波 W11／s-737 は完了済み）。
---

## 6. 発行済みスライス（1 PR ≈ 1 スライス）

| ID | slug | 主変更境界 |
|:---|:---|:---|
| [s-714](../slices/world-editing/s-714-procedural-box-component-registry.md) | `procedural-box-component-registry` | `shared-sim` registry |
| [s-715](../slices/world-editing/s-715-procedural-box-runtime-projection.md) | `procedural-box-runtime-projection` | SimPatch / live_edit / material·grab |
| [s-716](../slices/world-editing/s-716-inspector-component-browser.md) | `inspector-component-browser` | `spatial_lens/` |
| [s-717](../slices/world-editing/s-717-entity-create-context-inspector.md) | `entity-create-context-inspector` | `context_radial` / extract / inspector_edit |
| [s-718](../slices/world-editing/s-718-procedural-box-authoring-e2e.md) | `procedural-box-authoring-e2e` | 手順＋SceneStore 結合テスト |
| [s-728](../slices/world-editing/s-728-procedural-box-live-grab-host-sync.md) | `procedural-box-live-grab-host-sync` | `host_loop`／Cuboid 昇格／Live Grab |
| [s-719](../slices/world-editing/s-719-create-box-macro.md) | `create-box-macro` | Create Box → Attach 連鎖 |
| [s-729](../slices/world-editing/s-729-physics-component-ssot.md) | `physics-component-ssot`（任意） | 物理／Grab のコンポーネント正本 |
| [s-720](../slices/world-editing/s-720-dev-tool-create-entity.md) | `dev-tool-create-entity`（任意） | Dev Tool へ Create 移譲 |

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。`architecture/` 更新要否は設計図 §9 と Kind 追加の有無で判断。進捗は各スライスの `status` のみ更新する。

---

## 7. リスクと先送り

| リスク | 緩和 |
|:---|:---|
| `Material` と `MeshRenderer` 二重化で旧ワールドが消える | W1 で互換フォールバックを残し、W11／[s-737](../slices/world-editing/s-737-procedural-box-legacy-path-removal.md) で Material-only 描画を **removed** |
| Live で見えるが掴めない | **W4.5（s-728）** で host_loop 昇格を固定してから W5 |
| マクロ置換が先走ると旧 shortcut が壊れる | s-719 は **depends_on: s-728** |
| 親作成が 2 Commit のため途中失敗で中途半端 | 失敗時 Undo。原子化は SpawnPrefab 式 remap の別スライス |
| Context 項目過多で Radial が詰まる | ラベル短縮。移譲予定を UI コピーに出さない（文書のみ） |
| Resonite カテゴリ名の揺れ（Physics の Wiki 位置など） | Alchemy 表示名を設計図表で固定し、Wiki は参考と明記 |
| S12「形状の Manifest 二重管理」と衝突 | W1 は SceneStore/`BoxMesh` を SSoT にする方向で S12 と整合 |
| Save 後に消える／見えない | W1/W4 の保証はセッション内 Late Join まで。永続は S12 |
| Inspector Position が Create 直後に触れない | Epoch 行待ち。本鎖の外（別スライス候補） |

---

## 8. 非保証（本鎖全体 · Phase1）

- ProtoFlux / 実行可能ユーザーコード
- Resonite 全コンポーネント・Hidden・プラグイン
- BakeMesh、複数 Material スロット
- ~~**完全な資産 Slot 分離・明示 Ref 必須・ObjectRoot 内 Grab**~~ → Phase1 では非保証だったが、**第2波（s-733–s-738）で保証へ移行済み**（[第2波計画](resonite-like-slot-hierarchy-plan.md)）
- Dev Tool への Create 移譲（W6 まで非保証）
- 親作成の同一 Proposal 原子バッチ（ホスト採番 ID 制約）
- Room Save／再シード後の永続復元（S12）
- Web Guest 表面での創作パリティ
- Rigidbody 質量・摩擦・複合コライダ・ObjectRoot 外の祖先 Collider Grab（W5.5／第2波でも非保証のまま拡張可）
- Create 直後の Inspector Position／Epoch 即時保証
- 新規クレート追加なしでの実装（必要なら人に回す）

---

## 9. 次アクション（人間／エージェント）

1. ~~Issue + `slices/world-editing/s-*`（714–720）~~ 済み
2. ~~W0–W5（s-719）／W4.5（s-728）~~ 済み
3. ~~W4.5 / W5.5 切り分け~~（[#728](https://github.com/FRICK-ELDY/alchemy/issues/728)／[#729](https://github.com/FRICK-ELDY/alchemy/issues/729)）
4. s-729／s-720 は任意のまま
5. **創作本線の第2波**: [第2波](resonite-like-slot-hierarchy-plan.md) **s-733–s-738 着陸済み**（残ギャップは第2波計画 §8）

← [設計図](resonite-like-procedural-box-design.md) · [第2波計画](resonite-like-slot-hierarchy-plan.md) · [Feel/Edit](../feel_edit_experience.md)
