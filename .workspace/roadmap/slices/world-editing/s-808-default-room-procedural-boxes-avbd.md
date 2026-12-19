---
id: s-808
slug: default-room-procedural-boxes-avbd
status: done
area: [world, protocol, client]
surface: [desktop, vr]
depends_on: [s-734, s-788, s-790]
---

# s-808 — デフォルトルームの 10 Box プロシージャル化 ＋ 3x3 に AVBD 剛体物理適用

> 対応 Issue: [#808](https://github.com/FRICK-ELDY/alchemy/issues/808)

**届ける結果（体感 1 文）:** 新規作成したデフォルトルームの 10 箱がすべてプロシージャル Box として Inspector で編集でき、3x3 の 9 箱が AVBD の剛体物理で自然に動き・積み・掴める。

デフォルトルーム整理 5 波のうち **Wave 1**。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `World.DemoScene.build/0` が 10 箱（`entity_id = 10..=19`）を `half_extent = 0.0` / `flags = 0` ＋ `components`（`ObjectRoot` / `BoxMesh` / `Material` / `MeshRenderer`［明示 Ref］/ `BoxCollider`）で生成する | 地面クワッドのプロシージャル化（Wave 3）・Light エンティティ化（Wave 2）・コインの `StaticMesh` 化（Wave 4〜5） |
| 3x3 の 9 箱（`10..=18`）に `Grabbable` ＋ `RigidBody`（`MotionType::Dynamic`, `Mass = 1.0`）を付与し、`host-server` 既定の AVBD 剛体ソルバーで駆動・Grab できる | 6 Slot 資産階層（`+B` マクロ型）への 10 箱展開（既存の `entity_id = 10..=19` を維持した単一エンティティ構成） |
| 19 番の Box は `Grabbable` / `RigidBody` を持たない静止プロシージャル Box として維持する | 既存の永続化済みルーム DB の自動マイグレーション（新規作成ルームのみ対象） |
| Rust ミラー（`alchemy_shared_sim::demo`）と ManifestSeal 共有テストベクタ（`World.DemoSceneVector` / `alchemy_protocol::demo_scene_vector`）を Elixir 正本と一致させる | AVBD 側の非保証項目（`avbd/mod.rs` の Non-guarantees） |

---

## コンポーネント構成（10 箱共通 ID 規約）

`entity_id = 10..=19` の各箱に決定論的な `component_id = entity_id * 100 + slot` を割り当てる（`1001..=1905`、衝突なし。`LiveEditLedger::seed_components` により `next_component_id` は自動的に最大 ID + 1 へ進む）：

| slot | Kind | discriminant | プロパティ | 付与対象 |
|:---|:---|:---|:---|:---|
| 1 | `ObjectRoot` | `4` | なし | `10..=19`（全 10 箱） |
| 2 | `BoxMesh` | `6` | `BOX_MESH_SIZE (61)` = `[0.25, 0.25, 0.25]` | `10..=19` |
| 3 | `Material` | `1` | 既定（PBS Metallic） | `10..=19` |
| 4 | `MeshRenderer` | `7` | `MESH_RENDERER_MESH (63)` = `eid*100+2`, `MESH_RENDERER_MATERIAL (64)` = `eid*100+3` | `10..=19` |
| 5 | `BoxCollider` | `8` | `BOX_COLLIDER_SIZE (65)` = `[0.25, 0.25, 0.25]` | `10..=19` |
| 6 | `Grabbable` | `5` | なし（既定 `scalable = true`） | `10..=18`（3x3 の 9 箱） |
| 7 | `RigidBody` | `17` | `RIGID_BODY_MOTION_TYPE (1700)` = `0 (Dynamic)`, `RIGID_BODY_MASS (1701)` = `1.0` | `10..=18`（3x3 の 9 箱） |

---

## 完了条件

- [x] `World.DemoScene.build/0` が 10 箱のプロシージャル Box コンポーネントと 3x3 `RigidBody` を出力する
- [x] `alchemy_shared_sim::demo` に `demo_scene_entries()` と `demo_scene_components()` を揃え、ManifestSeal 共有ベクタを再生成・一致確認する
- [x] `host-server` の回帰テストで、デフォルトルームの 3x3 Box が AVBD 剛体物理で駆動・Grab でき、19 番は static のままであることを検証する
- [x] `world-server` の ExUnit テスト・`shared-sim` / `protocol` / `host-server` の `cargo test`・`clippy -D warnings`・`mix format` が全緑
