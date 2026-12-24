---
id: s-1104
slug: room-save-component-and-node-persistence
status: planned
area: [world, host, shared-sim, client, docs]
surface: [desktop, vr]
depends_on: [s-788, s-814, s-1102]
---

# s-1104 — Room Save 永続復元（S12 完遂：セッション作成ノード・スパース属性・全コンポーネントの完全往復）

> 対応 Issue: [#1104](https://github.com/FRICK-ELDY/alchemy/issues/1104)

**届ける結果（体感 1 文）:** 部屋の中で新規作成・編集したプロシージャル形状・空階層・`RigidBody`・`LilToonMaterial`・`Texture2D`・`ShaderRoot`/`ShaderNode`・`FormulaRoot`/`FormulaNode`・UIX（名前・有効状態・姿勢・S22 サブツリー所有権を含む）を Room Save したあと、部屋を再起動して再入室しても見た目・物理・ギミック・権限がそのまま復元される。

根拠: [asset-save-vcs-pipeline-plan.md](../../memo/asset-save-vcs-pipeline-plan.md)（Slice 4）· [s-788](s-788-rigidbody-projection-decouple.md) · [s-814](s-814-static-mesh-and-asset-uri.md) · [s-1102](s-1102-texture2d-async-fetch-and-gpu-upload.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/host-server/src/edit/save.rs`（`save_patches_from_ledger`）が、これまで除外されていた `session_created_nodes`（`EditCreateNode` / `EditSpawnPrefab` で作成した非 CAS ノード群、ただし揮発 UI サブツリーは除外）を最新ライブ姿勢・親子関係（親→子のトポロジカル順）・スパース属性（`NODE_NAME` / `NODE_ACTIVE` / `EDIT_SCOPE_OWNER_SUB`）とともに **`created_nodes`** パッチとして抽出し、それらが所有する `components` も `live_components` へ含める。また既存 canonical ノードに対する姿勢（`x..sz`）・`name`・`active`・`edit_scope_owner_sub` の変更も `fields` パッチへ含める | 揮発セッション UI パネル（`ContextRadialRoot = 30`・`SceneInspector = 29`・`NodeBrowser = 41` およびその配下サブツリー）の Room Save 永続化 |
| `world-server` の `WorldWeb.RoomSceneController.create_scene_save/2`（明示ホワイトリストに `created_nodes` を追加）および `World.Rooms.Scene.{Save,SavePatches.Normalize,SavePatches.Apply,Storage}`・`canonical_manifest.ex` が、既存の CAS `spawns`（64-hex `blake3` + `SpawnTicket` 必須）契約を緩めずに、非 CAS 専用 `created_nodes`（`blake3 == ""` 強制、非空 `blake3` は fail-closed 拒否）および後方互換任意フィールド `name` / `active`（既定 `true`）/ `edit_scope_owner_sub` を受け入れて packed CAS で canonical `scene` に永続化する（未記載の旧 DB エントリは既定値 `""` / `true` / `""` へフォールバック） | 既存保存済み旧ワールド DB の一括オフラインマイグレーション |
| **適用順とエラー契約**: `world-server` の Save パッチ適用順を `despawns` → `spawns` → `created_nodes` → `duplicates`（`source_pool = merged_entries ++ spawns ++ created_nodes`）→ `parents` → `fields` とし、親子循環は既存契約どおり **`:parent_cycle`**（`SceneSaveError::ParentCycle` → `edit_reject::CYCLE`）で返す。`World.SceneBudget`・`World.Verifier.verify_ripple/3`（`:save`）・`StaticMesh` / `Texture2D` 出所検疫（`s-1102` の `asset_tickets` 合流含む）・全 `components[].owner_entity_id` の保存後存在検証（孤児拒否）・揮発 UI Kind（`29`/`30`/`41`）拒否・予約ユーザー ID 拒否・`name`/`edit_scope_owner_sub` UTF-8／制御文字／長さ検証を fail-closed 適用する | ランタイム揮発状態（`FormulaNode` の `Delay` 保留キュー・`SoftLease`・Grab 保持状態・ローカル Undo 履歴）の Room Save 永続化 |
| Save 成功後、`host-server` の `clear_save_pending_matching` が実際に Save 昇格した `created_nodes` ID のみを `session_created_nodes` から解除し（除外した揮発 UI サブツリーの ID は誤消去せず保持）、直後の 2 回目 Save が冪等（差分なし・revision 非進行）であることを保証する | `World.Verifier.verify_ripple/3` の `:room_snapshot` / `:ownership` / `:grant` 新規配線 |
| 部屋再起動（ColdStart：`host-server` が `room_token/room_scene/fetch.rs` と `boot_session.rs` 経由で `SceneStore` へエントリ＋`NODE_NAME`/`NODE_ACTIVE`/`EDIT_SCOPE_OWNER_SUB`＋`components` を復元し、`sync_procedural_box_projection`・`DualAstKernel`・`SceneSnapshot` 配信を再開；`client/app` が受信スナップショットから `ShaderGraph`・`MaterialTableCpu`・描画を復元）で、プロシージャル形状・`RigidBody`・`StaticMesh`・`Texture2D`・`LilToonMaterial`・`ShaderRoot`/`ShaderNode`（`NODE_NAME` 連動 `MATERIAL_DYNAMIC_PARAMS` 含む）・`FormulaRoot`/`FormulaNode`・UIX・S22 部分 ACL が欠落なく復元される | クロスホストの Planned Handover 契約（`sim_state/`）の破壊的変更 |

## 完了条件

- [ ] `world-server/lib/world_web/controllers/room_scene_controller.ex` の `create_scene_save/2` ホワイトリストへ `created_nodes` が追加され、`world-server/lib/world/rooms/scene/{save.ex,save_patches.ex,save_patches/normalize.ex,save_patches/apply.ex,storage.ex}`・`canonical_manifest.ex` に `created_nodes`・`name`/`active`/`edit_scope_owner_sub`・canonical 姿勢パッチ・孤児コンポーネント拒否・揮発 UI Kind 拒否・`SceneBudget` 検査が実装されている（既存 CAS `spawns` の `SpawnTicket` 必須契約は不変）
- [ ] `world-server` テスト（Controller ConnCase 含む）で以下を固定：
  - `created_nodes`（階層・`name`/`active`/`edit_scope_owner_sub`・空 `blake3`）＋canonical ノード姿勢更新＋全種 `components` の Save → `compose_room_scene` 往復が完全一致
  - 親子循環が既存契約どおり `:parent_cycle` で拒否される
  - `created_nodes` への非空 `blake3` 注入・予約ユーザー ID・孤児 `owner_entity_id`・揮発 UI Kind（`29`/`30`/`41`）・不正 `name`/`edit_scope_owner_sub`・未承認 `StaticMesh`/`Texture2D` `blake3` が `:invalid_entry` で fail-closed 拒否される
  - `created_nodes` と `spawns`/`duplicates` が相互に親／`source_entity_id` 参照する複合 Save が規定適用順で整合する
- [ ] `client/host-server/src/edit/save.rs`・`room_token/room_scene/{fetch.rs,save.rs}`・`boot_session.rs`・`live_edit/` が `session_created_nodes`（揮発 UI サブツリー除外）とスパース属性・canonical 姿勢差分を Save 送信し、Save 成功後に昇格分のみ `session_created_nodes` から解除（揮発 UI ID は保持）して 2 回目 Save が冪等になる
- [ ] `host-server`＋`shared-sim` 結合テストで、`+B` 相当の資産 Slot 分離 Box・`Sphere`/`Cone`・`RigidBody`・`LilToonMaterial`+`Texture2D`・`ShaderRoot`/`ShaderNode`（`NODE_NAME` + `MATERIAL_DYNAMIC_PARAMS`）・`FormulaRoot`/`FormulaNode`・`NODE_ACTIVE = false`・`EDIT_SCOPE_OWNER_SUB`（S22 ACL）を含むセッションを Save → ColdStart 再初期化し、全コンポーネント・物理投影・Formula 評価・`ShaderParamSchema`・S22 ACL が復元されることを検証する
- [ ] `architecture/world-server.md`・`architecture/client.md`・`architecture/trust-boundary.md`・`architecture/current/{06_world_server,10_client_app,11_host_server,12_shared_sim}.md`（S12 非保証の解除を含む）をコードと同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`mix format` / `mix test` / `cargo fmt` / `clippy --all-targets -D warnings` / 全関連テストが通る

## 主変更境界

- `world-server/lib/world_web/controllers/room_scene_controller.ex` · `world-server/lib/world/rooms/scene/{save.ex,save_patches.ex,save_patches/normalize.ex,save_patches/apply.ex,storage.ex}` · `world-server/lib/world/canonical_manifest.ex`
- `client/host-server/src/edit/save.rs` · `client/host-server/src/room_token/room_scene/{fetch.rs,save.rs}` · `client/host-server/src/boot_session.rs` · `client/host-server/src/live_edit/` · `client/host-server/src/sim/projection.rs`
- [`world-server.md`](../../../0_doc/architecture/world-server.md) · [`client.md`](../../../0_doc/architecture/client.md) · [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) · [`06_world_server.md`](../../../0_doc/architecture/current/06_world_server.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/asset-save-vcs-pipeline-plan.md) · 前: [s-788](s-788-rigidbody-projection-decouple.md) · [s-814](s-814-static-mesh-and-asset-uri.md) · [s-1102](s-1102-texture2d-async-fetch-and-gpu-upload.md)
