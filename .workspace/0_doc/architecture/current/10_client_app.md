# L4 — `client/app/src`

[← client workspace](09_client_workspace.md) · [次: host-server →](11_host_server.md)

親プロセス。フォルダ／モジュール単位の繋がり。

---

## トップレベルモジュール地図

```mermaid
flowchart TB
    main["main.rs"]

    subgraph surfaceLayer["surface/ — 入出力面"]
        desktop["desktop/"]
        xr["xr/"]
        xrEmu["xr_emu/"]
        hot["hotswitch"]
    end

    subgraph uiLayer["UI"]
        sysui["system_ui/ · dash/"]
        lens["spatial_lens/<br/>extract/（state · bindings · layout · inspector_fields）"]
        dualEd["dual_editor/<br/>extract · pack · colors · instances · gpu/ · shaders/"]
        vk["virtual_keyboard/"]
        radial["context_radial/"]
        tools["tools/<br/>spec · state · hands · dev_tool/"]
        uiCore["alchemy-ui-core / ui-text"]
    end

    subgraph netLayer["ネット・部屋"]
        bus["bus/"]
        room["room.rs"]
        hostSup["host_supervisor.rs"]
        zc["zenoh-connect"]
        trust["alchemy-client-trust"]
        wApi["api/ (world · world_token · auth · operator · assets_fetch)"]
    end

    subgraph renderLayer["描画・予測"]
        wgpu["render_wgpu/"]
        scene["scene/<br/>gpu · mesh_gpu · pose_uniforms · shared_state<br/>動的 draw uniform（S23）"]
        epoch["sync/ (epoch_mirror · epoch_view · mvcc_mirror)"]
        pred["sync/ (owned_prediction · pending_local_ops)"]
    end

    main --> surfaceLayer & uiLayer & netLayer & renderLayer
    surfaceLayer --> uiLayer & renderLayer
    sysui --> uiCore
    bus --> zc & trust
    room --> hostSup & bus & wApi
```

