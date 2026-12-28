---
id: s-1200
slug: component-spawn-migration
status: planned
area: [protocol, shared-sim, host, client, world, assets]
surface: [desktop, vr]
depends_on: [s-788, s-814]
retires: [s-1202]
---

# s-1200 — 生成経路をコンポーネント方式へ移行する

> 対応 Issue: [#1200](https://github.com/FRICK-ELDY/alchemy/issues/1200)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · 参照: [physics-rigidbody-separation-plan.md](../../memo/physics-rigidbody-separation-plan.md) · [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md) · [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) · [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md) · [12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

**届ける結果（体感 1 文）:** インベントリから取り出した物、デモシーンのコイン、Inspector で作った球、Prefab がすべてコンポーネントで構成され、Inspector から当たり判定・掴み・物理を同じ操作で編集できる。

## 背景

- インベントリ取り出し（`EditSpawn`）は `spawn_mesh_entry` で XPBD の球を作り、`client/host-server/src/sim/projection.rs` はこのメッシュをコンポーネント投影から除外している。
- デモシーンのコイン（entity 1）は `SceneEntry.blake3` だけで定義され、同じ旧経路で動く。
- Inspector の Sphere 作成は `primitive_kind::SPHERE` と `legacy_primitive_create_defaults` を使っている。
- `PrefabSpawnNode` はノード直下の `blake3` と旧形式の `HALF_EXTENT` / `PRIMITIVE_KIND` を運び、host は旧生成経路で物理行を作る。
- SpawnTicket の署名と単回使用は、world-server の `create_overlay_entry` がノード直下の `blake3` に対して検証している。`session_overlay` はコンポーネントを保持しない。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 4 つの生成経路が、旧形式フィールドを使わずコンポーネントの組み合わせで物体を作る | 保存済みの旧形式ワールドや旧形式 Prefab の自動移行 |
| 物理の参加は `RigidBody`、掴みは `Grabbable` と `Collider` の組、当たり判定は `Collider` が決める | メッシュ形状に沿った凹コライダーの自動生成 |
| インベントリへの保存時に `RigidBody` の有効フラグを保存し、取り出し時はその値で落下するかを決める | コンポーネントを持たない素材アセットの自動的な落下 |
| ルームに未登録の blob を `StaticMesh` で持ち込むときは、ライブに反映する前に world-server が SpawnTicket の署名・参加者・単回使用を検証する | 取り出し権限（host / owner）の変更 |
| 取り出した物体のコンポーネントは `session_overlay` に保存し、Save で canonical へ移す | overlay に登録しない `Texture2D` と `AvatarRoot` の出所検証方式の変更 |
| overlay に保存するコンポーネントは、登録時に Save と同じ形式検証を通し、すべての Asset URI の出所を world-server が確認する | overlay への `AvatarRoot`・`AvatarWearer` の保存 |
| デモシーンの Elixir 正本と Rust ミラー、ManifestSeal の共有ベクタが一致し続ける | host 側 XPBD の削除（後続の引退スライスで行う） |

## 設計方針

### 生成する構成

- コンポーネントを持たない素材アセット（GLB など）の取り出しでは、`ObjectRoot` + `StaticMesh` + `Material` + `MeshRenderer` + `BoxCollider` + `Grabbable` + `RigidBody` を持つノードを 1 回の操作で生成する。このとき `RigidBody` は無効にする。Inspector で有効にして保存すれば、次回から落下する。
- `Material` は既定値で付け、`MeshRenderer` から `StaticMesh` と `Material` の両方を参照させる。`entity_renderer_view` は両方の参照がそろったときだけ描画対象にする。
- `BoxCollider` の大きさは、取り出す client が素材の外形から決める。外形が分からない場合は `BoxCollider` の既定値を使う。
- 保存済み Prefab の取り出しでは、保存されたコンポーネントとその `enabled` をそのまま復元する。既定の構成は付け足さない。
- 物理の有効フラグには、既存のコンポーネント共通の `enabled` を使う。schema v2 の Prefab と `PrefabSpawnComponent` はすでにこの値を保存・送信しており、`entity_rigid_body_view` は有効な `RigidBody` だけを返す。
- インベントリへの保存は、コンポーネントを保持する schema v2 の Prefab 形式に統一する。
- デモのコインは素材アセットの取り出しと同じ構成にし、`RigidBody` を有効にして落下させる。`BoxCollider` の大きさはデモシーンの定義に固定値で持たせる。
- Sphere 作成は Create Box と同じ構成にし、`BoxMesh` と `BoxCollider` を `SphereMesh` と `SphereCollider` に置き換える。`ObjectRoot`・`Grabbable`・`Material`・`MeshRenderer` も付け、`RigidBody` は付けない。
- Prefab のノードは Transform、階層、ノード属性（`NODE_NAME`・`NODE_ACTIVE`・`FLAGS`・`COLOR_RGBA`・`EDIT_SCOPE_OWNER_SUB` など）を引き続き持つ。ノード直下の `blake3` と `HALF_EXTENT`・`PRIMITIVE_KIND` だけを外し、形状・見た目・物理は `PrefabSpawnComponent` に置く。
- `PrefabSpawnNode.blake3` は予約フィールドにする。`PrefabSpawnNode` を組み立てる各所は、このフィールドの指定を外す。
- host と client は、コンポーネント方式のノードに `HALF_EXTENT` と `PRIMITIVE_KIND` を書き込まない。Prefab の書き出しでもこの 2 つを除く。

### 出所検証と保存

- 素材アセットの取り出しと、ルームに未登録の blob を参照する `StaticMesh` を含む Prefab 生成では、host がそのノードを world-server の `…/overlay/entries` に登録してからライブに反映する。ルーム内にすでにある blob を参照する `StaticMesh` は、現行どおり登録なしで許可する。
- overlay のコンポーネントは `World.PlaceHashes` の許可リストと Save 時の既存 blob 判定に入る。そのため world-server は、登録するコンポーネントに含まれるすべての Asset URI（`StaticMesh` と `Texture2D`）を登録時に確認する。
- ルームの合成済みシーンにまだない `blake3` は、1 件ずつ SpawnTicket の署名・参加者・単回使用を現行と同じ `World.SpawnTicket` で検証する。1 件でも失敗した場合は登録全体を拒否し、消費したチケットの扱いを現行の失敗時とそろえる。
- `AvatarRoot` と `AvatarWearer` は overlay に保存しない。host はこれらを登録内容から外して従来の `LiveEditLedger` 経路で扱い、world-server はこれらを含む登録を拒否する。
- 素材アセットの取り出しでは、ルームに同じ blob があっても現行どおり SpawnTicket を検証する。
- overlay に登録するコンポーネントには、Save と同じ `SavePatches.Normalize` の検証を適用する。揮発性のコンポーネント（`SceneInspector`・`ContextRadialRoot`・`NodeBrowser`・`AvatarWearer`）を拒否し、Asset URI を正規化する。
- 各コンポーネントの所有ノードが登録するノードであることと、`component_id` が合成済みシーンの中で重複しないことを確認する。
- ノード直下の `blake3` を持つ旧形式の overlay 登録は、本スライスの移行完了時点で受け付けない。旧 `…/inventory/spawn` リスナーも、s-1202 で撤去するまでは素材アセットの取り出しと同じ構成で登録する。
- `session_overlay` にコンポーネントを保持できるようにし、`compose_room_scene` は canonical と overlay のコンポーネントを合成する。overlay の削除時は、そのノードのコンポーネントも一緒に消す。
- overlay に登録しないノードのコンポーネントは、現行どおり `LiveEditLedger` が保持し、Save のパッチで canonical へ書き込む。
- Save では overlay のコンポーネントを canonical へ移す。Save 時の出所検証も、コンポーネントの Asset URI を対象にする。
- `edit.proto` の破壊的変更に合わせて `PROTOCOL_PIN` を更新する。

## Phase

1. overlay のコンポーネント保存と出所検証
2. メッシュ取り出しとデモのコイン
3. Sphere 作成
4. Prefab の保存と生成

## 引退条件と目標レビュー期日

- 本スライスで生成経路をコンポーネント方式へ移し、host 側 XPBD と旧形式ノードは並走させたまま残す。
- **引退条件**: 本スライスと [s-1201](s-1201-grab-follow-and-collision-layers.md) の完了後、[s-1202](s-1202-retire-host-xpbd-and-legacy-nodes.md) で host 側 XPBD と旧形式ノードを撤去する。
- **目標レビュー期日**: **2027-03-31**。

## 完了条件

- [ ] インベントリ取り出しで生成した物体にコンポーネントが付き、`RigidBody` を有効にすると AVBD で動く
- [ ] `RigidBody` を有効にして保存した物体は取り出すと落下し、無効にして保存した物体はその場に留まるテストがある
- [ ] コンポーネントを持たない素材アセットは `RigidBody` が無効の状態で取り出される
- [ ] 素材アセットの取り出しとデモのコインで、`MeshRenderer` が `StaticMesh` と `Material` を参照し、`entity_renderer_view` が描画対象を返すテストがある
- [ ] デモのコインがコンポーネント構成になり、共有ベクタのテストが緑
- [ ] Sphere 作成がコンポーネント構成の球を作り、作成直後に落下しない
- [ ] Prefab の保存と生成がノード直下の `blake3`・`HALF_EXTENT`・`PRIMITIVE_KIND` を使わず、ほかのノード属性は保たれる
- [ ] コンポーネント方式のノードを作成して保存した Prefab に `HALF_EXTENT` と `PRIMITIVE_KIND` が含まれないテストがある
- [ ] 素材アセットの取り出しと、ルームに未登録の blob を持ち込む Prefab 生成で、チケットのない、署名が不正な、使用済みの、別の `blake3` を指す場合をライブ反映前に拒否するテストがある
- [ ] overlay 登録に含まれる 2 件目以降の `StaticMesh` や `Texture2D` の未検証 blob と、`AvatarRoot`・`AvatarWearer` を拒否するテストがある
- [ ] 揮発性のコンポーネント、所有ノードの不一致、`component_id` の重複、旧形式の `blake3` を含む overlay 登録を拒否するテストがある
- [ ] 取り出した物体のコンポーネントが Late Join と Save 後の再読込でも保たれる
- [ ] `PROTOCOL_PIN` を更新する
- [ ] [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md)・[06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)・[07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)・[world-server.md](../../../0_doc/architecture/world-server.md)・[protocol.md](../../../0_doc/architecture/protocol.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` と `mix format` / `mix test` が緑

## 主変更境界

- `protocol/proto/edit.proto`
- `client/shared-sim/src/demo/`
- `client/shared-sim/src/scene_store/duplicate/document.rs`
- `client/host-server/src/inventory_spawn/`
- `client/host-server/src/room_token/room_scene/overlay.rs`
- `client/host-server/src/edit/ops/lifecycle.rs`
- `client/host-server/src/edit/prefab.rs`
- `client/host-server/src/edit/prefab_assets.rs`
- `client/host-server/src/edit/save/`
- `client/host-server/src/live_edit/mirrors/spawn.rs`
- `client/host-server/src/live_edit/ops/node.rs`
- `client/host-server/src/sim/lifecycle/`
- `client/app/src/bus/edit/mirror.rs`
- `client/app/src/scene/shared_state/scene_defs.rs`
- `client/app/src/ai_consent/box_row/prefab.rs`
- `client/app/src/surface/desktop/inventory_flow/`
- `client/app/src/inventory/`
- `client/app/src/spatial_lens/extract/state/click.rs`
- `client/app/src/surface/desktop/app_frame/spatial_lens_actions.rs`
- `world-server/lib/world_web/controllers/room_scene_controller.ex`
- `world-server/lib/world/rooms/scene.ex`
- `world-server/lib/world/rooms/scene/`
- `world-server/lib/world/place_hashes.ex`
- `world-server/lib/world/demo_scene.ex`
- `assets-server/lib/assets/prefab/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
