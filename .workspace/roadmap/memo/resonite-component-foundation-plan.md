# Alchemy メモ — Resonite 風コンポーネント拡張基盤・旧経路隔離：第3波実施計画書

* **種別**: `memo/` 実装分割（正本は各 [`../slices/world-editing/s-*`](../slices/world-editing/)）
* **日付**: 2026-12-17
* **先行波**: [`resonite-like-procedural-box-plan.md`](resonite-like-procedural-box-plan.md)（Phase1 · s-714–s-719 / s-728–s-729） · [`resonite-like-slot-hierarchy-plan.md`](resonite-like-slot-hierarchy-plan.md)（第2波 · s-733–s-738）
* **設計図**: [`resonite-like-procedural-box-design.md`](resonite-like-procedural-box-design.md)
* **親本線**: [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`inspector-scene-store-sim-arena.md`](inspector-scene-store-sim-arena.md) · [`../scene_store_sim_arena.md`](../scene_store_sim_arena.md)
* **参考**: [Resonite Components](https://wiki.resonite.com/Category:Components) / [日本語版](https://wiki.resonite.com/Category:Components/ja)

---

## 1. 背景と目的

第1波・第2波で Resonite 風の資産 Slot 分離・明示 `ComponentRef`・`ObjectRoot` 単位の Grab が着陸した。一方で、今後 Resonite のコンポーネント群（Procedural Meshes / Materials / Colliders / Interaction / Transform 系等）を継続的に増やしていく前提で見ると、現行土台には以下のボトルネックがある。

1. **単一ファイルの肥大化**: `client/shared-sim/src/scene_store/registry.rs` が 8 Kind と `NODE_FIELD_SPECS` で 1,100 行を超え、`ComponentKind` 追加時の手書き箇所が分散している。
2. **具象 Kind 決め打ちの投影**: `projection.rs`・`store.rs` / `patch.rs` / `sim_arena/`・`client/app`・`host-server` が `BoxMesh` / `BoxCollider` を直接参照しており、2 つ目の形状を足すだけで広範囲の分岐修正が必要になる。
3. **平坦な 1 階層カテゴリ**: `ComponentCategory` がフラット列挙のため、Resonite の `Assets / Procedural Meshes` のような階層ブラウズを表現できない。
4. **旧 Node フィールドの混在・散在**: `edit_field_id` のフラット連番空間に旧 Node プロパティ（`HALF_EXTENT` / `PRIMITIVE_KIND` / 旧 Grab 互換ビット `SCENE_FLAG_GRABBABLE`）とコンポーネントフィールドが同居し、旧互換参照が複数ファイルに散らばっている（なお `FLAGS` 上の `SCENE_FLAG_LOCKED` は現行の編集保護 ACL 正本であり、隔離対象外として明確に切り分ける）。

第3波（W13–W17）では **「コンポーネントを追加しても既存コードをほとんど触らずに済む土台」** を整備し、第2プリミティブ（`SphereMesh` + `SphereCollider`）の追加でその有効性を実証する。

---

## 2. 設計方針（固定する規約）

| 項目 | 方針 |
|:---|:---|
| **主担当領域** | `world-editing`（実装は `protocol` + `shared-sim` + `host-server` + `client/app`） |
| **1 PR ≈ 1 スライス** | 依存順に小さく着陸する。リファクタ（W13）と挙動拡張（W14–W16）を混ぜない。構成・契約・保証が変わる各 PR で該当 [`architecture/`](../../0_doc/architecture/current/README.md) 正本も同時更新する |
| **1 コンポーネント = 1 モジュール** | `client/shared-sim/src/scene_store/components/` 配下にカテゴリ別ディレクトリ（`foo/mod.rs` 形式）で配置。非リーフの `components/mod.rs` は配線専用（`mod` / 個別 `pub use` / `//!` のみ）とし、宣言的登録マクロ・`ComponentKind`・`ALL_COMPONENT_SPECS`・`lookup_field_spec` 本体は `components/catalog.rs`、ノード共通フィールド定義（`NODE_FIELD_SPECS`）は `components/node_fields.rs` へ移設する |
| **階層カテゴリパス** | `ComponentSpec::category_path: &'static [&'static str]` を正本とする（例: `&["Assets", "Procedural Meshes"]`、`&["Physics", "Colliders"]`）。空カテゴリはブラウザに出さない |
| **ロール抽象（値型 / DoD）** | Trait Object ではなく軽量 enum / struct で役割を抽象化する: `ComponentRole`（既存 8 Kind の割り当て: `BoxMesh → Mesh`, `Material → Material`, `MeshRenderer → Renderer`, `BoxCollider → Collider`, `Grabbable → Grab`, `Light → Light`, `Logic → Logic`, `ObjectRoot → Marker`）、`MeshAssetView`、`ColliderAssetView`（既存の `tape::ColliderShape` `#[repr(C, align(16))]` 構造体との名前衝突を避け、必要時に `tape::ColliderShape` へ変換）、`MaterialAssetView`。`FieldValueKind::ComponentRef { accepts: Option<ComponentRole> }`（または `ComponentRoleFilter`。`None` は `Logic` の `SOURCE/TARGET_COMPONENT` 等の任意ロール参照を維持）で解決時 fail-closed 検証・UI 候補フィルタを行う |
| **`edit_field_id` 番号帯規約** | `1..=99` は既存 Node / 既存 8 Kind の既存定数として完全凍結する。新規に追加する全コンポーネントフィールド（既存 8 Kind `k = 1..=8` への将来フィールド追加および新規 `k >= 9` の双方）は **`k * 100 + local_idx`（`k >= 1` 必須・`k == 0` 拒否、閉区間 `local_idx = 0..=99`、すなわち `k * 100 ..= k * 100 + 99`）** を規約とする。`protocol`（`lib.rs` / `edit_field.rs`）は凍結帯・番号帯ヘルパ境界・`known_field_id` 門番を担い、`shared-sim` が各 `ComponentSpec` の `field_id` 帯域・衝突を検証する |
| **旧経路の隔離** | `HALF_EXTENT` / `PRIMITIVE_KIND` および `FLAGS` 内の旧 Grab 互換ビット（`SCENE_FLAG_GRABBABLE`）の参照はシード／互換取り込み・出力アダプタ境界（`legacy_compat`）へ隔離し、描画・物理・Inspector の本線から直接参照しない。`FLAGS` 内の `SCENE_FLAG_LOCKED`（編集保護 ACL）は現行正本として切り分け維持する |
| **非交渉ルール** | Ring 1 (`SceneStore`) 単一 SSoT・1 フレーム 1 回凍結・Published 非汚染・SoftLease / 値域検疫 / 署名を弱めない・新規依存は人承認 |

---

## 3. 依存関係（波）

```mermaid
flowchart TB
  s738["s-738 第2波完了"]
  s738 --> W13["s-769 レジストリ分割 + category_path + 番号帯規約"]
  W13 --> W14["s-770 ComponentRole + 抽象ビュー"]
  W13 --> W15["s-771 Inspector 階層ブラウザ"]
  W14 --> W16["s-772 SphereMesh + SphereCollider 検証"]
  W15 --> W16
  W16 --> W17["s-773 旧 Node フィールド隔離 + 保証表最終整合"]
```

| 波 | スライス | 目的 | 依存 |
|:---|:---|:---|:---|
| **W13** | [s-769](../slices/world-editing/s-769-component-registry-modularize.md) | `registry.rs` のカテゴリ別分割・宣言的登録マクロ・`category_path`・`edit_field_id` 番号帯規約 | s-738 |
| **W14** | [s-770](../slices/world-editing/s-770-component-role-abstraction.md) | `ComponentRole` と抽象ビュー（`MeshAssetView` / `ColliderAssetView` / `MaterialAssetView`）および `SimPatch` / `SimArena` 投影のロール化 | s-769 |
| **W15** | [s-771](../slices/world-editing/s-771-inspector-hierarchical-component-browser.md) | Spatial Lens コンポーネントブラウザの `category_path` 多階層対応（W14 と並行可） | s-769 |
| **W16** | [s-772](../slices/world-editing/s-772-sphere-mesh-and-collider-benchmark.md) | 第2プリミティブ（`SphereMesh` + `SphereCollider`）追加による土台テストベンチ | s-770, s-771 |
| **W17** | [s-773](../slices/world-editing/s-773-legacy-node-field-compat-isolation.md) | 旧 `HALF_EXTENT` / `PRIMITIVE_KIND` / `SCENE_FLAG_GRABBABLE` の互換境界隔離と `architecture/` 保証表最終整合 | s-772 |

---

## 4. 目標ディレクトリ構成（W13 完了時のイメージ）

```text
client/shared-sim/src/scene_store/
├── registry.rs              // 薄ファサード（既存 re-export のみ維持）
└── components/
    ├── mod.rs               // 配線専用（mod 宣言・個別 pub use・//! doc のみ）
    ├── catalog.rs           // 宣言的登録マクロ + ComponentKind + ALL_COMPONENT_SPECS + lookup_field_spec
    ├── node_fields.rs       // NODE_FIELD_SPECS（ノード共通フィールド定義）
    ├── spec.rs              // ComponentSpec / FieldSpec / FieldValueKind / 共通コーデック
    ├── roles.rs             // ComponentRole / MeshAssetView / ColliderAssetView / MaterialAssetView（W14）
    ├── assets/
    │   ├── mod.rs
    │   ├── procedural_meshes/
    │   │   ├── mod.rs
    │   │   ├── box_mesh.rs
    │   │   └── sphere_mesh.rs     // W16
    │   └── materials/
    │       ├── mod.rs
    │       └── pbs_metallic.rs    // ワイヤ Kind::Material (=1) 維持
    ├── rendering/
    │   ├── mod.rs
    │   └── mesh_renderer.rs
    ├── physics/
    │   ├── mod.rs
    │   └── colliders/
    │       ├── mod.rs
    │       ├── box_collider.rs
    │       └── sphere_collider.rs // W16
    ├── interaction/
    │   ├── mod.rs
    │   └── grabbable.rs
    ├── data/
    │   ├── mod.rs
    │   └── object_root.rs
    └── world/
        ├── mod.rs
        ├── light.rs
        └── logic.rs
```

---

## 5. 第3波の完了定義（次のコンポーネント量産へ進む条件）

- `SphereMesh` / `SphereCollider` の追加が、既存 `BoxMesh` 固有コードの複製や Inspector UI コード変更なしにロール抽象と階層ブラウザへ自然に乗ること
- 本線（`scene` 描画・`host-server` 物理投影・`spatial_lens` 編集）から旧 `HALF_EXTENT` / `PRIMITIVE_KIND` / `SCENE_FLAG_GRABBABLE` への直接参照が隔離され、`SCENE_FLAG_LOCKED` による編集保護 ACL が損なわれていないこと
- 進捗は各スライスの `status` のみを正本とし、本書には転記しない