| モジュール | 保証の要点 | 非保証 |
|:---|:---|:---|
| `spatial_lens/` | Hierarchy / Inspector；**s-886:** `spatial_lens/shared_slot/` と `controller/shared_slot.rs` により、ルーム接続中の開閉操作（Desktop / OpenXR 共通）で視線前方（`compute_spawn_pose_in_front_of_ray`・XR は `floor_model.inverse()` でワールド変換）に `ObjectRoot` + `Canvas`（`UI_CANVAS_COLLIDER` で `BoxCollider` を駆動固定）+ `BoxCollider` + `Grabbable` + `SceneInspector` を持つ単一共有 Slot を `EditSpawnPrefab` で生成し、ヒエラルキー表示・他者視認・掴み移動（`SharedState::canvas_display_pose` 経由で Grab 予測・スケール・`DisplayFrame` を 0 フレーム遅延同期）を成立。`world_ui::UixEngine` は `SceneInspector` 付き `Canvas` をスキップして二重描画を防止し、`inspector_allows_grab_hit` / `inspector_suppresses_grab` でパネル自身の掴みを許可しつつパネル越しの背後誤掴み・スクラブ中 Grab・掴み中誤クリックを抑止。閉じる（×／トグル）操作で Undo 非汚染の `Despawn` を発行し同フレームで描画・ヒットから即座に消去（RTT 中は `closing_slot_entity_id` で再バインド抑止）。未接続時は共有 Slot を作らず従来のローカル表示を維持。**s-887:** `SpatialLensController` を複数枚共有 `SceneInspector` Slot 対応（上限 `MAX_SHARED_INSPECTOR_SLOTS = 8`、`EntityId` 昇順で決定論的バインド・`pack_all_panels` で全枚 rebase 同時描画・非スクラブ中のレイヒットでフォーカス切替・`inspector_allows_grab_hit_multi` で全共有 Slot の掴みと背後誤掴み防止を両立）へ拡張し、各 Slot ごとに独立した `SpatialLensState`（`root_entity_id` による `flatten_scene_hierarchy_from` サブツリー表示・`selected_entity_id`・ホバー・スクラブ・検索フィルタ・テキスト編集・折りたたみ等の揮発状態を Slot 単位で完全分離）を保持。`read_scene_inspector_refs` で `SceneInspector.RootEntity` / `SelectedEntity` を毎フレーム同期（他クライアント変更を即座に描画反映、ローカル選択変更時は `SetComponentField` を発行）。クライアント UI 権限ゲート `shared_slot::can_operate_shared_inspector` は `alchemy_protocol::sim_capability::can_operate_inspector` のみに委譲し、接続中かつ権限なしのセッションは全パネルを閲覧専用（`read_only = true`、`VIEW ONLY` 表示、Spawn/Despawn・クリック・スクラブ・テキスト編集・Gizmo 操作を fail-closed 無効化）に固定。**s-904:** `SpatialLensState` にパネル単位・クライアントローカルの `collapsed_entities: HashSet<u32>`（0-Byte 同期なし・複数枚共有インスペクター間で独立・非 live エンティティ自動 prune・折りたたみ後スクロールクランプ）と `binding.rs` の非 Inspector 空間 Bit 30（`HIERARCHY_COLLAPSE_BIT`：`encode_hierarchy_collapse_binding` / `decode_hierarchy_collapse_binding`）を導入し、`frame_view` の `flatten_scene_hierarchy*_with_collapsed` で折りたたみ配下を DFS スキップ（`has_children` 維持・検索フィルタ入力中はバイパス・Slow path 漏洩防止）しつつ `hierarchy_pane` で子持ち行のみ `chevron_right` / `chevron_down` トグルを描画（クリック時は選択変更なし・`read_only` 時は fail-closed）。**s-905:** 従来のクリック `[Pick]` 方式（`RefBindPending` / `COMP_HEADER_PICK_REF` / `[Pick]` ボタン / 3D レーザー Pick `try_complete_world_ref_bind`）を完全撤去し、Resonite 形式の参照グラブ（`SpatialLensController` 保持のパネル横断ローカル揮発状態 `HeldRefGrab`・`GrabbedRefPayload::{Entity, Component}`、`extract/state/ref_bind.rs`・`controller/ref_grab.rs`・`surface/xr/core/frame/ref_grab_step.rs`）へ置換（`Clr` クリアボタンは維持）。Desktop（RMB）および OpenXR（左右 Grip）でコンポーネントヘッダまたはヒエラルキー行をグラブするとパネル本体 Grab を抑止して `HeldRefGrab` を開始し（パネル余白では従来のパネル本体 Grab を維持）、Grab 保持中に適合する `EntityRef` / `ComponentRef` フィールドへ Primary（Desktop LMB / XR Trigger）インタラクトしたときのみ署名付き `InspectorAction::SetComponentField` を発行（連続適用可・Grab 解放時は適用せず解除・複数枚共有インスペクター横断および同一パネル内での他 Entity 切替適用に対応）。型厳密一致・`ComponentRole`・`attached`・role 制約あり時の `enabled`・live 性・`read_only`・Canvas 駆動 Driven ロック（s-884）を fail-closed 検証し、`LaserCursorKind::RefGrab`・タイトルバーのローカル保持 ID チップ・適合参照フィールドのハイライト／不適合の非強調で視覚フィードバックを提供する。**s-906:** `GrabbedRefPayload::Entity` 保持中に他のヒエラルキー行または `* Root`（`INSPECT_ACTION_REPARENT_ROOT` → `0`）上で Grab を離したとき（Desktop RMB 解放／OpenXR 左右 Grip 解放、`controller/ref_grab.rs` の `release_held_ref_for_ray`）、既存の署名付き `InspectorAction::ReparentNode` を 1 回発行する（複数枚共有インスペクターのパネル A → パネル B 跨ぎに対応；Dash・Context Radial・VR yield 中断時は Reparent せず保持解除のみ）。参照適用との操作分離を維持（参照フィールド上リリースは無発火、`Component` ペイロードはヒエラルキー行／`* Root` リリースで Reparent せず、パネル外空間リリースは保持解除のみ）し、`can_reparent_to` / `try_drop_reparent_at_binding`（`extract/state/ref_bind.rs`）で自分自身・子孫（visited ガード付き上限 64 ホップの祖先ウォークによる循環判定）・現親 no-op・非 live（移動元／移動先）・`read_only` パネルを fail-closed 拒否する。`hierarchy_pane.rs` は `Entity` 保持中のホバー時に有効ドロップ先（ヒエラルキー行／`* Root`）のみローカルハイライト（`CONTROL_HOT` + `ACCENT` 枠）を描画し、無効ターゲットや `read_only` パネルは強調しない。**s-912:** `spatial_lens/formula_text/`（`FormulaTextSurfaceState` / `push_formula_text_section`）と `inspector_edit/formula.rs`（`publish_formula_spawn_prefab` / `publish_formula_batch`）を統合し、`FormulaRoot` 選択時に Inspector 右ペインへ Formula DSL テキスト面（ローカル編集バッファ・行/列エラー表示・Apply / Revert ボタン）を提供。他ユーザーによる同一 `FormulaRoot` 更新受信時もローカル未適用編集中バッファを上書きせず `remote_changed_while_dirty` 警告を提示し、Apply は `read_only` / `can_edit_scene_in_room`（`EDIT_SCENE`）を fail-closed 検査したうえで 2 フェーズ状態機械（Phase A `EditSpawnPrefab` → `formula_apply_commits` で `entity_remap` / `component_remap` 受信 → Phase B S13 `apply_batch`；Phase A 失敗時は無変更中止、Phase B 失敗時は回復診断表示）を駆動。**s-869:** 64B `GpuUiPrim`（`align(16)` 不変）と `instanced_prim.wgsl` に `UiPrimKind::OutlinedArc = 6`（`outlined_arc_payload`: `mid_angle_rad` / `half_sweep_rad` / `pack_unorm16x2(inner, outer)` / `border_px`）を追加し、CPU メッシュ再構築ゼロ・1 セクター = 1 Quad の SDF 扇形リングを描画（`UiPrimKind`: `0=RoundedBox` / `1=MsdfGlyph` / `2=DirectNumber` / `3=CubicBezierWire` / `4=ImageQuad` / `5=FlatRect` / `6=OutlinedArc`）。**s-866:** `FieldValueKind::F32x4`（`RectTransform.Anchors/Offsets`・`VerticalLayout`/`HorizontalLayout.Padding`）を 4 要素の数値フィールド（`PropertyKind::Vec4`）として表示・スクラブ編集し、範囲外・反転入力を fail-closed 拒否（`FieldValueKind::Bool` トグルにも対応）。**s-814:** `FieldValueKind::AssetUri`（`StaticMesh.asset_uri` 等の `alch://` URI）のインライン表示・編集に対応し、`scene/shared_state/` の単一 SSoT 経路から新規 `StaticMesh` 解決要求を `mesh-remount` ワーカーへ非同期投入・`scene/gpu/` で GLB またはロード中プレースホルダ（`empty_shell` 時も表示・`baseColorTexture` 時は白乗算）を描画。`api/assets_fetch.rs` は `alch://` の authority 省略または接続中 `assets_url` のホスト名一致のみ GET 許可し、未知外部 authority はネットワーク通信せず fail-closed。**s-716 / s-771 / s-772:** 右ペイン「コンポーネントを追加」は `shared-sim` `ComponentSpec::category_path` 駆動の多階層ブラウザ（UI 側ハードコード無し・`attach_browser_path` 階層状態＋キャッシュによる毎フレームゼロアロケーション描画・表示専用パンくず・`ACTION_ATTACH_BROWSER_BACK` で 1 段階戻る・同一階層の混在は子カテゴリ先頭→直下 `ComponentSpec`・空カテゴリ非表示・Desktop/VR 共通）。**s-772 実証:** `SphereMesh`（`Assets > Procedural Meshes`・`F32Positive` / `U32Enum`）と `SphereCollider`（`Physics > Colliders`・`F32Positive`）は `spatial_lens/` UI プロダクションコード無変更のまま自動列挙・Inspector 編集・`MeshRenderer.Mesh` ピッカー選択に対応。**s-717:** 右ペイン「子／親にエンティティを作成」。親作成は Create→Commit→Reparent（Create／follow-up Reparent の pending は put 前登録；SoftLease/RATE のみ 1 回リトライ・APPLY 等は即 Despawn；失敗時は Despawn で孤児除去＋関連 Undo レコード除去；Reparent 成功後は新親を Hierarchy 選択）。**s-736 / s-738:** `+B` Create Box は Empty `box` Create → host `new_entity_id` 待ちで `assets`／`view`／`mesh`／`material`／`render` を **Create のみ**連鎖し、最後に 1 EditBatch で Kind Attach＋MeshRenderer 明示 Ref（資産 Slot 分離の正道；SharedControlRate 8/10s 対策；旧 s-719 同一 Entity 6 Kind を置換）。**s-770 / s-772:** `FieldValueKind::ComponentRef { accepts }` の受け入れ `ComponentRole` に従い参照グラブ検証（`accepts_field` / `validate_for_field_id`・**s-905** で旧 `[Pick]` 方式を置換）で不正ロール割当を fail-closed 抑止（`accepts: None` の Logic 参照は任意ロール維持）；`scene/mesh_gpu.rs` は `entity_projected_draw_mesh` / `entity_component_grabbable` 等のロール抽象 API を本線とし、旧 Manifest / primitive の互換判定・シード書込・既定生成は `alchemy_shared_sim::legacy_compat` 境界へ集約（`scene/`・`bus/edit.rs`・`surface/desktop/app_frame.rs`・`spatial_lens/` 本線から `HALF_EXTENT` / `PRIMITIVE_KIND` / `SCENE_FLAG_GRABBABLE` の直参照を排除・s-773）；`scene/gpu/` は起動時に事前アップロードした 3 プリセット（`Low=12` / `Medium=24` / `High=36`）の単位 UV 球バッファ（`mesh::unit_sphere_cpu_mesh`、CCW 外向きワインディング）を使って `ProceduralDrawShape::Sphere` をゼロアロケーション描画する（PBS / Toon / Outline 共通）。**s-926:** 同様に 3 プリセット（`Low=12` / `Medium=24` / `High=36`）の単位円錐バッファ（`mesh::unit_cone_cpu_mesh`、側面＋底面キャップ、`+Y` 頂点 / `-Y` 底面の中心原点基準）を事前アップロードし、`ProceduralDrawShape::Cone` をゼロアロケーション描画する（`spatial_lens/` UI 無変更で `ConeMesh` / `ConeCollider` 列挙・編集・`MeshRenderer.Mesh` 参照に対応）。Desktop／XR Grab の hit OBB は `BoxDefs::grab_hit_obbs`（**s-883:** `entity_grab_hit_collider_view` による異方性 `BoxCollider` `Size` + `Offset`、`ray_hit_obb_with_offset` で回転・スケール・オフセット反映、未登録時は従来の uniform `grab_half_extent` へフォールバック）と描画 Slot（`render`）の pose を用い、開始・prediction／laser anchor・ホバーハイライト（`shared_state/`）は `entity_enclosing_body_or_object_root` により最も近い有効な `RigidBody` を優先・無ければ `ObjectRoot`（+B では `box`）へ解決し（**s-788:** Host 物理ボディルートと一致させ、子孫 `MeshRenderer` 描画はボディルート予測を相対 TRS で継承；Create Box マクロは `RigidBody` 非アタッチを維持して作成直後に落下せず空中配置可能）。ObjectRoot が Frame 欠落のときは hit pose で Grab 開始を seed（host Empty ワイヤ修正と promote `mark_dirty` が正本）。Kind 行は `ChromeAction.field_idx ≥ 64` 予約；1 階層あたり直下子カテゴリ表示は最大 16（`sub_slot` 4-bit = `MAX_CATEGORY_PATH_SUBCATEGORIES`） | Resonite 全カテゴリ・Hidden／プラグイン；全文インクリメンタル検索／履歴・パンくず直接クリックジャンプ；Web Guest パリティ；マクロ全体の単一 Proposal 化（Create 連鎖と finalize は別）；途中失敗時の孤児掃除；Despawn 自体の host reject；1 階層あたり直下子カテゴリ 16 超・ブラウザ行のスクロール；既存 `+S`（`INSPECT_ACTION_CREATE_SPHERE`）のコンポーネント階層マクロ化；Room Save／再シード永続（S12） |
| `context_radial/` | **s-870（UIX Wave 5） / s-888 / s-935 / s-936:** ルーム接続中（かつ `local_sub` あり）は `SpawnPrefab` で `ComponentKind::ContextRadialRoot = 30` + `EDIT_SCOPE_OWNER_SUB = local_sub` を付けた共有 UIX ツリー（`Canvas` → `ArcLayout` → 各項目 `OutlinedArc` + `Button` + `Text`、背景アニュラス、円形中央ハブ、下部ステータス；クロスヘアはローカル揮発のまま非同期）を共有 `SceneStore` へ展開し他ユーザーへ可視化、操作（ホバー／クリック／開閉）は本人のみ。ローカル `ContextRadialUix` は未接続・`view-only`・RTT 待ち中のフォールバックとして維持し、自分の共有 `ContextRadialRoot` がライブの間はローカル二重描画を抑止。退出時は `leave_room` で所有 `ContextRadialRoot` を自動 `Despawn`（Undo 履歴非汚染）。1 Canvas = 1 `GpuPanelHeader` = 1 DrawCall、常時 `LOD0`、Hover のみ変化時はレイアウト再計算ゼロ。Release-to-click・XR 磁気吸着／Press-Lock・Leave-pad 自動クローズ・全アクション（Save / Duplicate / `CreateEntity`［**s-717 / s-720 / s-936:** Dev Tool 装備時のみ表示・ルート Empty・Live＋編集権限（`can_edit_scene_in_room`）時 enabled；通常 Context からは除去］/ Undo / Redo / Inspector / Scale）の既存パリティを維持。**s-935 / s-936:** 旧固定トグル `ContextItemId::DevTool` を撤去し、`ContextRadialItemsInput`（`equipped_tool` / `grabbed_tool` / `gizmo_mode`）駆動の Common Tools 連動構成へ刷新（Desktop / XR 共通；XR は Context Radial オーナー手の装備・Grab 状態のみを参照）。未装備通常時は基本項目（Undo / Redo / Inspector / Scale）のみ、未装備かつツール Entity を Grab 中は `ToolEquip`（`Equip`）を追加表示して掴んだツールを装備＋Grab 解放、ツール装備中は `ToolUnequip`（`Unequip`）と `CommonToolKind::context_actions` 由来のツール固有アクション（Dev Tool は `New Entity` / `Open Inspector`［汎用 `Inspector` と重複抑止］/ `GizmoMode`［`Translate -> Rotate -> Scale` 循環切替、`close_on_press: false` で `SpatialLensState.gizmo_mode` とラベル `"Gizmo: Move"` / `"Gizmo: Rotate"` / `"Gizmo: Scale"` を同フレーム反映］）を表示し、解除（`Unequip` または Desktop `1` キー）で即座にデフォルト構成へ復帰 | サブメニュー階層；`view-only` `guest` の共有表示（現行ローカルフォールバック維持）；クラッシュ強制切断時の即時自動掃除（Privileged `Despawn` または再入室時掃除で対応）；`system_ui`（Dash）側の `AdaptedLayout` 廃止（Phase B） |
| `world_ui/` | **UIX Wave 1–4（s-866 / s-867 / s-868 / s-869） / s-885 / s-888:** 共有ワールド `SceneStore`（`UixPoseSource::Shared`＝`SharedState::canvas_display_pose` 経由で Grab 予測・親 `ObjectRoot` 予測継承・スケール上書き・`DisplayFrame` を 0 フレーム遅れ反映；テスト向け `UixPoseSource::DisplayFrame` も維持）と個人ローカル `SceneStore`（`UixPoseSource::Fixed`）の双方を駆動する SoA ゼロアロケーション `UixEngine`（描画前の `sync_poses` で Tier2 非破壊のポーズ即時同期）。**s-885:** `world_ui/arbitration.rs`（`world_ui_allows_interaction` / `grab_suppressed_by_world_ui` / `world_ui_occluded_by_world_hit`）で Desktop／XR 共通の `world_ui` × Grab 入力調停を一元化（Grab 保持中および XR リリースフレームは World UI ホバー／クリック／ドラッグを抑止・進行中ドラッグ即キャンセル、Slider／ScrollRect ドラッグ中は新規 Grab 開始を抑止＋Desktop は RMB 解放ラッチで暴発防止、Spatial Lens 参照グラブ保持中（`is_holding_ref`・**s-905** で旧 `[Pick]` 待機を置換）も World UI より優先、`canvas_driven_target_collider_id` で検証した自パネルの Canvas 駆動 `BoxCollider` のみ自己遮蔽を除外し非駆動コライダーや前方他オブジェクトによる遮蔽は fail-closed 維持）。`Canvas` / `RectTransform` / `VerticalLayout` / `HorizontalLayout` / `LayoutElement`（Min/Preferred/Flexible/`IgnoreLayout` 2-pass ソルバー）/ `Mask`（`clip_rect` 交差伝播・`ShowMaskGraphic`・0 DrawCall 増）/ `Image` / `Text` / `Button` / **s-868:** `Checkbox` / `Slider` / `ScrollRect`（2D ローカルスクロール＋`Mask` クリップ外ヒット拒否）/ `InteractionBlock`（背面要素へのレイ貫通遮断）/ **s-869:** `OutlinedArc`（`UiPrimKind::OutlinedArc = 6` 1 セクター = 1 Quad SDF・不正ジオメトリは fail-closed）・`ArcLayout`（子要素数 `N` に応じたセクター角度・間隔・ラベル中心座標の決定的計算、`IgnoreLayout` 子は通常アンカー配置）・`world_ui/hit` 極座標アニュラスヒット判定（`PolarArcHit` で内外半径・角度範囲を判定し `Mask` `clip_rect` も尊重；**s-888:** `can_interact_with_canvas` / `*_for_user` により `ContextRadialRoot` 配下の非所有者ホバー・クリック・レーザー吸着を fail-closed 拒否）から 1 Canvas = 1 `GpuPanelHeader`（OBB 板・1 DrawCall）へ Canvas 単位の 2 段階 Dirty 分離（Layout Dirty vs Visual/Hover Dirty；Hover および `Slider` ドラッグ中はレイアウト再計算ゼロ・`WorldUiVolatileState` で通信 0 Byte のローカル即時プレビュー）でベイク。`SpatialLensGpu` 3 段階距離 LOD（LOD0 / LOD1 ベイク / LOD2 ガラス板・LOD2 時は prim 転送省略）を Desktop／XR 双方へ接続。上限ガード（最大 32 Canvas・256 ノード/Canvas・深度 16・1024 prim/Canvas）。操作確定時は署名付き `EditSetField` を 1 Commit 送信（`Button` パルス・`Checkbox` トグル・`Slider` 値確定、いずれも `Logic` 連動可）。Desktop／XR レーザーへ `LaserCursorKind`（`Interaction` / `Slider` / `Default`）と XR `UiStickySurface::WorldUi`（Stickiness / Press-Lock；`Slider` / `ScrollRect` は連続ドラッグのためバイパス）を統合 | CSS Flexbox 折り返し（`flex-wrap`）・`GridLayout`・ステンシル非矩形マスク・`NestedCanvas` 階層合成・ジェネリック `Slider<T>` 多型・スクロール位置のルーム全員強制同期・`TextField` / IME・スプライト画像テクスチャ・複数行テキスト折り返し |
| `dual_editor/` | **s-913:** Unpacked（`FORMULA_ROOT_UNPACKED == true`）の `FormulaRoot` 配下子 Slot（1 ノード = 1 子 Slot）から UI 子 Slot を 1 つも生成せず（Zero-SubSlot）、専用 3D インスタンシングパス `DualEditorGpu`（① 3D ノードカード＆ポートドット＆警告バッジ `node_card.wgsl` ② 非共面 3D 3 次ベジェワイヤーリボン `bezier_wire.wgsl` ③ `SpatialLensGpu::msdf_atlas()` 共有の Tier-1 MSDF ラベル `msdf_label.wgsl` ＝最大 **定数 3 ドローコール/眼**）で一括描画。全 7 種 `FormulaValueType`（`Bool`/`I32`/`F32`/`Vec3`/`Quat`/`EntityRef`/`ComponentRef`）と Impulse / Feedback レーンを色・破線パターンで区別し、循環隔離（`CYCLE`）・欠損参照（`MISSING_REF`）・スキーマ／Enum 隔離（`QUARANTINED`）を警告バッジ＋枠強調で可視化。非有限座標・回転は fail-closed 除外。Packed（`FORMULA_ROOT_UNPACKED == false`）およびクライアント表示トグル OFF 時はインスタンス 0・ドローコール 0（RenderPass 非開始）、定常フレーム（グラフ無変更かつ Transform 無変更時）は `DualEditorPacker` が再パックおよび GPU 転送をスキップ。インスタンス予算は `MAX_LOGIC_NODES_PER_TICK` に準拠。Desktop（`surface/desktop/gpu.rs`）・OpenXR 両眼（`surface/xr/wgpu_session/{loop_run,render}.rs`）・XR Emulator（`surface/xr_emu/mod.rs`）の 3D ワールド描画パス（`draw_world` 直後、`view_world` + `proj`）へ統合。**s-914:** 物理 `BoxCollider`/`RigidBody` を一切使わない軽量 3D レイ交差ピッキング（`pick.rs`：ポート球交差優先→カード矩形交差、Packed／非表示時は 0 件）、ローカル揮発インタラクション状態機械（`interact/`：`DualEditorInteraction` — ノードカード掴み移動のローカルプレビュー［移動中は接続済み既存ワイヤーもリアルタイム追従］→解放時ワールド座標 `POS_X/Y/Z` 最大 3 Op の 1 `EditProposal` POS バッチ＋Undo 記録、ポート間ドラッグ結線とプレビューワイヤー描画［`shared-sim` `can_connect_port` で型適合・自己接続・Dataflow 循環を事前検証し、`SetVar -> StateVar` フィードバック辺を受理、違反は fail-closed 拒否＋ローカル視覚フィードバック警告描画］、入力ポート結線解除、`s-905` `HeldRefGrab` による `Entity`/`Component` の Primary インタラクト結線［`can_bind_external_ref`＋`read_only`/`EDIT_SCENE`/`SCENE_FLAG_LOCKED` fail-closed 拒否］、Pack/Unpack トグル［`FORMULA_ROOT_UNPACKED`、Inspector Formula セクションの `Pack/Unpack` ボタン含む］）、および Desktop（LMB/RMB）・OpenXR（Trigger/Grip、左右ハンド整合）入力アービトレーション（`arbitration.rs`・`surface/xr/core/frame/dual_editor_step.rs`：ノード／ポート上では通常ワールド Grab と World UI クリックを抑止し空間外では通常動作）を実装 | 編集中一時カーソル／プレビューワイヤーの 60Hz ネットワーク常時同期；複数ノード一括ボックス選択・グループ化・マクロサブグラフ；60Hz ライブ実行値のネットワーク常時配信；3D 自動レイアウト／ミニマップ；非 ASCII（Tier-2 CJK）ラベル描画 |
| `tools/` | **s-933（s-701 / s-720 移設） / s-934 / s-935 / s-936:** Resonite 流 Common Tools の共通基盤（`spec.rs`: `CommonToolKind`［初期要素 `DevTool`］・`CommonToolSpec`［`marker_component: ComponentKind::DevTool`］・`CommonToolContextAction`［**s-935:** `NewEntity` / `OpenInspector` / `GizmoMode` を `CommonToolKind::context_actions()` で宣言］・単一識別ヘルパー `identify_common_tool_entity` / `resolve_grabbed_common_tool` / `find_live_common_tool_entity`［Desktop / XR 共通；有効な `ComponentKind::DevTool` マーカーを最優先しリネーム耐性を確保、無効化マーカーは fail-closed、未添付の旧 Prefab への後方互換も維持］、`state.rs`: デバイス非依存の装備状態機械 `ToolEquipState`、`hands.rs`: **s-936** XR 左右手独立コンテナ `PerHandToolEquipState`）と第 1 種ツール実装（`dev_tool/prefab.rs`: 黄色コーン `ConeMesh` + `ConeCollider` + `Material` + `MeshRenderer` + `ObjectRoot` + `Grabbable` + `DevTool` マーカーの atomic `EditSpawnPrefab` 生成・fail-closed ポーズ検証・Zenoh 送信）。`ToolEquipState` は明示的 `equip` / `equip_grabbed`（掴んだ実 Entity への直接バインド・同一ツール再装備は `AlreadyEquipped` で冪等維持・選択保持）と `unequip` / `reset`（未装備時は no-op・解除／切替／ルーム退出時はツール固有状態とバインド Entity を確実にクリア）を提供し、10 秒 `spawn_pending` タイムアウト、`SceneStore` 同期（エンティティ消滅／マーカー無効化／ルーム空化時のクリア）、自己当たり判定除外（`IgnoredSelf`）、Open Inspector ターゲット解決（選択中 Entity または Root フォールバック）を保証する。旧 `dev_tool/` を置換し、Desktop の先端選択→Open Inspector・ルート Empty 作成経路を `ToolEquipState` 経由で駆動。**s-934:** Desktop 入力所有時（Dash 閉・テキスト非編集中・全修飾キーなし・非 repeat・非 synthetic・XR Emulator 非転送中）に `Digit2` で `CommonToolKind::DevTool` を明示 `equip`（連打は冪等維持・重複トースト／スポーンなし）、`Digit1` で明示 `unequip`（未装備時は無副作用 no-op）を Spatial Lens（Inspector）表示中も含め常時優先（`winit_handler/hotkeys/`・`app_frame/dev_tool.rs`）。旧 `KeyU` トグルと旧 3D Gizmo 数字ショートカット（`1/2/3`）を撤去（`X=World/Local`・`G=Snap` は維持）し、HUD トースト（`hud_toast.rs`）およびアイドル操作ヒント（`hud_help.rs` の `[1/2] Tool` バッジ）を新キーバインドへ同期。**s-935 / s-936:** `context_radial/` と連動し、Desktop および XR（`surface/xr/core/frame/tools_step.rs`・`context_step.rs`・`lifecycle.rs`）で左右手独立の Grab → Context `Equip` / `Unequip`・`New Entity`・`Open Inspector`・3D Gizmo モード循環切替、XR プライマリトリガー rising edge による左右手独立の先端ヒット選択（`world_hit_pairs` 再利用・Dash/Context/Grab/RefGrab/DualEditor/WorldUI/Lens/Gizmo 優先ガード）、および非 live エンティティ／ルーム退出・切替時の状態クリアを駆動 | 2 種目以降の Common Tools（Shape / Material / Color / ProtoFlux）および `3`〜`9` キー割当；レーザー引き寄せ自動 Equip ジェスチャ；キーバインドのユーザー任意リマップ UI；Tool Shelf / MultiTool / ToolSimulator / Custom Tools；`protocol/` ワイヤ変更 |
| `prefs/operator/` · `api/operator/` · `api/refresh_vault.rs` · `voice/block_prefs.rs` | **s-965 / s-966 / s-974:** 端末永続状態の運営境界分離、`/me` 運営 ID 不一致の事後検知、保存済み資格送信前の接続前運営照合ゲート、および対話起動 Remember Me 復元の非同期化。`prefs/operator/{endpoints.rs,store.rs,binding.rs,vault_sync.rs}` が `ConnectionProfile` / `OnboardingPrefs` に確認済み `(operator_id, handle_domain)` と `remembered_auth_url`/`remembered_operator_id`・`OperatorMismatchRecord` を保持し（旧 JSON は未確認扱い・自動移行なし）、`api/refresh_vault.rs` が OS 資格情報キーを `(auth_url, operator_id, username)` の BLAKE3 ハッシュ（`v2:`）で分離。`api/operator/{fetch.rs,async_restore/}` が対話起動時の Remember Me 自動復元（`spawn_boot_restore_worker`・`BootRestoreGate`・読み取り専用評価 `run_boot_auto_restore_checked`）および接続切替（`apply_operator_endpoints` 非同期プローブ）をバックグラウンドで並行実行し、Auth と World の `GET /api/v1/operator` を 3 秒タイムアウト・`redirects(0)` で並列照合（`schema_version == 1`・Auth/World 一致・保存済み `operator_id` 一致のみ許可；不成立時は不一致／未確認／障害の 3 区分で案内、障害・未確認時は資格保持、手動ログインは待たせない）。`surface/desktop/session_flow/boot_restore/` が UI スレッドで `(generation, auth_url, world_url, auth_work_epoch)` と終了フラグを照合してコミット（`apply_boot_restore_persistence`＋`AuthGate`＋`MainHub` 遷移）し、手動入力・フォーム操作・手動ログイン／登録・接続変更・ログアウト・終了後の遅着結果と副作用をすべて拒否する。`voice/block_prefs.rs` は `(operator_id, account_sub)` 単位の `by_member` で永続ブロックを分離（旧 `by_account` は自動移行しない）。`surface/desktop/session_flow/{affiliation_fetch.rs,auth_actions.rs,auth_poll.rs,leave_rejoin.rs}` が A→B→A 切替・ログアウト時の `clear_operator_runtime_caches`、不一致時の即時停止（`halt_auto_resend_on_mismatch`・`AffiliationState::OperatorMismatch`・`UiAction::ResetOperatorMismatch`）、および非同期接続前照合通知の反映を結線し、`main.rs` / `surface/desktop/run.rs` / `room/token_refresh.rs` で不一致停止中の自動復元・自動リフレッシュを遮断（CI / silent 起動の同期失敗契約は不変） | 起動時の自動 Join；`assets-server` との接続前照合（後続課題）；サーバー側の訪問者 ACL 分離・外部 JWT 受入れ（P2+） |
| `boot_timing/` | **s-972 / s-973 / s-974:** 単一単調時計（`T0 = Instant::now()`）でプロセス起動から初回 present（`T_present`）・メニュー操作可能時点（`T_menu`）・初回実ユーザー入力（`t_first_input`）および各準備区間（`prefs_vault` / `operator_restore`［s-974 より対話起動 Remember Me 復元時は `BootRestoreKind::Deferred` の非同期ワーカー起動区間を計測］/ `jwks_refresh`［s-973 より起動時は `BootJwksOutcome::Deferred` の非同期ワーカー起動区間を計測］/ `surface_setup` / `window_create` / `gpu_init`［`wgpu_device_init` + `gpu_pipelines_init`］/ `ui_initial_rebuild` / `first_render`）を分離計測する（`SharedState::boot_timing` 経由）。庭の追加後に同じ時計で `T_touch` を記録できる拡張点（`mark_touch_ready`）を備える。未記録値は `None`（ログ `missing` / JSON `null`）のまま保持し `0` 秒扱いしない。出力型は閉じた列挙型と数値のみとし、資格情報・入力テキスト・接続先 URL／履歴を構造上含めない。任意の環境変数 `ALCHEMY_BOOT_TIMING_JSON` でローカル JSON 出力、`ALCHEMY_BOOT_TIMING_EXIT_AFTER_MENU=1` で初回 `T_menu` 後のクリーン終了（ベンチマーク計測）に対応 | 外部分析サービス・リモートテレメトリ送信 |
| `alchemy-client-trust`（`WorldJwks`） | **s-973:** 起動時（`main.rs` の `spawn_background_refresh`）および接続先変更時（`SharedState::apply_endpoints` の `retarget_world` + `request_refresh`）の World JWKS 取得を表示経路から外し、バックグラウンドスレッドで非同期実行する。同一 `(jwks_url, generation)` の進行中取得を重複抑止（single-flight）し、切替中（A→B / A→B→A）の遅着応答は `(jwks_url, generation)` 照合で破棄する。鍵未取得時は fail-closed で検証を拒否し、応答回復後の再取得で検証可能状態へ復帰する | 鍵検証の省略・緩和；ハード TTL（300s）超過時のオフライン許可 |
| `surface/desktop/` · `system_ui/dash_panel/viewport.rs` | **s-975 / s-980:** Desktop 初期ウィンドウサイズをモニター作業領域に収まる論理寸法から決定（`compute_initial_desktop_window_logical_size`）し、作成・`Resized`・`ScaleFactorChanged` を `DesktopViewportController` の単一更新経路へ集約する。フレーム先頭コミット（`commit_pending_viewport_for_frame`）により連続リサイズ時の再レイアウトを 1 フレーム最大 1 回に制限し、未コミット中は古い描画位置への hit を遮断する。物理 px・OS 倍率・論理 dp を単一の `DesktopViewportSnapshot` から描画（`view_proj`）・ポインター逆変換（`physical_to_logical`）・クリップ・OS IME カーソル領域（`set_ime_cursor_area`・秘密欄除外）・静的 surface cache（実テクスチャ割当上限 `SURFACE_CACHE_MAX_EDGE = 4096`・クリーンフレームおよび HUD 更新のみのフレームで再ベイクゼロ）へ一貫共有し、非整数 DPI（125% / 150%）でも表示・IME・クリック位置を一致させる。最小化等による 0 サイズ時は描画・入力・IME・キャッシュを安全に休止する。**s-980:** 移行用固定板境界（`DesktopDashViewportMode::FixedCanvas`）・整数倍率 fit（`desktop_dash_screen_fit` 二重変換）・Desktop Dash からの固定 `UI_CANVAS_*` 参照を撤去し、単一可変寸法契約へ統一した | XR Dash 可変ビューポート（s-994）；Context Radial / 仮想キーボードの独立座標系 |
| `system_ui/dash/worlds/welcome.rs` · `system_ui/dash/{metrics,chrome/bars,chrome/hud}.rs` · `system_ui/{click/step1,text_input,focus}.rs` | **s-976:** 初回（接続履歴なし・未認証）の Step1 本文を Welcome 画面へ置き換え（`DashState::step1_shows_welcome`）、接続先（`FRICK public · frick-eldy.com`）を明示した単一の主操作「はじめる」（`WidgetId::WelcomeStart`）および Enter（`on_home_enter`）から既存の接続先適用経路（`OperatorKind::Official` → `Step2Auth`）へ一貫遷移させる。「別のサーバーに接続」（`WidgetId::WelcomeOtherServer`）で副画面の接続先一覧へ遷移し、「戻る」（`WidgetId::Step1Back`）時は遷移前スナップショット（`ConnectionDraft`）を復元して接続先設定を変更しない。履歴あり・認証復元済みユーザーには Welcome を挟まない。`welcome_layout_rects` により 640dp 未満は上下（上=庭・下=Welcome）、640dp 以上は左右（左=最大幅付き Welcome・右=庭）に庭の操作領域を確保し、Welcome 表示中は認証前に使えないタブ・マイク・音量・Safe Mode シールド・Settings 歯車・FPS/時計/音声メーター HUD・ステッパーを描画および hit・テキスト入力/IME から除外し、右上の言語・終了と各種警告表示を維持する | `OFFICIAL` バッジ・自動入室・Coming soon タブの追加；接続先一覧の段階表示・スクロール改善（s-977）；庭の 3D 描画とインタラクション（s-981・s-982） |
| `system_ui/dash/worlds/step1/{mod,layout,sections,view}.rs` · `system_ui/dash/state/{model,connection,scroll,shared_logic,shared_sync}.rs` · `system_ui/{click/step1,connection,pointer,focus,text_input}.rs` | **s-977:** Step1 接続先一覧を段階表示（プリセット → 履歴 → 折りたたみ式の直接入力 `OperatorCustomToggle` → 詳細 4 欄 `OperatorCustomAdvanced`）と連続スクロール（ホイール＋スクロールバー `Step1ScrollTrack` / `Step1ScrollThumb`）に対応させ、高さ不足で履歴を切り捨てず最大保存件数（`RECENT_PROFILE_STORE_CAP = 32`）までウィンドウ化 8 スロット（`step1_recent_slot_base`）で全件到達可能にする。直接入力を開くまで開発用アドレス（`127.0.0.1`）を主役にせず、折りたたみ中の入力・IME・Enter 誤送信を遮断。履歴行は長いホスト名を安全に省略しつつ Delete と Connect を物理的に分離（広幅 20dp 間隔・狭幅 2 段両端配置）して誤発火を防ぎ、削除後も接続遷移せずスクロール位置をクランプする。s-965 の運営不一致バナー／明示リセット・リモート平文確認・戻る操作での設定不変を維持し、未実装の連合（`OperatorFederation`）ストリップを Step1 主導線から外す。シェル幅は最大 960dp 中央揃えに抑え、狭幅（540dp 未満）では詳細 4 欄を 1×4 縦積みへ切り替える | 連合（Federation）の本実装；履歴の保存上限や接続先の信頼判定・平文警告契約の変更；接続ステータス・再試行の詳細化（s-993） |
| `system_ui/dash/home/{auth,account,affiliation}.rs` · `system_ui/dash/tos.rs` · `system_ui/text_input.rs` · `surface/desktop/{ime_flow,winit_handler/keyboard,app_frame/ownership_peers}.rs` | **s-978:** 未認証時のサインイン・新規登録画面から Guest / Friends の左ペイン空欄を除去し、中央揃え単一列フォーム（`auth.rs`：固定ヘッダー［運営名・接続先変更/戻る・Login/Register タブ・ステータス］＋スクロール可能ボディ［所属警告・1 列入力欄・Remember me・ToS 同意］＋固定フッター［確定ボタン］、ホイール＋スクロールバー `AuthScrollTrack` / `AuthScrollThumb`）へ刷新する。低い窓（960×540 等）でもフォーカス移動時の自動スクロール（`ensure_auth_focus_visible`）と固定フッターによりフォーカス欄・確定操作・所属警告が隠れず重ならない。Tab / Shift+Tab / Space / Enter により登録・ログイン・規約再同意（`tos.rs`）・失敗再試行・戻るをキーボード操作のみで完走でき、IME 変換中（`ime_preedit` 非空）の Enter / Backspace / Tab / Space および `Ime::Commit` 直後の Enter エコー（`take_ime_commit_enter_suppress`）で誤送信しない。ログアウト・所属不一致リセット・Step2 戻る・接続先切替および peer 同期（`shared_sync.rs`）で秘密欄（`home_password` / `home_password_confirm`）を即座に消去し、ログアウト後は Login タブ選択と Step1 接続先選択への戻り先（ステータス表示含む）を明示する | 認証プロトコル・トークン検証・Remember Me 保管契約の変更；UIX Phase B への全面移植（`alchemy-uix-plan.md` で管理） |
| `system_ui/dash/{metrics,chrome,settings,room,inventory,home,report,tos}.rs` · `system_ui/{scroll_input,click,pointer,rebuild}.rs` | **s-979:** Settings / Room / Inventory / Home（サインイン後・Create）・Exit・通報モーダル（`VoiceReport`）・ToS 再同意（`TosReconsent`）・入室モーダル（`SessionEnter`）に共通の可視領域（`page_body_rect` 最大幅 `1200dp` 中央揃え）・共通ページスクロール（`page_scroll` / `PageScrollTrack` / `PageScrollThumb`、`dash/state/page_scroll.rs`）・狭幅対応（`640dp` 未満での Settings 1 ペイン＋固定 `SettingsBack` 戻るヘッダ、Create 1 カラム縦積み、Room/Inventory/Report ボタン折り返し）を適用し、長いデバイス名・警告・最終項目および閉じる／戻る操作への到達を保証する。`click/mod.rs`・`scroll_input.rs` でモーダル表示中の背後クリックおよび背後スクロール漏洩を遮断（Report タブ解除・ToS の Settings/Exit 退避の既存契約は維持）し、HUD（時計・FPS・音声メーター）・トースト（`hud_toast.rs`）・IME フォーカス矩形が 480×800〜3440×1440 の同一論理ビューポート内に収まることをテストで固定する | 各タブへの新規機能追加；XR Dash 可変対応（s-994） |

