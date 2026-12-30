# L4 — `client/host-server/src`

[← client/app](10_client_app.md) · [次: shared-sim →](12_shared_sim.md)

子プロセス（ヘッドレス空間ホスト）。

```
host-server/src/
├── main.rs · host_loop/（tick · edit_apply · gate_pose）· host_ipc/ · host_control.rs
├── room_token/          # JWT / JWKS / PoP / seal
├── network_worker/      # Zenoh 配信
│   └── publish/         # room · cell · lod · dedicated
├── sim/                 # epoch/ · wire_dirty · wire_map · triggers · grab · resume/ · lifecycle/ · projection · query
├── live_edit/ · edit/   # 12種 EditOp（acl/ · ops/ · batch · prefab · save）· RBAC · SoftLease · edit_log（commit_log · leases · snapshot · ops/ · mirrors/ · transport）
├── inventory_* · kick_evict …
├── sim_backend.rs · sim_state/  # PlannedHandoverBundle · CrashPromote
└── wire_tick.rs …
```

---

## モジュール大枠

```mermaid
flowchart TB
    main["main.rs"]
    loop["host_loop/<br/>tick · edit_apply · gate_pose"]
    ipc["host_ipc/<br/>親 client 制御"]

    subgraph authN["room_token/"]
        verify["verify · jwks · http · http_pop_client"]
        cred["credential_* · auth_broker"]
        seal["seal_cache · room_scene"]
    end

    subgraph net["network_worker/"]
        coord["coordinator · coalesce"]
        pub_["publish/ room · cell · lod · dedicated"]
    end

    subgraph simLayer["シミュレーション"]
        backend["sim_backend.rs"]
        simMod["sim/ epoch · wire_dirty · wire_map · triggers · grab · lifecycle · projection · query"]
        shared["alchemy-shared-sim<br/>dual_ast · scene_store"]
        tick["wire_tick · pose_delta · control_rate"]
        handover["sim_state/<br/>PlannedHandover · CrashPromote"]
    end

    subgraph spaceOps["空間操作"]
        edit["edit/ · live_edit/<br/>RBAC · SoftLease · Batch · catchup"]
        inv["inventory_spawn · inventory_despawn"]
        kick["kick_evict · presence · session"]
    end

    main --> loop & ipc
    loop --> authN & net & simLayer & spaceOps
    loop -->|"step_dual_ast 60Hz"| shared
    backend --> shared & simMod
    handover --> shared
    net -->|"zenoh-connect"| zenohd["relay-server"]
    authN -->|"HTTPS + PoP"| world["world-server"]
    edit -->|"Save / overlay / SpawnTicket"| world
```

---

## `room_token/` 深掘り

```mermaid
flowchart LR
    http["http.rs<br/>world API クライアント"]
    pop["http_pop_client.rs"]
    jwks["jwks.rs"]
    verify["verify/"]
    broker["auth_broker.rs"]
    credW["credential_worker/"]
    chain["credential_chain/"]
    seal["seal_cache.rs"]
    scene["room_scene/"]

    broker --> credW --> chain
    chain --> http & pop & jwks & verify
    verify --> seal & scene
```

Room Token / ManifestSeal / host key はすべて **world-server** 起点。SpawnTicket 検証は world 側で assets JWKS を見る。

---

## `network_worker/publish/`

```mermaid
flowchart TB
    mod["publish/mod.rs"]
    room["room/ — Room 主系列 frame"]
    cell["cell.rs — Spatial Interest（opt-in）"]
    lod["lod.rs"]
    dedicated["dedicated.rs — visual_overrides / grab_correct"]

    mod --> room & cell & lod & dedicated
    room & cell & lod -->|"FrameDelta (FlatBuffers AEAD · s-899)<br/>Snapshot (Protobuf RenderFrame)"| protocol["alchemy-protocol"]
    dedicated -->|"VisualOverridesState / GrabCorrect (s-1205)"| protocol
```

