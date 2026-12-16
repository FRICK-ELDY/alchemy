# Alchemy メモ — Resonite 風資産 Slot 階層・旧経路分解：第2波実施計画書

* **種別**: `memo/` 実装分割（正本は各 [`../slices/world-editing/s-*`](../slices/world-editing/)）
* **日付**: 2026-12-16
* **設計図**: [`resonite-like-procedural-box-design.md`](resonite-like-procedural-box-design.md)（§5 第2波正本）
* **先行波**: [`resonite-like-procedural-box-plan.md`](resonite-like-procedural-box-plan.md)（Phase1 · s-714–s-719／s-728–s-729）
* **親本線**: [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`inspector-scene-store-sim-arena.md`](inspector-scene-store-sim-arena.md) · [`co-creation-platform-next-gaps.md`](co-creation-platform-next-gaps.md)（S12）
* **状態**: W7–W12 着陸済み（[#733](https://github.com/FRICK-ELDY/alchemy/issues/733)–[#738](https://github.com/FRICK-ELDY/alchemy/issues/738) · Feel／architecture は [s-738](../slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md)）
* **参考**: [Resonite Components](https://wiki.resonite.com/Category:Components/ja) · [MeshRenderer](https://wiki.resonite.com/Component:MeshRenderer) · [ObjectRoot](https://wiki.resonite.com/Component:ObjectRoot)

---

## 1. 背景と届ける結果

Phase1 は「同一 Entity に 6 Kind を載せる」最小ループで見える・掴める Box を着陸させた。創作の自由度としては Resonite の資産 Slot／明示参照に足りない。

第2波で次を届けた（W7–W12 着陸済み）:

1. Mesh／Material を子 Slot に置き、`MeshRenderer` が **明示 ComponentRef** で結ぶ
2. `Grabbable` と `BoxCollider` を同一 ObjectRoot 配下で分離配置できる
3. +B が次の階層を生成する
4. Material-only／`HALF_EXTENT` など旧 shortcut を新規正本から外し、コンポーネント投影へ分解する

**+B 目標階層（正本）**

```text
box          ← ObjectRoot + Grabbable
├ assets
│ ├ mesh     ← BoxMesh
│ └ material ← Material（PBS Metallic）
└ view
  └ render   ← MeshRenderer + BoxCollider
```

| ユーザー要望 | 本計画での扱い |
|:---|:---|
| Resonite 風の資産／view 階層 | W7–W10 で契約＋マクロ |
| MeshRenderer は参照必須 | W8 で `0` 暗黙解決を廃止 |
| 旧実装のコンポーネント化 | W11（s-729 と接続） |
| 保証表の更新 | W12 |

---

## 2. 固定した配送方針

| 項目 | 内容 |
|:---|:---|
| **主担当領域** | `world-editing`／実装は `shared-sim` + `host-server` + `client/app` |
| **1 PR ≈ 1 スライス** | 依存順。契約変更（W7–W9）をマクロ（W10）より先に閉じる |
| **描画 owner** | MeshRenderer が載る Entity（`view/render`）に draw half-extent |
| **当たり Size** | BoxCollider（多くの場合 `view/render`） |
| **Grab／Cuboid 移動 owner** | **ObjectRoot**（`box`）。host は Size を子孫 Collider から読み、ObjectRoot を動かす。Collider 載体だけを動かさない |
| **Grab スコープ** | ObjectRoot 部分木（ObjectRoot 載体＋子孫）。ObjectRoot 外の祖先無制限スキャンは非保証 |
| **参照** | 明示 `ComponentRef`；attached・enabled・正しい Kind。owner は異なってよい。SoftLease／検疫は弱めない |
| **ワイヤ** | 既存 `EditCreateNode` / `EditReparent` / `EditAttachComponent` / `EditSetComponentField` の Commit 連鎖。SpawnPrefab 原子化は本波外 |
| **Size** | BoxMesh.Size と BoxCollider.Size は別正本。同期 UI は非保証 |
| **Guardrails** | 検証スキップ禁止。新規依存は人承認。テスト削除で緑にしない |

---

## 3. 依存関係（波）

```mermaid
flowchart TB
  design["設計図 §5 第2波"]
  design --> W7["s-733 クロス Entity Ref"]
  design --> W9["s-735 ObjectRoot Grab"]
  W7 --> W8["s-734 明示 Ref 必須"]
  s728["s-728 Live Grab"] --> W9
  W8 --> W10["s-736 +B 階層マクロ"]
  W9 --> W10
  W10 --> W11["s-737 旧経路分解"]
  W11 --> W12["s-738 階層 E2E + architecture"]
  s729["s-729 物理 SSoT"] -.->|"並行可"| W11
```

| 波 | スライス | 目的 | 依存 |
|:---|:---|:---|:---|
| **W7** | [s-733](../slices/world-editing/s-733-cross-entity-component-ref.md) | クロス Entity ComponentRef 解決 | Phase1（s-715） |
| **W8** | [s-734](../slices/world-editing/s-734-explicit-mesh-renderer-refs.md) | `0` 暗黙解決廃止・明示 Ref 必須 | s-733 |
| **W9** | [s-735](../slices/world-editing/s-735-object-root-scoped-grab.md) | ObjectRoot 部分木 Grab／ObjectRoot 移動 | s-728（W7 と独立・並行可） |
| **W10** | [s-736](../slices/world-editing/s-736-create-box-slot-hierarchy-macro.md) | +B を §5.1 階層マクロへ | s-734 + s-735 |
| **W11** | [s-737](../slices/world-editing/s-737-procedural-box-legacy-path-removal.md) | Material-only／HALF_EXTENT 正本排除 | s-736（s-729 並行可） |
| **W12** | [s-738](../slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md) | Feel 手順・結合・保証表 | s-737 |
---

## 4. 各波の詳細

### W7 — [s-733](../slices/world-editing/s-733-cross-entity-component-ref.md) クロス Entity ComponentRef

`resolve_component_ref` を新設し、明示 Ref が他 Entity の BoxMesh／Material を解決できるようにする（attached・enabled・正しい Kind・**live owner**）。`resolve_same_entity_component_ref` は同一 owner 制約を維持し、MeshRenderer 自身などローカル Kind 向けに残す。暗黙 `0` の意味は変えない（W8）。

主境界: `client/shared-sim/src/scene_store/projection.rs`。**W7–W11 では `architecture/current` を更新しなかった**（確定更新は W12／[s-738](../slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md) で実施済み）。

---

### W8 — [s-734](../slices/world-editing/s-734-explicit-mesh-renderer-refs.md) 明示 Ref 必須

`entity_mesh_renderer_draw_half_extent` は mesh／material の **非ゼロ** 明示 Ref のみ描画。FieldSpec 既定の `ComponentRef(0)` は未設定センチネル。既存同一 Entity 積み上げテストと +B（s-719）連鎖は明示 `SetComponentField` で緑維持（階層マクロは s-736）。

---

### W9 — [s-735](../slices/world-editing/s-735-object-root-scoped-grab.md) ObjectRoot スコープ Grab

`entity_component_grabbable` と host 投影を「同一 Entity」から「同一 ObjectRoot 部分木」へ拡張。**移動／Cuboid 対象は ObjectRoot**。Size は子孫 BoxCollider から読む。W7 と独立に並行可。
---

### W10 — [s-736](../slices/world-editing/s-736-create-box-slot-hierarchy-macro.md) +B 階層マクロ

Create 連鎖で `box` / `assets` / `mesh` / `material` / `view` / `render` を作り、Kind Attach と MeshRenderer の明示 Ref を結ぶ。非原子・途中失敗の完全掃除は非保証。

---

### W11 — [s-737](../slices/world-editing/s-737-procedural-box-legacy-path-removal.md) 旧経路分解

`MATERIAL_ONLY_DRAW_FALLBACK_RETENTION` 経路を削除。新規作成でノード `HALF_EXTENT`／FLAGS を形状・Grab 正本にしない（[s-729](../slices/world-editing/s-729-physics-component-ssot.md) と連携）。

---

### W12 — [s-738](../slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md) 階層 E2E + architecture

Feel 手順・結合テストを階層正道に更新。`architecture/current` の「資産 Slot 分離」非保証を外し、明示 Ref／ObjectRoot Grab を保証表へ反映。

---

## 5. 推奨実施順序

1. **s-733**（クロス Entity Ref）と **s-735**（ObjectRoot Grab · 依存 s-728）を並行可
2. **s-734**（明示 Ref · 依存 s-733）
3. **s-736**（+B 階層マクロ · 依存 s-734+s-735）
4. **s-737**（旧経路分解；s-729 と並行可）
5. **s-738**（E2E + 保証表）

---

## 6. 発行済みスライス（1 PR ≈ 1 スライス）

| ID | slug | 主変更境界 |
|:---|:---|:---|
| [s-733](../slices/world-editing/s-733-cross-entity-component-ref.md) | `cross-entity-component-ref` | `shared-sim` projection |
| [s-734](../slices/world-editing/s-734-explicit-mesh-renderer-refs.md) | `explicit-mesh-renderer-refs` | registry / projection テスト |
| [s-735](../slices/world-editing/s-735-object-root-scoped-grab.md) | `object-root-scoped-grab` | projection + `host-server` sim |
| [s-736](../slices/world-editing/s-736-create-box-slot-hierarchy-macro.md) | `create-box-slot-hierarchy-macro` | `inspector_edit` / `bus/edit` |
| [s-737](../slices/world-editing/s-737-procedural-box-legacy-path-removal.md) | `procedural-box-legacy-path-removal` | projection / scene 互換 |
| [s-738](../slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md) | `slot-hierarchy-e2e-architecture` | Feel 手順 + `architecture/current` |

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライスの `status` のみ更新する。

---

## 7. リスクと先送り

| リスク | 緩和 |
|:---|:---|
| 明示 Ref 必須で既存テストが一斉赤 | W8 で SetField ヘルパ／テスト更新を同一 PR |
| Grab スコープ拡大で誤ヒット | ObjectRoot 部分木で閉じる；無制限祖先は非保証 |
| Collider 載体だけが動いて ObjectRoot が残る | W9 で移動 owner＝ObjectRoot を完了条件に固定 |
| 階層マクロの半完成ツリー | Commit 連鎖を文書化；完全掃除は非保証（W10） |
| 描画 Entity と当たり Entity のズレ | 設計 §5.1 で Size／移動 owner を分離定義；Transform 親子で見た目を一致 |
| Size 二重管理の混乱 | 同期 UI は非保証と明記 |
| Sphere 等の未対応 | 本波は Box のみ；別スライス候補 |
| Save 後に消える | セッション内 Late Join まで（S12 は別） |

---

## 8. 非保証（本波全体）

- ProtoFlux / 実行可能ユーザーコード
- Resonite 全コンポーネント・Hidden・プラグイン・BakeMesh・複数 Material
- SpawnPrefab 式同一 Proposal 原子化／local remap
- 階層マクロ途中失敗時の完全孤児掃除
- BoxMesh.Size ↔ BoxCollider.Size 同期 UI
- ObjectRoot 外の祖先無制限 Collider Grab
- Sphere 等他プリミティブの同水準マクロ
- Room Save／再シード後の永続復元（S12）
- Web Guest 表面での創作パリティ
- 新規外部クレート無断追加

---

## 9. 次アクション（人間／エージェント）

1. ~~Issue + `slices/world-editing/s-733`–`s-738`~~ 本計画と同時発行
2. ~~実装:（s-733 ∥ s-735）→ s-734 → s-736 → s-737 → s-738~~ **第2波 W7–W12 着陸済み**（Feel 本線・architecture 保証表は [s-738](../slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md)）
3. 残ギャップは本計画 §8（Save 永続・BakeMesh・複数 Material・Web Guest 等）。s-729 物理 SSoT は並行可

← [設計図](resonite-like-procedural-box-design.md) · [Phase1 計画](resonite-like-procedural-box-plan.md) · [Feel/Edit](../feel_edit_experience.md)