---

## `bus/`（Zenoh 購読・送信）

```mermaid
flowchart LR
    mod["bus/mod.rs"]
    wire["wire.rs"]
    frame["frame/"]
    manifest["manifest.rs"]
    presence["presence.rs"]
    input["input.rs"]
    edit["edit.rs"]
    live["liveliness.rs"]

    mod --> wire & frame & manifest & presence & input & edit & live
    wire -->|"alchemy-protocol decode + AEAD"| proto["protocol"]
    manifest & presence -->|"trust gates"| trust["client/trust"]
    edit -->|"EditCommit + edit_log catchup<br/>op_chain_hash"| proto
    frame -->|"FrameDelta (FlatBuffers · s-899)<br/>Snapshot (Protobuf SceneSnapshot)"| proto
```

---

## `surface/`（Desktop / XR）

```mermaid
flowchart TB
    mod["surface/mod.rs"]
    desk["desktop/<br/>app_frame · winit_handler · grab_laser · gpu · run<br/>session_flow · inventory_flow · ime_flow · hotswitch_flow · tos_flow · job"]
    xr["xr/<br/>core/（frame · grab_scale · laser · ui_sync）<br/>backend · input · wgpu_* · loco"]
    emu["xr_emu/<br/>試験用エミュ"]
    hs["hotswitch.rs"]
    ime["ime_bridge.rs"]

    mod --> desk & xr & emu & hs & ime
    desk -->|"Join/Host フロー"| room["room / host_supervisor"]
    desk -->|"Dash 操作"| sysui["system_ui"]
```