| 箱 | 保証 | 非保証 |
|:---|:---|:---|
| `publish/dedicated.rs` | publish 許可の net sample 後、`…/visual_overrides` は変化時に全件置換（最短 33ms、省いた変化は次送信で最新）。静止中も上書きと ack が届く。掴み Intent 中のスロットへ `…/grab_correct/{slot}` を同一 tick の ack / 対象 pose / holder で soft-put。署名と Room AEAD を維持 | put 到達；送信頻度下限；lod 同梱 |

---

## 編集・交代（S1〜S28 要点）

| 箱 | 繋がり |
|:---|:---|
| `edit/` / `live_edit/` | `…/edit` Proposal→Commit；保護ロック・サブツリー ACL・SoftLease；`op_chain_hash`；`…/edit_log` catchup；**s-1104:** `edit/save/`（`save_patches_from_ledger`）が揮発 UI サブツリー（`SceneInspector=29`・`ContextRadialRoot=30`・`NodeBrowser=41` とその子孫）を除外した `session_created_nodes` を親→子トポロジカル順の `created_nodes` パッチ＋スパース属性（`NODE_NAME` / `NODE_ACTIVE` / `EDIT_SCOPE_OWNER_SUB`）＋canonical 姿勢差分＋全所有 `components` として Save 送信し、Save 成功後は `clear_save_pending_matching` で昇格済み `created_nodes` のみを解除（揮発 UI ID は保持して 2 回目 Save 冪等）、ColdStart（`boot_session.rs`）で `RoomScene.entry_meta` と `components` を `SceneStore` へ復元；**s-814 / s-1042 / s-1102:** `StaticMesh.asset_uri` および `Texture2D.asset_uri`（`alch://`）の構文検証・小文字正規化（`SceneStore` と配信 `EditCommit` の一致）および `SetField` / `Batch` / `SpawnPrefab` と legacy `BLAKE3` における部屋既出 `blake3`／`prefab_ticket` 出所検疫（所有権ロンダリング防止）；独立 `Texture2D` blob を含む `SpawnPrefab` の検証済み `spawn_ticket` を `LiveEditLedger::pending_asset_tickets` に保持（barrier 失敗時ロールバック対応）し、Room Save パッチの `asset_tickets` へ送信・Save 成功後に一致エントリのみクリア；**s-888:** `edit/acl/`・`edit/listener.rs` で `ContextRadialRoot` ルート限定・`EDIT_SCOPE_OWNER_SUB == editor_sub` の `CoEditor` `SpawnPrefab` を許可（`SetField` 後付け・他人の `sub`・子付与・マーカー無しは拒否）し、`ContextRadialRoot` 配下の操作 Op は `Privileged` を含め開いた本人のみに制限（`Despawn` のみ `Privileged` 例外許可・通常 S22 ゾーンは維持）；**s-884:** `edit/ops/field.rs`・`edit/batch.rs` で有効な `Canvas.Collider` に駆動（Driven）されている `BoxCollider` の `BOX_COLLIDER_SIZE` / `BOX_COLLIDER_OFFSET` への直接 `EditSetField` を `is_box_collider_field_driven` 経由で `OP_UNSUPPORTED` 拒否（fail-closed）し、CRDT と Projection 値の乖離を防止；**s-887:** `session/mod.rs`（`evaluate_edit_control` / `edit_caps_for_session`）を `alchemy_protocol::sim_capability::resolve_edit_auth_tier` / `edit_caps_for_context` へ集約してロール文字列ハードコードを排除し、`edit/acl/`（`acl/{mod,context_radial,subtree_lock,inspector}.rs` に二層分割）の `edit_caps_allow_op_locked` を `edit/listener.rs` の `process_proposal` へ接続して全編集 Op に `EDIT_SCENE`、`SceneInspector` 関連 Op（`SpawnPrefab`・`SetField(SCENE_INSPECTOR_*)`・`Attach/Detach/SetEnabled`・`Despawn`・`Batch` 等）に `EDIT_SCENE | OPERATE_INSPECTOR` を fail-closed 強制（権限なしセッションは `edit_reject::AUTH` で拒否・tip 非進行）；**s-914:** 複数ユーザーが同一 `FormulaRoot` 配下の別 `FormulaNode` を同時に移動（`POS_X/Y/Z` 3 軸 POS バッチ 1 `EditProposal`）および結線（`EditSetField`）してもノード単位 SoftLease が競合せず（同一ノード競合時は `edit_reject::SOFT_LEASE`、`EDIT_SCENE` 欠如時は拒否、`FormulaRoot` の `SCENE_FLAG_LOCKED` 時は子ノード編集も保護ロック拒否）、クライアント双方の `SceneStore`・Formula DSL テキスト表示・60Hz `DualAstKernel` 実行結果が一致収束することを `edit/formula_collab_tests.rs` で検証；**s-940:** `edit/acl/logic_ring1.rs` を新設し、`LiveEditLedger::logic_authors` で `FormulaRoot` / `Logic` 最終書込アクター（`Despawn` / `Reparent` 抜去・`Batch`・`SpawnPrefab` 含む）を追跡、`apply_logic_ring1_effect` で保護ロック・S22 サブツリー ACL・SoftLease・`ContextRadialRoot` 本人限定・`ComponentRole::Logic` 自己書換拒否を fail-closed 適用；**s-1059:** `edit/acl/inspector.rs` の `OPERATE_INSPECTOR` 権限ゲートへ `ComponentKind::NodeBrowser = 41` および `NODE_BROWSER_DOMAIN` / `NODE_BROWSER_CATEGORY_HASH` を統合し、`SceneInspector` と同型に `EDIT_SCENE | OPERATE_INSPECTOR` を fail-closed 強制；**s-1148:** `edit/acl/avatar/` と `presence::PresenceIntents::user_root_entity_for_sub` を `edit/listener.rs` / `edit/batch.rs` / `edit/prefab.rs` / `edit/prefab_assets.rs` へ接続し、`AvatarRoot`（`46`）の `SpawnPrefab` に `Privileged` を含め全 `AvatarRoot` の `AVATAR_OWNER_SUB == editor_sub`（非空・単一・同一ノード重複禁止）および本人所有 `AvatarRoot` 既出または `sub == editor_sub` 一致 `SpawnTicket` のみ許可を必須化（`EditCommit` 配信時の小文字 URI 正規化含む）、`AvatarRoot` の `AVATAR_OWNER_SUB` 書換・`AttachComponent` は `Privileged` 限定（既存 `AvatarRoot` があるエンティティへの重複 `Attach` は全アクター禁止）、その他 `AvatarRoot` 変更（`SetField`/`Detach`/`SetEnabled`/`Despawn`）は所有者または `Privileged` 限定（`SetField(AVATAR_ASSET_URI)` は本人所有 `AvatarRoot` 既出 `blake3` のみ許可し他人アバター横取りを防止）。揮発 `AvatarWearer`（`47`）の `Attach` / `Detach` / `SetEnabled` / `SetField`（原子 `Batch` 最終状態整合による 1-Batch 着替え対応）は本人 `Presence` 帰属の `user_root` かつ本人所有のライブ有効 `AvatarRoot` の `blake3` のみ許可し、未署名 `pending_asset_tickets` をライブ着用権の根拠にしない（他者アバター着用・他者 `user_root` 改変・`SpawnPrefab` 内 `AvatarWearer` 混入は `edit_reject::AUTH` で fail-closed 拒否）。Dual-AST Ring 1（`edit/acl/logic_ring1.rs`）も `ComponentRole::Avatar` / `AVATAR_OWNER_SUB` を多層防御で拒否し、`edit/save/` は揮発 `AvatarWearer`（`47`）を Room Save から除外しつつ `AvatarRoot` の `asset_tickets` を転送（**s-1154:** `edit/acl/avatar/wear_flow_tests.rs` でクライアント着用バッチ `Attach + SOURCE_NODE=0 + ASSET_URI` 受理→召喚プレビュー `Despawn` の連続フローおよび非所有者直接 `EditProposal` 拒否時の元アバター・召喚プレビュー保全を結合検証；非保証: `AvatarRoot` 未召喚の直接インベントリ着用の暗号検証［`s-1155` 自動復元も一時 `EditSpawnPrefab` → `AvatarWearer` → 一時 `AvatarRoot` `Despawn` で既存 ACL を再利用］および `Presence` スロット解放・再利用時の `AvatarWearer` 自動クリーンアップ） |
| `snapshot_query` | `…/snapshot` tip キー `SceneSnapshot` キャッシュ（COW ロック外再構築）＋ per-`session_pub`/匿名 soft レート（P1-1） |
| `host_loop.step_dual_ast` | shared-sim Kernel → Ring1=`EditCommit` / Ring2=`visual_overrides`（Light/Emissive）＋ transform delta。**s-789:** `Driver` + `SetComponentFieldF32` で `k * 100` 帯（`1702`/`1703` の `RigidBody` `GravityScale`/`LinearDamping` 等）を書き換えると、同一 tick の `SceneStore::component_projection_rev` 進行→`sync_procedural_box_projection`→`step_dt` で即座に物理挙動へ反映。**s-910:** `step_split_with_grabbed` 経由で現在 Grab 中の Entity ID スライス（再利用スクラッチ・ゼロアロケーション）を供給し、`FormulaRoot`/`FormulaNode` 2 レーン SoA Kernel の Ring 1 汎用書込（`live_edit/snapshot.rs` の `apply_logic_ring1_effect` に `PropValue::F32x3` / `encode_f32x3` 対応追加）および Ring 2 volatile オーバーライドを既存 `ComponentKind::Logic` と並存配信。**s-940:** `DualAstStepOutput::ring1_sources`（並列 SoA スライス・定常ゼロアロケーション）で送信元 `FormulaRoot`/`Logic` エンティティ ID を伝播し、`apply_logic_ring1_effect(eff, src_eid)` へ接続。**s-1112:** `sim/triggers.rs`（`collect_contacted_entities_into`［AVBD 接触ペア＋`spatial/` LBVH＋狭域交差、空席 `user_root` 除外・対象フィルタ後上限適用］・`collect_gazed_entities_into`［サーバー保持の参加者 `user_root` `-Z` 頭部レイ・有限値/ゼロ quat 検証・最大距離 `<= 20.0 m`・同時評価上限 `MAX_GAZE_EVAL_TARGETS = 64`・自己ヒット除外］）から再利用スクラッチ経由で定常ゼロアロケーションに抽出し、`step_split_with_triggers` へ供給（既存 Ring 1 レート制限・`EDIT_SCENE`/削除エンティティ防御をそのまま適用；`InputEvent` リアルタイム頭部回転ストリームは別スライス責務） |
| `SimArena` 直接書込 × `SimPatch`（S26 / s-1123 / s-1122） | `drain_sim_patches` → `apply_sim_patches`（**s-1123:** `PhysicsWorld::wire_to_local`［3-tier・総エントリ上限付き］へ本番結線し、予約 ID・未マップ／上限超過 ID・正逆不整合を fail-closed スキップ；30Hz dirty 変換も `wire_to_local` 逆引きへ本番結線）→ **s-1122:** `step_dt` 内 Carry-Over → pre-step / XPBD / RigidSolver / ground / sanitize / Inspector / Step 3 階層伝播が `SimArena` Work 面を直接更新（旧 `sync_dirty_sheet_to_arena_work`・`sim/mvcc.rs`・`SimBackendKind::MvccXpbd` を完全撤去）→ `SimArena::apply_patches`（同一列は SimPatch 勝ち）→ `ArenaSnapshotPair` 出版＋`rotate_faces()` → 30Hz デルタ配信（`sim/wire_dirty.rs`）が `SimArena::published()`＋単一 `holder_slot` 権威を直接参照。**s-715 / s-770 / s-772 / s-926:** `Mesh` / `Collider` ロールの Attach/Detach/Enabled/SetField は `SceneStore::apply` で summary／ロール駆動 `SetProceduralBounds` を enqueue（`SphereMesh` / `SphereCollider` は `corner_radius = radius`、`ConeMesh` / `ConeCollider` は `ColliderShape::CONE` 32B POD・`support_half_y` 投影、不正寸法・範囲外セグメント/Sides プリセットは `edit/ops/` で `PAYLOAD` 拒否、`component_id == 0` による旧凍結帯域外フィールドへのノード書込は `edit/ops/`・`edit/prefab.rs`・`edit/batch.rs` で `OP_UNSUPPORTED` 拒否）。**s-728 / s-729 / s-773:** `sync_procedural_box_projection` は (0) ColdStart 直後および `CrashPromote`（`scene_snapshot == None`）時の canonical `components` フォールバック投影（s-808） (1) ビット／bounds パッチ時および `SceneStore::component_projection_rev` 進行時（`Material` / `ObjectRoot` 等 `SimPatch` を発行しない空間オーサリング系 Attach/Detach/Enabled を含む） (2) Create/Prefab/Batch spawn・Duplicate・RestoreFromTrash 成功時 (3) `empty_nodes` 残存中の各 tick — Attach パッチが `entity_rows` 前に discard されても empty→CuboidBoxes・Grab ミラーが収束。新規作成ノード（`half_extent = 0.0`・`flags = 0`）の物理ボディ寿命（昇格・降格・demote）および Grab 可否は Collider／Grabbable コンポーネント投影のみを正本とし、Manifest `SCENE_FLAG_GRABBABLE`／ノード `HALF_EXTENT` を正本にしない。**s-735 / s-770 / s-772 / s-773 / s-788:** 昇格／Grab 移動対象は最も近い有効な `RigidBody` を優先し、親方向に無ければ従来の enclosing `ObjectRoot`（さらに無ければ Collider 載体；`entity_collider_promote_target`）へフォールバック。物理形状・Size・Offset は排他スコープ内の先頭 `ColliderAssetView`（`entity_object_root_collider_view` → `to_tape_collider_shape`；**s-883:** `BoxCollider` は異方性 `half_extents` + `offset` を保持した `ColliderShape::BOX`、`SphereCollider` は `ColliderShape::SPHERE { extents: [r, 0, 0] }`）経由で投影し、Pass1 は「sized Collider ロールの promote_target 集合」で demote して `RigidBody` / `ObjectRoot` 後付け・無効化・除去後の二重 Cuboid を防ぐ。**s-788 / s-789:** コンポーネント正本エンティティでは `Grabbable` → `DYNAMIC` / `inv_mass` 直結を完全撤去し、**`RigidBody`（`entity_rigid_body_view`）のみを `ReadinessMask::DYNAMIC`・`inv_mass`（`1.0 / mass`）・`gravity_scale`（`[-10.0, 10.0]`、既定 `1.0`）・`linear_damping`（`[0.0, 1.0]` `[1/s]`、既定 `0.0`）の唯一の正本**に分離（`Dynamic`→`Kinematic`/`Static`・無効化・Detach 時は残存 `frame_delta_xyz` をゼロ化し `gravity_scale`/`linear_damping` を既定値へ戻して即停止；`Dynamic` 維持中の `gravity_scale`/`linear_damping` 変更時は `SLEEPING` を起床させ逆重力等で即座に動き出せる；静的 `Collider + Grabbable` も `xpbd::solve_one` の `GRABBED` 経路で追従し解放後は空中保持）。**s-1122:** 旧 `sim/mvcc.rs` / `MvccXpbd` 経路を完全撤去し、単一 `EpochXpbd`（`SimArena` 実行面）で定常 `hot_grows == 0` を維持。`sim/lifecycle/`（Trash backup/restore・Duplicate）も `grabbable` から推測せず `dynamic` / `inv_mass` / `gravity_scale` / `linear_damping` を忠実保持し、`sim/resume/`（Planned / CrashPoseOnly Handover）でも `scene_snapshot` 投影経由で `RigidBody` 正本不変条件（`DYNAMIC ⇔ inv_mass > 0` および `gravity_scale`/`linear_damping`）を維持。**s-790 Phase A / Phase B:** `sim/epoch/` の `step_dt` で `RigidBody` 駆動行（`rigid_body_rows`）を `alchemy_shared_sim::rigid_solver::AvbdRigidSolver`（既定・pure `glam`）＋`step2_rigid`（Ring 2 Step 2）へ配線し、OBB／球体の回転・積み重ね・Grab 協調・非有限出力ゲートを駆動（optional `rapier` feature 指定時は比較ベンチ用に `RapierRigidSolver` へ切替可能；Rapier 型は `shared-sim::rigid_solver::rapier` 内へ完全隔離；旧 Manifest 非 `RigidBody` 行は現行 Native XPBD を維持）。`sim/projection.rs` の `self.scene_flags` 同期は `legacy_compat::wire_flags_with_grabbable_compat` による Trash backup / Duplicate 向け互換ミラーに限定し（Save / Manifest パッチ正本は `LiveEditLedger::flags_of`）、`component_authored_entities` と `component_projected_boxes` を `sim/epoch/`・`sim/lifecycle/`・`sim/resume/` の全経路で維持して、コンポーネント投影／オーサリング済み Entity の `boxes.grabbable` が旧 `FLAGS` 書込や Handover 復元で上書きされないよう隔離（`SCENE_FLAG_LOCKED` 編集保護 ACL は `edit/acl/`・`live_edit/snapshot.rs`・`scene_flags` の全経路でそのまま維持）。旧 `HALF_EXTENT` / `PRIMITIVE_KIND` / `SCENE_FLAG_GRABBABLE` のシード・Prefab・Resume 互換参照は `alchemy_shared_sim::legacy_compat` に集約 |
| `sim_state` | `PlannedHandoverBundle`（SimState+SceneSnapshot+Dual-AST）・CrashScene promotion。**s-910:** `DualAstNodeState` の型付きランタイム状態（`FormulaNodeRuntimeState`：`FormulaValue`・`prev_button_pulse`・`prev_grabbed`・`last_applied_value`）の wire 往復および非有限値 fail-closed 検疫（`InvalidDualAstState`）を追加。**s-1057:** `Delay` 保留キュー（`pending_delays` / `pending_delay_len` ⇄ `pending_delay_sec`）の Planned Handover wire 往復と、上限超過（`> MAX_PENDING_DELAYS_PER_NODE`）・負値・非有限・`> MAX_DELAY_DURATION_SEC` の fail-closed 検疫を追加。**s-1112:** `prev_contact` / `prev_gaze` の Planned Handover wire 往復を追加し、handover 前後の不要な接触／視線エッジ再発火を抑止 |
| overlay despawn resync（P2-6 / P2-4） | 失われた overlay DELETE 後の正本再取得（最大 `MAX_RESYNC_ROUNDS`）。打ち切りは `OverlayResyncTracker` に未収束 id を残し、後続の共有ビュー更新で突き合わせて収束／解消。メトリクス: `alchemy_host_overlay_resync_{abandoned,reconciled}_total` / `outstanding` |

権限・失敗時の正本は [trust-boundary.md](../trust-boundary.md) 編集 op 表。

## 親との境界

| 経路 | モジュール |
|:---|:---|
| spawn / pipe `READY` | `main` + 親 `host_supervisor` |
| 親子 pipe IPC（supervised） / loopback TCP IPC（standalone） | `host_ipc` ↔ protocol `host_ipc` |
| 制御プレーン JSON | `host_control` · inventory_* · kick |
| Zenoh データ面 | `network_worker`（親の `bus` と対向） |
