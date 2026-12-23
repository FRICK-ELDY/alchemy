# L4 — `client/shared-sim/src`

[← host-server](11_host_server.md) · [README に戻る](README.md)

host-server と client/app の **両方に静的リンク**される純ロジック（ネットワーク I/O なし）。

```
shared-sim/src/
├── lib.rs
├── scene_store/     # SparseSet · LWW · SoftLease · Trash · Snapshot · op_chain
├── dual_ast/        # Logic AST · DualAstKernel（S15/S20/S28）
├── node_catalog/    # Formula / Shader 共通階層カタログ（s-1056）
├── sim_arena/       # 3-face Arena
├── sim_pages/       # MVCC pages · publish bridge
├── avatar_rig/      # 二次ボーン XPBD（host tick 未配線あり）
├── rigid_solver/    # 境界 + Noop + Phase B AVBD（`avbd/`・pure glam・既定）+ Phase A Rapier（optional feature・比較用）
├── bridge.rs · tape.rs · topology.rs · spatial.rs · xpbd.rs
├── slot_graph.rs · slot_undo.rs
├── delta_codec.rs · demo.rs · ids.rs
└── …
```

---

## フォルダ依存（論理）

```mermaid
flowchart TB
    classDef core fill:#b7410e,stroke:#ffd8a8,color:#fff
    classDef phys fill:#9b2226,stroke:#f4a261,color:#fff
    classDef proto fill:#005f73,stroke:#94d2bd,color:#fff

    proto["alchemy-protocol<br/>SceneEntry 等"]:::proto

    subgraph store["状態"]
        ss["scene_store/"]:::core
        dual["dual_ast/"]:::core
        ncat["node_catalog/"]:::core
        slots["slot_graph · slot_undo"]:::core
        ids["ids · demo"]:::core
    end

    subgraph runtime["実行時バッファ"]
        arena["sim_arena/"]:::core
        pages["sim_pages/"]:::core
        bridge["bridge.rs"]:::core
        tape["tape · topology · spatial"]:::core
    end

    subgraph phys["物理（部分配線）"]
        xpbd["xpbd.rs"]:::phys
        avatar["avatar_rig/"]:::phys
        rigid["rigid_solver/"]:::phys
    end

    delta["delta_codec.rs"]:::core

    proto --> ss & ids & delta
    ss --> arena & slots & dual
    dual --> ncat
    arena --> pages & bridge
    pages --> bridge
    xpbd --> avatar
    rigid -.->|"Phase B AVBD (default) / Rapier (optional)"| arena
```

---

## 消費者側からの見え方

```mermaid
flowchart LR
    sim["shared-sim"]

    hostBackend["host-server<br/>sim_backend · sim/"]
    appEpoch["client/app<br/>sync/epoch_* · sync/mvcc_mirror<br/>sync/owned_prediction"]

    sim --> hostBackend
    sim --> appEpoch
```