---

## `system_ui/dash/`（空間メニュー）

```mermaid
flowchart LR
    dash["dash/mod.rs"]
    home["home"]
    worlds["worlds"]
    room["room"]
    inv["inventory"]
    settings["settings"]
    metrics["metrics"]
    chrome["chrome · state"]

    dash --> home & worlds & room & inv & settings & metrics & chrome
    worlds & room -->|"HTTPS"| servers["auth / world / assets"]
```

> **並走と引退方針（s-947）:** `system_ui`（`AdaptedLayout` 手書き描画）と `world_ui`（UIX `UixEngine`）は現状並走している。Context Radial（s-870）は UIX へ移行済みであり、Dash 全画面の UIX 化と `AdaptedLayout` 廃止（Phase B）の移行順・引退条件・目標レビュー期日は [`alchemy-uix-plan.md` §8](../../../roadmap/memo/alchemy-uix-plan.md#8-phase-b--system_uiadaptedlayout-uix-移行順と引退条件) を正本とする。

---

## 外部サーバとのモジュール対応

| app モジュール | 行き先 |
|:---|:---|
| `api/auth/{client,session,affiliation}.rs` / `api/refresh_vault.rs` | `auth-server`（`/api/v1/auth/me` 所属取得含む） |
| `api/assets_fetch.rs` / `inventory.rs` / `place_read.rs` | `assets-server` · `world-server` place_read |
| `api/world.rs` / `api/world_token.rs` / `room.rs` | `world-server` |
| `host_supervisor.rs` | 子 `host-server` |
| `bus/*` | Zenoh（`relay-server`）via `zenoh-connect` |