| サブフォルダ | 保証の要点 | 非保証（現状） |
|:---|:---|:---|
| `scene_store/` | SparseSet・LWW・cycle reject・SoftLease・Trash・`op_chain_hash` 畳み込み・`SimPatch`→Arena。単一レジストリに `ComponentKind`（39 種: Material / Light / Logic / ObjectRoot / Grabbable / BoxMesh / MeshRenderer / BoxCollider / **s-772:** SphereMesh=9 / SphereCollider=10 / **s-866（UIX Wave 1）:** Canvas=11 / RectTransform=12 / VerticalLayout=13 / Image=14 / Text=15 / Button=16 / **s-787:** RigidBody=17 / **s-812:** QuadMesh=18 / **s-814:** StaticMesh=19 / **s-866:** HorizontalLayout=20 / LayoutElement=21 / Mask=22 / **s-868（UIX Wave 3）:** Checkbox=23 / Slider=24 / ScrollRect=25 / InteractionBlock=26 / **s-869（UIX Wave 4）:** OutlinedArc=27［`UI / Graphics`・`validate_outlined_arc_geometry` で不正角度・内外半径逆転・非有限値を fail-closed 拒否］/ ArcLayout=28［`UI / Layout`・`validate_arc_layout_geometry` で同 fail-closed 拒否］/ **s-886:** SceneInspector=29［`ComponentRole::Ui`・`UI`・帯域 `2900..=2999`: `RootEntity = 2900` / `SelectedEntity = 2901`（`EntityRef`・既定 `0`）］/ **s-888:** ContextRadialRoot=30［`ComponentRole::Marker`・`UI`・フィールドなし・帯域 `3000..=3099` 予約；`has_context_radial_root` / `effective_context_radial_owner` / `context_radial_roots_for_owner` と `SpawnPrefab` の `EDIT_SCOPE_OWNER_SUB` UTF-8 検証を提供］/ **s-909:** FormulaRoot=31［`ComponentRole::Logic`・`Uncategorized / Formula`・`COMP_LOGIC`・帯域 `3100..=3199`（`Unpacked` / `Enabled` / `SchemaVer=1`）］/ FormulaNode=32［`ComponentRole::Logic`・`Uncategorized / Formula`・`COMP_LOGIC`・帯域 `3200..=3299`（`3200..=3213` の 14 フィールド）；双方とも Packed 状態で描画・物理・Grab サマリを立てず、`SceneStore::apply` の `logic_mutation_rev` を更新；`FieldValueKind::U32Range { min, max }` を追加］/ **s-926:** ConeMesh=33［`ComponentRole::Mesh`・`Assets / Procedural Meshes`・帯域 `3300..=3399`（`Radius`/`Height`/`Sides` プリセット `Low(12)/Medium(24)/High(36)`；`+Y` 頂点 / `-Y` 底面・中心原点基準）］/ ConeCollider=34［`ComponentRole::Collider`・`Physics / Colliders`・`COMP_COLLIDER`・帯域 `3400..=3499`（`Radius`/`Height`/`Offset`；Ring 2 `ColliderShape::CONE` 32B/align16 POD、`spatial` 円錐レイキャスト＋OBB 回転 AABB、Rapier `SharedShape::cone`、AVBD 外接 OBB 境界契約）］/ **s-936:** DevTool=35［`ComponentRole::Marker`・`Interaction / Tools`・フィールドなし・帯域 `3500..=3599` 予約；Common Tools 識別マーカー（リネーム耐性・無効化 fail-closed・旧マーカーレス Prefab 後方互換）］/ **s-1041:** ShaderRoot=36［`ComponentRole::Shader`（`= 11`・`is_spatial_authoring() == false`）・`Assets / Shaders`・`arena_summary_bit = None`・帯域 `3600..=3699`: `SHADER_ROOT_MODE = 3600`（`U32Enum`: `PBS`/`lilToon`/`DualAST`）・`SHADER_ROOT_UNPACKED = 3601`（`Bool`）・`SHADER_ROOT_SCHEMA_VERSION = 3602`（`U32Range 1..=1`）；`ShaderMode`・`ShaderAssetView`（`Copy`・ゼロアロケーション）と `shader_asset_view` / `entity_shader_asset_view` を提供し、`Material` に `MATERIAL_SHADER_REF = 100`（`ComponentRef { accepts: Some(ComponentRole::Shader) }`）を追加］/ **s-1042:** Texture2D=38［`ComponentRole::Texture`（`= 12`・`is_spatial_authoring() == false`）・`Assets / Textures`・帯域 `3800..=3899`: `TEXTURE_2D_ASSET_URI = 3800`（`FieldValueKind::AssetUri`・`alch://` fail-closed 検証）・`TEXTURE_2D_COLOR_SPACE = 3801`（`sRGB`/`Linear`）・`TEXTURE_2D_WRAP_MODE = 3802`（`Repeat`/`Clamp`/`Mirror`）・`TEXTURE_2D_FILTER_MODE = 3803`（`Linear`/`Nearest`）；`Texture2DAssetView`（`Copy`・ゼロアロケーション）と `texture_2d_asset_uri` / `texture_2d_asset_view` / `entity_texture_2d_asset_view` を提供し、`scene_contains_blob_blake3` の所有権ロンダリング検査を `Texture2D` へ拡張］/ **s-1058:** FluxTool=40［`ComponentRole::Marker`・`Interaction / Tools`・フィールドなし・帯域 `4000..=4099` 予約・`arena_summary_bit = None`；`FluxTool` 識別マーカー（リネーム耐性・無効化／デタッチ時 fail-closed）］/ **s-1059:** NodeBrowser=41［`ComponentRole::Ui`・`UI`・帯域 `4100..=4199`: `NODE_BROWSER_DOMAIN = 4100`（`U32Enum`: `Formula`/`Shader`、不正ドメイン値 `validate`/`wire_decode` fail-closed）/ `NODE_BROWSER_CATEGORY_HASH = 4101`（`U32Range`）・`arena_summary_bit = None`；Grabbable 共有ノード専用パネル］；`RectTransform.Anchors/Offsets`・`VerticalLayout/HorizontalLayout.Padding` は `FieldValueKind::F32x4` で定義し `ColorRgba` 流用を解消）・`ComponentRole`（**s-770 / s-772 / s-787 / s-812 / s-814:** 全 Kind に `Mesh` / `Material` / `Renderer` / `Collider` / `Grab` / `Light` / `Logic` / `Marker` / `Ui` / `PhysicsBody`［`is_spatial_authoring() == true`］を付与し、`components/roles.rs` に値型ビュー `MeshAssetView`（`Box` / `Sphere { radius, segments }` / `Quad { width, depth }` / **s-814:** `Static { blake3: [u8; 32] }`［`Copy`・ゼロアロケーション維持］）/ `ColliderAssetView`（`Box { half_extents, offset }` / `Sphere { radius }`；**s-883:** `BoxCollider` に `Offset`（`800`・`F32x3`・有限値・既定 `[0,0,0]`）を追加し、既存 `tape::ColliderShape`（`offset: [f32; 3]` 追加・32B/align16 POD）への `BOX`/`SPHERE` 変換、`spatial` OBB 回転＋オフセット AABB/レイキャスト、AVBD/Rapier オフセット衝突、`SimPatch::SetProceduralBounds.offset` → `SimArena::procedural_bounds_offset`、および `entity_grab_hit_collider_view` による client OBB 掴み判定を提供；**s-884:** `Canvas` に `UI_CANVAS_COLLIDER`（`1106`・`ComponentRef { accepts: Some(ComponentRole::Collider) }`・既定 `0`）を追加し、`projection/canvas_drive.rs`（`resolve_canvas_driven_box_collider` / `is_box_collider_field_driven` / `UI_CANVAS_DRIVEN_COLLIDER_HALF_Z = 0.01`）が同一エンティティまたは同一 `ObjectRoot` スコープ内の有効な `Canvas` → `BoxCollider` 参照に対して Projection 側で実効 `Offset = [0, 0, 0]`・`Size = [width_m * 0.5, height_m * 0.5, thin_z]` を優先適用（CRDT 書き戻しなし；非 `BoxCollider`・無効・未設定・存在しない ID・別 `ObjectRoot` は fail-closed 非駆動；`Canvas` 寸法・参照・有効変更時に `SimPatch::SetProceduralBounds` と `component_projection_rev` を即時伝播））/ `MaterialAssetView` / `ResolvedRendererView` / `RigidBodyView`（`RigidBodyMotionType` + `mass` + **s-789:** `gravity_scale` + `linear_damping`、`is_valid()` / `inv_mass()` fail-closed）を定義）・`ComponentCategory`・`ComponentSpec::category_path`（**s-771:** `category_path_children` / `category_path_children_from` / `CategoryPathChildren` が指定プレフィックス直下の非空子カテゴリ（昇順重複排除）と直下 `ComponentSpec`（`(title, kind)` 昇順）を決定導出；`MAX_CATEGORY_PATH_SUBCATEGORIES = 16` 上限を全階層で検証）・MVP `FieldSpec`（**s-769 / s-772 / s-787 / s-789 / s-812 / s-814:** `scene_store/components/` へカテゴリ別分割、`components/catalog.rs` の単一宣言的マクロで `ComponentKind` テーブルを生成、`components/node_fields.rs` に `NODE_FIELD_SPECS` を分離し `registry.rs` は薄ファサードを維持、`field_id` 番号帯規約と衝突を検証。`SphereMesh` は `Assets / Procedural Meshes`・`Radius`=`F32Positive`（`900`）・`Segments`=`U32Enum` プリセット `Low(12)/Medium(24)/High(36)`（`901`）、`QuadMesh` は `Assets / Procedural Meshes`・`Width`/`Depth`=`F32Positive`（`1800`/`1801`）、`StaticMesh` は `Assets / Static Meshes`・`AssetUri`=`FieldValueKind::AssetUri`（`1900`、`alch://` fail-closed 検証；`scene_contains_blob_blake3` と `collect_resolved_static_mesh_uris` を提供）、`SphereCollider` は `Physics / Colliders`・`Radius`=`F32Positive`（`1000`）・`COMP_COLLIDER`、`RigidBody` は `Physics / Dynamics`・`MotionType`=`U32Enum`（`1700`: `Dynamic/Kinematic/Static`）・`Mass`=`F32Positive`（`1701`）・`GravityScale`=`F32Range [-10.0, 10.0]`（`1702`、既定 `1.0`）・`LinearDamping`=`F32Range [0.0, 1.0]`（`1703`、既定 `0.0`）・`COMP_RIGID_BODY`）。未知 Kind は `from_u16` fail-closed。Material 表示名は PBS Metallic（discriminant 維持）。**s-715:** 描画サマリは `MeshRenderer`→`COMP_MESH_RENDER` のみ（`Material.arena_summary_bit = None`）。`BoxCollider`/`SphereCollider`→`COMP_COLLIDER`、`Grabbable`→`COMP_GRABBABLE`、`RigidBody`→`COMP_RIGID_BODY`（`1 << 3`）。**s-733/s-734/s-738/s-770/s-772/s-812/s-814:** **資産 Slot 分離可・ロール抽象解決** — `FieldValueKind::ComponentRef { accepts }` はワイヤ `EditSetField` を従来通り型/長さ検疫に留め、解決時 `resolve_component_ref_by_role` で fail-closed（`Some(role)` は該当ロールのみ許可・異ロール/detached/disabled/trashed owner は `None`、`None` は Logic の任意ロール参照維持）；`Renderer` の `Mesh`/`Material` は非ゼロ明示必須（`0`＝非描画）で `entity_projected_draw_mesh` により `BoxMesh` / `SphereMesh` / `QuadMesh` / `StaticMesh` を透過的に切替可能。**s-735/s-738/s-770/s-772/s-788:** 物理ボディ／Grab スコープは `entity_enclosing_rigid_body` → `entity_enclosing_body_or_object_root` で「最も近い有効な `RigidBody` を優先（子孫 `RigidBody` で境界打ち切り）、無ければ `ObjectRoot` へフォールバック」として排他スコープを評価（`entity_component_grabbable` / `entity_collider_promote_target` / `entity_object_root_collider_view` / `entity_grab_hit_half_extent` / `entity_has_component_authoring_role`）。`SetComponentProperty` で `ComponentRole::PhysicsBody`（`MotionType` / `Mass` / `GravityScale` / `LinearDamping`）が変更された場合も `component_projection_rev` を進め、host 側投影を即座に同期。`xpbd::predict_integrate` は `EpochSheet` の per-row `gravity_scale` / `linear_damping`（`damp = clamp(1 - linear_damping * dt, 0, 1)`、`g * gravity_scale * dt²`；既定 `(1.0, 0.0)` は従来と bit-identical）を適用し、`xpbd::solve_one` は `GRABBED` 保持中の静的（`inv_mass == 0.0`）ボディもターゲット追従可能とし、解放後は重力を受けず空中に留める。`Mesh`/`Collider` ロール駆動の `SimPatch::SetProceduralBounds`（球体は `half_extents=[r;3]`・`corner_radius=r`、`Segments` のみの変更は不要な bounds 更新を発行しない）→ `SimArena::procedural_bounds` 投影。**s-729 / s-737 / s-773:** Material 単独 `HALF_EXTENT` 描画フォールバックは **removed**（`MATERIAL_ONLY_DRAW_FALLBACK_RETENTION="removed"`）；新規作成ノードの物理／Grab は Collider／Grabbable コンポーネント投影のみを正本とし、旧 Node 互換プロパティ（`HALF_EXTENT` / `PRIMITIVE_KIND` / `SCENE_FLAG_GRABBABLE`）の読取・書込・検証・ワイヤ出力互換アダプタは `scene_store/legacy_compat.rs`（`alchemy_shared_sim::legacy_compat`）および旧デモ Manifest シード境界 `demo.rs` に完全隔離し、描画・物理投影・Inspector 本線から直接参照を排除（`FLAGS` 上の現行編集保護 ACL `SCENE_FLAG_LOCKED` は隔離対象外として維持） | ワイヤへのフル StableUuid 移行；複数 Material；BakeMesh；ObjectRoot 外の祖先無制限 Collider スキャン；Save 永続形状復元（S12）；`host-server` `EditSetField` でのクロス Component 存在・ロール事前拒否；1 階層あたり直下子カテゴリ 16 超；外部フェデレーション実取得・`alch://.../vcs/` 解決・`StaticAudioClip`；他プリミティブ（Capsule/Cylinder）の一括追加；保存済み旧ワールド DB の一括オフラインマイグレーション；`SCENE_FLAG_LOCKED` の別コンポーネント移行；`RigidBody` 角減衰／摩擦・反発のユーザー編集フィールドおよび複合コライダ。（+B 階層マクロの Create 連鎖は client `10_client_app.md` / s-736） |
| `ids` / `WireToLocal` | 3 層 ID（StableUuid / WireSlot / Local）と dense/sparse 骨格（x00e4 / S26） | host/SceneStore 本番経路での `WireToLocal` 保持・PROTOCOL_PIN の uuid 切替 |
| `dual_ast/` | `ComponentKind::Logic` sandbox・Ring1/Ring2 分離・tick 予算・handover state export/import（S15–S28）。`Button` の `UI_BUTTON_PULSE` に加え、**s-868:** `Checkbox`（`CHECKBOX_CHECKED`→`1.0`/`0.0`）および `Slider`（`SLIDER_VALUE`、`[Min, Max]` クランプ）を `LOGIC_SOURCE_COMPONENT` 経由で入力ソースとして購読可。**s-789:** `LOGIC_VALUE_B` の許容上限を `LOGIC_VALUE_B_MAX = 100_000.0` へ拡張し、`Driver` + `SetComponentFieldF32` が `0..=100_000` 内の整数かつ `known_field_id`・対象 `ComponentKind` の `F32Range`/`F32Positive`・`(spec.validate)` すべてを満たす `k * 100` 帯（`1702` `GravityScale` / `1703` `LinearDamping` 等）を fail-closed 駆動（`SetLightIntensity` / `SetEmissive` は `LOGIC_SCALAR_MAX = 1000.0` クランプを維持、`U32Enum` や未知 ID は拒否）。**s-909:** `dual_ast/ast/` に型付き複数ポート Formula AST 基盤（`FormulaValue`［`Copy`・非有限値 fail-closed］/`FormulaValueType`/`FormulaOp`/`FormulaFieldChannel`/`FormulaGraph`）を追加。`FormulaRoot` 直下の子 Slot（`1 ノード = 1 子 Slot`・`NODE_NAME` 単一利用）から決定論的 DAG を抽出し、純粋 Dataflow 依存辺（`in_a`〜`in_c`）への Kahn トポロジカルソート・循環隔離（`cycle_nodes`）・`MAX_LOGIC_NODES_PER_TICK` 予算打ち切り・未知 `FORMULA_ROOT_SCHEMA_VERSION` / 不正ノード隔離（`quarantined_roots`/`quarantined_nodes`）に加え、`SetVar -> StateVar` フィードバック辺（`feedback_edges`）を Dataflow 循環検査から分離。**s-910:** `dual_ast/kernel/` に `CompiledFormulaProgram`（`formula_ir.rs`・`logic_mutation_rev` 更新時のみコンパイルするフラット SoA IR と CSR Impulse 隣接リスト）・汎用レジストリ読取／書込（`formula_registry.rs`・`Bool`/`U32Enum`/`U32Range`/`F32Range`/`F32Positive`/`F32x3`/`F32x4`/`ColorRgba`＋`FormulaFieldChannel` 単一チャネル抽出・部分駆動・`ComponentRole::Logic` 自己書換拒否）・Dataflow／Impulse 2 レーン SoA 実行器（`formula_eval.rs`・`formula_impulse.rs`・`OnButtonPress`/`OnTimer`/`OnGrabStart`/`OnGrabEnd`/`OnPulse`・`SetVar`/`StateVar` フィードバックトグル・`MAX_IMPULSE_STEPS_PER_TICK` 予算・Ring 1 レート制限／Ring 2 volatile 分離・定常 60Hz tick ゼロアロケーション）・`DualAstRuntimeState::formula_states`（非有限値サニタイズ付き Handover）を追加し、既存 `ComponentKind::Logic` と並存評価。**s-911:** `dual_ast/ast/formula_dsl/` に Pure Rust・`#![forbid(unsafe_code)]` の宣言的 Formula テキスト DSL（`bind`/`var`/`let`/`drive`/`on`、`.x..w` チャネル指定、基本演算・`lerp`/`clamp`/`select`/`vec3`/`quat`）字句解析・再帰下降パーサ（`MAX_DSL_TEXT_BYTES`・制御文字拒否・`MAX_FORMULA_DSL_EXPR_DEPTH` 深度上限）・静的型検証器（Dataflow 循環拒否＋`SetVar -> StateVar` フィードバック辺分離・`MAX_LOGIC_NODES_PER_TICK`・`Logic`/`Formula*` 自己書換禁止）・決定論的正規化フォーマッタ（`format_formula_dsl`：空／非識別子／予約語／重複 `NODE_NAME` を `n_<component_id>` へ正規化し `parse(format(ast)) == ast` を保証）を追加し、既存 S 式 `dsl.rs`（`parse_dsl_text`/`to_dsl_text`）を破壊せず並存維持。**s-912:** `dual_ast/diff/`（`extract_formula_root_graph` / `format_formula_root_dsl` / `plan_formula_text_diff` / `plan_formula_diff_for_existing_root` / `plan_formula_create_new_root` / `FormulaDiffPlan`）を追加し、`FormulaRoot` 子 Slot 群 ⇄ `FormulaGraph` の双方向 AST Diff を決定論的マッチング（一意有効 `NODE_NAME` 優先→重複名／同 `op` は既存 `ComponentId` 昇順タイブレークで既存 `EntityId`/`ComponentId`・3D 配置座標を維持）とプロトコル無変更の 2 経路適用（既存変更・削除のみ＝S13 `apply_batch` 最大 32 Op；新規追加・新規 `FormulaRoot` 作成＝Phase A `EditSpawnPrefab` 原子生成＋確定 `entity_remap`/`component_remap` 解決後の Phase B S13 `apply_batch`、`MAX_EDIT_BATCH_OPS = 32` 超過は Phase A 発行前に fail-closed 拒否）で提供。**s-914:** `dual_ast/ast/formula_connect/`（`can_connect_port` / `can_disconnect_port` / `can_bind_external_ref` / `would_create_dataflow_cycle` / `would_create_impulse_cycle`）を追加し、ポート接続互換・型一致・自己接続・別ルート・Dataflow/Impulse 循環の事前検証と `SetVar -> StateVar` フィードバック辺受理、および `s-905` 外部 `Entity`/`Component` 参照バインド（`ComponentRole::Logic` 自己書換禁止）の単一 SSoT を提供。**s-1056:** `FormulaOp` を 51 種へ拡充し、数学（`Sin`/`Cos`/`Abs`/`Min`/`Max`/`Pow`/`Sqrt`/`Mod`/`Floor`/`Ceil`/`Smoothstep`）・ベクトル（`Dot`/`Cross`/`Length`/`Normalize`/`Distance`）・時間（`ElapsedTime`/`DeltaTime`、`FormulaEvalContext` の `now_sec`/`dt` 参照）の計 18 種を `kernel/formula_math.rs`・`formula_eval.rs`・`formula_connect/port.rs`・`formula_dsl`（`typecheck/builtins.rs`・`formatter.rs`・予約語）へ追加し、定常 60Hz ゼロアロケーション、`NaN`/`±Inf`/ゼロ除算/負 `Sqrt`/ゼロ長 `Normalize`/整数オーバーフローに対する fail-closed 抑制、`MAX_LOGIC_OPS_PER_TICK` 予算遵守、および `parse(format(ast)) == Ok(ast)` 往復を保証。**s-1057:** `FormulaOp` を 55 種へ拡充し、Impulse Flow 制御（`If`［`in_a: Bool` で True=slot 0 / False=slot 1 分岐］・`Sequence`［LIFO DFS スタックによる slot 0 サブチェーン完了→slot 1 の決定論的順序発火］・`Delay`［`in_a: F32` 秒後発火、固定上限保留キュー `MAX_PENDING_DELAYS_PER_NODE = 8` / `MAX_PENDING_DELAYS_TOTAL = 256`・ゼロアロケーション・負値／非有限／`> MAX_DELAY_DURATION_SEC` fail-closed・Handover 永続化］）と読み取り専用値観察 `Display`（Ring 1/2 書き込みゼロ・`eval_formula_display_values`）を追加。`FORMULA_NODE_IMPULSE_IN_SLOT`（`U32Range { min: 0, max: 1 }`）と `FormulaOutputPort::ImpulseOutAlt` により既存「入力ポートが上流参照」構造のまま 2 出力 Impulse 結線・循環検査・`MAX_IMPULSE_STEPS_PER_TICK` 予算保護を保証。**s-1060:** `dual_ast/ast/formula_connect/spawn_plan.rs` にポート自動引き出し時の型推論・有限デフォルト定数生成（`infer_data_input_value_type` / `default_const_value_for_type` / `plan_pull_input_const` / `plan_pull_output_display`）および外部コンポーネント／フィールド参照からの Source・Drive・Write ノード仕様生成（`FormulaRefSpawnMode` / `plan_ref_node_spawn`：`ComponentRole::Logic`・`ContextRadialRoot` 自己書換・保護フィールド・非対応/読取専用フィールドを fail-closed 拒否）の単一 SSoT ヘルパを追加。**s-1062:** `formula_dsl`（`lexer.rs` / `syntax.rs` / `parser/` / `typecheck/` / `formatter.rs` / `formatter_impulse.rs`）および `dual_ast/diff/` を拡張し、`if (cond) { ... } else { ... }`（`else if` 含む）・`delay(sec) { ... }`・`sequence { ... }`・`display(expr);` と `FormulaNode` 子 Slot 群（`FORMULA_NODE_IMPULSE_IN_SLOT` 含む）の 100% 決定論的往復（`parse(format(ast)) == Ok(ast)` および AST Diff Apply 往復）を保証。非 `Bool` 条件の `if`・非 `F32` 引数や負数／範囲外の `delay`・ブロックネスト上限超過（`MAX_FORMULA_DSL_BLOCK_DEPTH = 16`）を 1-based `(line, col)` 付き構造化診断で fail-closed 拒否（Op 0 件） | 接触/視線イベントトリガー；Phase A/B 跨ぎの単一 `scene_rev` 原子性；テキスト同時編集 CRDT；client 側予測評価；動的ループ（`While`/`For`）や再帰 Impulse・ユーザー定義関数・動的配列 |
| `node_catalog/` | **s-1056 / s-1057 / s-1062:** Pure Rust・`#![forbid(unsafe_code)]`・ゼロ外部クレートの Formula / Shader 共通階層カタログ基盤（`NodeDomain`・`NodeCatalogEntry`・`NodePortSpec`・`NodePayloadSpec`）。`FORMULA_NODE_CATALOG` が全 55 種の `FormulaOp`（Flow 制御 `If`/`Sequence`/`Delay` と `Display` を含む）と 1:1 網羅（コンパイル時 `const` 検証＋単体テストで重複キー禁止・ポート仕様と `formula_connect` 一致を保証）。`node_category_children` / `search_node_catalog` / `lookup_node_entry` により決定論的カテゴリ階層走査（空セグメント fail-closed）と ASCII case-insensitive 部分一致検索（完全一致＞前方一致＞部分一致ランク）を提供。**s-1062:** `node_catalog/completion.rs` にプレフィックス一致の関数補完候補（`complete_dsl_symbols` / `NodeCompletionCandidate`）・ポートシグネチャ整形（`format_node_signature` / `format_node_insert_text`）・用途別スターターテンプレート（`dsl_templates` / `lookup_dsl_template` / `FORMULA_DSL_TEMPLATES`：トグル回路・時間アニメ・ボタン遅延アクション、全件 `parse_formula_dsl` 検証済み）の静的照会 API を追加 | `ShaderNode` エントリ登録および Shader 用補完・テンプレートデータ（s-1063、`NodeDomain::Shader` は現状空スライス返却）；クラウド／AI コード生成 |
| `sim_arena/` / `sim_pages/` | 3-face・Carry-Over・MVCC gate。**s-789:** `GpuTransferableSoA` の GPU シェーダ契約レイアウトを変更せず、`soa.damping` を `linear_damping`、CPU 側 `HotPhysicsPage::gravity_scale`（既定 `1.0`）を `gravity_scale` として `PageXpbdAdapter::pull_page`・`Directory::cross_cell`・`quarantine_slot`・`page_fingerprint` / `pages_bit_equal` へ統合（定常 `hot_grows == 0`） | クロスアーキ決定論 |
| `avatar_rig/` / `rigid_solver/` | バッファ／境界型（**s-787:** `rigid_solver::COMP_RIGID_BODY` を `sim_arena::COMP_RIGID_BODY`＝`1 << 3` へ単一定義化；**s-790 Phase A:** optional `rapier` feature 配下に `RapierRigidSolver`［`RigidSolver` 実装・Rapier 型は完全隔離］を実装し `host-server` Ring 2 Step 2 へ配線；**s-790 Phase B:** `rigid_solver/avbd/` に pure-`glam` の `AvbdRigidSolver`［`RigidSolver` 実装・常時コンパイル・新規外部クレートなし］を実装し、`host-server` Ring 2 Step 2 の既定ソルバーへ切替完了；`rapier` は比較用 optional feature として隔離維持；**s-799 Phase 1:** AVBD の摩擦上限を現在法線力 `|f_n|` の 2D 等方クーロン円錐＋Stiffness Rescaling へ刷新し、ペナルティ `(k_n, k_t)` 分離・`k_t` 減衰により新規接触／`feature` 遷移初回 tick から摩擦が立ち上がる；**s-799 Phase 2（部分）:** 接線ウォームスタートを世界座標で保存（基底切替時の取り違えを防止）；**s-799 Phase 3:** 反復内双対（原論文 Algorithm 1）を採用し、ペナルティを最大質量正規化（`max(m_a, m_b) / h²`）・`α` は既存貫通のみに適用（[#802](https://github.com/FRICK-ELDY/alchemy/issues/802) のパラメータ不整合を解消）。滑り時の接線 Hessian は Stiffness Rescaling を撤去し `k_t` のまま（回転幾何剛性 `G̃` も参照実装に合わせ撤去）。箱同士の面軸衝突は SAT＋参照面への側面クリップで接触点を作り（1 ペア上限 4 点；超過時は最深点起点の空間分散選択；4〜5 段階段積み・ねじり多段・50:1 偏心・支持域外転倒を自動テストで検証、[#801](https://github.com/FRICK-ELDY/alchemy/issues/801)））| `avatar_rig` host tick 本配線；AVBD の CCD・凹形状・エッジ-エッジ/十字接触；辺軸が最良となる箱同士の厳密な辺-辺接触（頂点由来の近似）；100:1 以上の極端な高質量比での偏心積み・支持域全体に対する厳密な静力学一致；大規模スタック収束 |
| `delta_codec.rs` | PROTOCOL_PIN 準拠量子化 | V_ack/XOR 系 |

`RigidSolver` Phase B（pure-`glam` AVBD）は `host-server` Step 2 の既定ソルバーとして配線済み（`rapier` は比較用 optional feature として隔離維持）。Dual-AST Kernel は上表どおり実装済み（host `step_dual_ast` 結線は [11_host_server.md](11_host_server.md)）。

---

## 物理ソルバー責務境界（XPBD / AVBD / Rapier）

`shared-sim` 内の物理ソルバー群は責務と引退方針を次の表で分離する。

| 系統 | パス / 有効条件 | 対象と責務 | 広域判定 | 並存・引退方針 |
|:---|:---|:---|:---|:---|
| **AVBD（既定・剛体）** | `rigid_solver/avbd/`（常時コンパイル・既定） | `RigidBody` コンポーネント行（`COMP_RIGID_BODY`）の Ring 2 Step 2 衝突・摩擦・スタック・拘束解決（pure `glam`） | AVBD 内蔵 SAP（既存 LBVH 統合は未着手・非保証） | **現行正本**（引退対象外） |
| **Rapier（比較用）** | `rigid_solver/rapier/`（optional `rapier` feature・既定無効） | `RigidSolver` 境界の挙動比較・回帰検証リファレンス（`rapier3d` 型は完全隔離） | Rapier 内蔵 | **引退候補**（AVBD が比較用途を満たしリファレンス不要と判断された時点で feature ごと削除） |
| **XPBD（レガシー汎用行）** | `xpbd/`（常時コンパイル） | 非 `RigidBody` レガシー動的／掴み行の積分・Grab 追従・位置ベース拘束 | `spatial/` LBVH（`spatial/lbvh.rs`） | **段階縮小・引退候補**（`RigidBody` 移行完了および EpochSheet 引退［[x0119](../../../roadmap/slices/x0119-epoch-sheet-retire-sim-pages-delete.md)］後に縮小・撤去対象） |
| **XPBD（アバター二次ボーン）** | `avatar_rig/`（常時コンパイル・host tick 未配線） | Scene Store スロット外で動くローカル二次ボーン（揺れ物・先端ボーン 100〜150 本/アバター）のソフト距離拘束 | なし（ボーン間距離のみ） | **恒久並存**（AVBD の剛体責務と独立・引退対象外） |
