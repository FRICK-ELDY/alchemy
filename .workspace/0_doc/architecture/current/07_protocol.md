# L3 — `protocol/`

[← world-server](06_world_server.md) · [次: relay →](08_relay.md)

```
protocol/
├── proto/           # .proto SSoT（Protobuf）
├── fbs/             # .fbs SSoT（FlatBuffers: frame_delta.fbs · s-897）
├── fb/              # alchemy-protocol-fb（flatc 生成コード専用 Apache-2.0 隔離クレート · s-897）
├── src/             # alchemy-protocol + 補助モジュール（音声ワイヤ・FrameDelta・通報 intake を含む）
├── src/bin/         # Elixir Port 用 CLI
├── examples/
├── fuzz/ · fuzz-tools/
└── testdata/
```

---

## 誰が参照するか

`alchemy-protocol` をリンクする個別のクレートは [client workspace の依存グラフ](09_client_workspace.md#クレート依存グラフ)を参照。

Elixir はクレートをリンクせず、`blake3-hash` / `vcs-object` / `manifest-seal-hash` / `voice-report-intake` を `{:packet, 4}` の Port で呼ぶ（利用箇所: [assets](05_assets_server.md)・[world](06_world_server.md)）。

---

## `proto/` ↔ 実行時コンシューマ

```mermaid
flowchart LR
    subgraph protos["proto/"]
        rf["render_frame.proto<br/>SceneSnapshot · visual_overrides<br/>VisualOverridesState · GrabCorrect"]
        ie["input_events.proto"]
        sm["scene_manifest.proto"]
        pr["presence.proto"]
        ed["edit.proto<br/>12 EditOp · catchup · op_chain_hash"]
        ss["sim_state.proto<br/>dual_ast_states"]
        sc["scrub.proto"]
        au["audio.proto"]
    end

    host["host-server<br/>network_worker · sim · edit"]
    bus["client/app/bus/"]
    sim["shared-sim<br/>dual_ast · op_chain"]
    world["world-server<br/>canonical_manifest 等"]
    vbus["client/voice-bus · voice-clip"]
    appInt["client/app<br/>sync/intent_session · spatial_lens"]
    appRep["client/app<br/>voice/report · voice/report_api · room"]
    vprobe["client/voice-e2e-probe"]
    wmod["world-server<br/>moderation（通報 intake Port）"]

    rf --> host & bus
    ie --> host & bus
    sm --> host & bus & world & sim
    pr --> host & bus
    ed --> host & bus
    ss --> host & sim
    sc --> host & appInt
    au --> vbus & wmod & appRep
    au --> vprobe
```

現行 `PROTOCOL_PIN` は `alchemy-protocol/0.31.0-s1205`（詳細は [protocol.md](../protocol.md)）。**s-1205:** cell 本線の上書きと ack は `…/visual_overrides`、掴み補正は `…/grab_correct/{slot}`。`age_tier`・`content_rating` は **s-1125** で A 案（`auth-server` JWT ＋ `world-server` Room API の HTTP 専任、ピア間ワイヤ非搭載）を確定し、未接続のまま残っていた `zoning.proto` を廃止した（`PROTOCOL_PIN` 非バンプ；他ピアへ年齢帯を露出しない最小露出原則）。実行時は auth JWT の `age_tier`（`minor` / `adult`）と Room の `content_rating`（`all_ages` / `adult_social` / `nsfw`）を HTTP JSON 文字列としてやり取りし、client の UI フィルタ（`client/app/src/prefs/content_rating.rs`）および近接シールド強制（`alchemy-audio-core::shield::AgeTier`）はローカル JWT から自端末のみで評価する。`audio.proto` の `VoiceReportClip` は Zenoh ではなく **client → world の HTTP 本文**（通報）として使う。

---

## `src/` モジュール群（ワイヤ周辺）

```mermaid
flowchart TB
    lib["lib.rs<br/>PROTOCOL_PIN · prost re-export"]

    subgraph wire["ワイヤ補助"]
        aead["wire_aead"]
        crypto["wire_crypto"]
        limits["decode_limits"]
        gen["generation_gate"]
        edit["edit_field"]
        auri["asset_uri<br/>alch:// フェデレーション対応 URI（s-814）"]
        aw["audio_wire<br/>音声フレーム/チェックポイントの署名"]
        fd["frame_delta<br/>30Hz FlatBuffers デルタ + 外側署名（s-897）"]
    end

    subgraph httpish["HTTP / IPC 契約"]
        pop["http_pop"]
        ipc["host_ipc"]
        ctrl["control_plane"]
        cap["sim_capability"]
    end

    subgraph casish["CAS / VCS（pin 非バンプ）"]
        item["item_ref"]
        vcs["vcs_object · vcs_object_port"]
        sealJ["manifest_seal_json"]
        port["port_framing"]
        demo["demo_scene_vector"]
    end

    subgraph portish["Port 境界（world 専用）"]
        vri["voice_report_intake<br/>通報クリップの境界検査・digest"]
    end

    subgraph jwtish["JWT claim / WT control（pin 非バンプ）"]
        wt["wt_ticket<br/>WebTransport ticket claims<br/>+ testdata/wt_ticket/"]
        wtc["wt_control<br/>auth frame · close codes · P2 prefix · protocols"]
        wtl["wt_lease<br/>lease renew PoP · KIND_LEASE_RENEW<br/>+ testdata/wt_lease/"]
        st["space_transport<br/>D11 kind → carriage · Echo + narrow-join keys<br/>+ testdata/space_transport/"]
    end

    lib --> wire & httpish & casish & portish & jwtish
```

| フォルダ/ファイル | 役割 |
|:---|:---|
| `proto/` | ピア間スキーマ（pin 対象）。**s-1205:** `render_frame.proto` に `VisualOverridesState` / `GrabCorrect` を追加し、`PROTOCOL_PIN` を `0.31.0-s1205` へバンプ。**s-910:** `sim_state.proto` の `DualAstNodeState` に後方互換フィールド（`is_formula_node`・型付き `FormulaValue`・`prev_button_pulse`・`prev_grabbed`・`last_applied_formula_value`）を追加し、`decode_limits`（`check_sim_state` / `MAX_FORMULA_VALUE_TYPE = 6`）で未知 discriminant を fail-closed 拒否（pin 非バンプ）。**s-1057:** `DualAstNodeState` に後方互換 `repeated float pending_delay_sec = 32` を追加し、`decode_limits`（`MAX_PENDING_DELAYS_PER_NODE = 8`）で上限超過を fail-closed 拒否（pin 非バンプ）。**s-1112:** `DualAstNodeState` に後方互換 `bool prev_contact = 33`・`bool prev_gaze = 34` を追加し、`decode_limits::check_sim_state` で `!is_formula_node` 時の真値を fail-closed 拒否（pin 非バンプ） |
| `fbs/` + `fb/` + `frame_delta` + `testdata/frame_delta/` | **s-897 / s-899:** 30Hz `FrameDelta` 専用 FlatBuffers スキーマ（`EntityPose` 104B / `VisualOverride` 24B 固定長 `struct` 配列、`file_identifier "ALFD"`）・生成コード隔離クレート `alchemy-protocol-fb`（`Apache-2.0`、`protocol/src/lib.rs` の `#![forbid(unsafe_code)]` を維持）・ドメイン分離付き外側 Ed25519 署名エンベロープ（`[host_sig(64B) || "ALCHFD01" || fb_payload]`）・Verifier＋`decode_limits`＋有限値／非ゼロ quat 検査・ゼロアロケーション検証テスト（`frame_hot_path_alloc`）・`decode_frame_delta` fuzz ターゲット。**s-899** で 30Hz `…/frame*`（`AeadKind::Frame`；host `NET_HZ=30`・物理 `PHYSICS_HZ=60`）を一括切替し `PROTOCOL_PIN` を `0.30.0-s899` へバンプ（`…/snapshot` は Protobuf `RenderFrame` 維持）。**s-1205** で cell 本線向け `AeadKind::VisualOverrides` / `AeadKind::GrabCorrect` を追加し PIN を `0.31.0-s1205` へバンプ |
| `edit_field` / `edit_field_id` | SetField 値域・既知 `field_id`。**s-714:** procedural box 系（`GRABBABLE_SCALABLE` / `BOX_MESH_*` / `MESH_RENDERER_*` / `BOX_COLLIDER_SIZE`）と `encode_f32x3` を追加（pin 非バンプ・未知 id は fail-closed）。**s-769:** 番号帯規約を導入（`1..=99` は既存互換凍結、新規コンポーネントフィールドは `k >= 1`・`local_idx in 0..=99` の `k * 100 + local_idx`；`is_legacy_frozen` / `component_field_id` / `is_in_component_band` で `k == 0` を fail-closed 拒否）。**s-772:** `SphereMesh`（`k = 9` → `SPHERE_MESH_RADIUS = 900` / `SPHERE_MESH_SEGMENTS = 901`）および `SphereCollider`（`k = 10` → `SPHERE_COLLIDER_RADIUS = 1000`）を新帯域へ初登録し、`is_procedural_sphere_field_id` 経由で `known_field_id` に追加（pin 非バンプ）。**s-773:** 凍結帯域の旧形状・旧 Grab 互換定数（`HALF_EXTENT` / `PRIMITIVE_KIND` / `SCENE_FLAG_GRABBABLE`）はワイヤ互換凍結としてプロトコル上に維持し、実行時参照は `alchemy_shared_sim::legacy_compat` へ完全隔離（`FLAGS` 上の `SCENE_FLAG_LOCKED` は現行 ACL 正本として維持）。**World UI Phase 1 / s-866 / s-868:** `Canvas`〜`Button`（`k = 11..=16` → `1100..=1699`；旧 `UI_LAYOUT_DIRECTION = 1300` は `HorizontalLayout` 分離に伴い廃止し `VerticalLayout` を `VERTICAL_LAYOUT_SPACING/PADDING/ALIGN = 1301..=1303` へ改名）、`HorizontalLayout`（`k = 20` → `2000..=2002`）、`LayoutElement`（`k = 21` → `2100..=2106`）、`Mask`（`k = 22` → `2200`）、**s-868（UIX Wave 3）:** `Checkbox`（`k = 23` → `2300..=2302`）、`Slider`（`k = 24` → `2400..=2406`）、`ScrollRect`（`k = 25` → `2500..=2504`）、`InteractionBlock`（`k = 26` → `2600..=2601`）、**s-869（UIX Wave 4）:** `OutlinedArc`（`k = 27` → `2700..=2706`）、`ArcLayout`（`k = 28` → `2800..=2806`）および `encode_ui_text` / `decode_ui_text`（`MAX_UI_TEXT_BYTES = 256`、UTF-8・制御文字拒否）を `is_ui_field_id` 経由で `known_field_id` に追加（pin 非バンプ）。**s-787 / s-789:** `RigidBody`（`k = 17` → `RIGID_BODY_MOTION_TYPE = 1700` / `RIGID_BODY_MASS = 1701` / `RIGID_BODY_GRAVITY_SCALE = 1702`［`f32` LE、`[-10.0, 10.0]`、既定 `1.0`］/ `RIGID_BODY_LINEAR_DAMPING = 1703`［`f32` LE、`[0.0, 1.0]`、既定 `0.0`］）を `is_rigid_body_field_id` 経由で `known_field_id` に追加（pin 非バンプ）。**s-812:** `QuadMesh`（`k = 18` → `QUAD_MESH_WIDTH = 1800` / `QUAD_MESH_DEPTH = 1801`）を追加。**s-814:** `StaticMesh`（`k = 19` → `STATIC_MESH_ASSET_URI = 1900`）を `is_static_mesh_field_id` 経由で `known_field_id` に追加（pin 非バンプ）。**s-883:** `BoxCollider`（`k = 8` → `BOX_COLLIDER_OFFSET = 800`、`3×f32` LE メートル・各成分有限・既定 `[0, 0, 0]`）を `is_procedural_box_field_id` 経由で `known_field_id` に追加（pin 非バンプ）。**s-884:** `Canvas`（`k = 11` → `UI_CANVAS_COLLIDER = 1106`、`u64` LE `ComponentRef`・`0`＝未設定・投影時に `BoxCollider` のみ駆動）を `is_ui_field_id` 経由で `known_field_id` に追加（pin 非バンプ）。**s-886:** `SceneInspector`（`k = 29` → 帯域 `2900..=2999`: `SCENE_INSPECTOR_ROOT_ENTITY = 2900` / `SCENE_INSPECTOR_SELECTED_ENTITY = 2901`、いずれも `u32` LE `EntityRef`・`0`＝未設定）を `is_ui_field_id` 経由で `known_field_id` に追加し、コンパイル時バンド検証（`band_checks.rs`）と未割当オフセット fail-closed 拒否を固定（pin 非バンプ）。**s-909:** `FormulaRoot`（`k = 31` → 帯域 `3100..=3199`: `FORMULA_ROOT_UNPACKED = 3100` / `FORMULA_ROOT_ENABLED = 3101` / `FORMULA_ROOT_SCHEMA_VERSION = 3102`）および `FormulaNode`（`k = 32` → 帯域 `3200..=3299`: `3200..=3213` の 14 フィールド：`OP` / `VALUE_TYPE` / `IN_A..C` / `IMPULSE_IN` / `SOURCE_ENTITY` / `SOURCE_FIELD_ID` / `TARGET_ENTITY` / `TARGET_COMPONENT` / `TARGET_FIELD_ID` / `FIELD_CHANNEL` / `CONST_F32X4` / `CONST_U32`）を `is_formula_field_id` 経由で `known_field_id` に追加し、`band_checks.rs` コンパイル時検証と未割当オフセット fail-closed 拒否を固定（pin 非バンプ）。**s-1057:** `FormulaNode` 帯域へ `FORMULA_NODE_IMPULSE_IN_SLOT = 3214`（`0=Primary/True`, `1=Alt/False`）を追加し（計 15 フィールド）、`band_checks.rs` と `is_formula_field_id` に登録（pin 非バンプ）。**s-926:** `ConeMesh`（`k = 33` → 帯域 `3300..=3399`: `CONE_MESH_RADIUS = 3300` / `CONE_MESH_HEIGHT = 3301` / `CONE_MESH_SIDES = 3302`）および `ConeCollider`（`k = 34` → 帯域 `3400..=3499`: `CONE_COLLIDER_RADIUS = 3400` / `CONE_COLLIDER_HEIGHT = 3401` / `CONE_COLLIDER_OFFSET = 3402`）を `is_procedural_cone_field_id` 経由で `known_field_id` に追加し、`band_checks.rs` コンパイル時検証と未割当オフセット fail-closed 拒否を固定（pin 非バンプ）。**s-1041:** `Material` 帯域へ `MATERIAL_SHADER_REF = 100`（`k = 1`、`u64` LE `ComponentRef`、`0`＝未設定／既存 `MATERIAL_SHADER` へフォールバック、`ComponentRole::Shader` のみ受理）を `is_material_or_light_field_id` 経由で追加し、`ShaderRoot`（`k = 36` → 帯域 `3600..=3699`: `SHADER_ROOT_MODE = 3600`［`shader_mode::{PBS=0, LIL_TOON=1, DUAL_AST=2}`］/ `SHADER_ROOT_UNPACKED = 3601`［`u8` bool］/ `SHADER_ROOT_SCHEMA_VERSION = 3602`［`u32` LE `1..=1`］）を `is_shader_root_field_id` 経由で `known_field_id` に追加、`band_checks.rs` コンパイル時検証と未割当オフセット・不正 Enum 値の fail-closed 検証を固定（pin 非バンプ）。**s-1050:** `Material` 帯域へ `MATERIAL_DYNAMIC_PARAMS = 101`（`k = 1, local_idx = 1`、正規化バイナリパック `ADPM` v1、`MAX_MATERIAL_DYNAMIC_PARAMS_BYTES = 1024`・`MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES = 40`、空＝オーバーライドなし、名前厳密昇順・重複/非有限値/余剰バイトを `is_valid_material_dynamic_params_bytes` で fail-closed 拒否）を `is_material_or_light_field_id` / `band_checks.rs` へ追加（pin 非バンプ）。**s-1047:** `ShaderNode`（`k = 37` → 帯域 `3700..=3799`: `SHADER_NODE_OP = 3700` / `SHADER_NODE_VALUE_TYPE = 3701` / `SHADER_NODE_IN_A..D = 3702..=3705` / `SHADER_NODE_CONST_F32X4 = 3706` / `SHADER_NODE_PARAM_RANGE = 3707` / `SHADER_NODE_PARAM_U32 = 3708` / `SHADER_NODE_TEXTURE_REF = 3709` の 10 フィールド）を `is_shader_node_field_id` 経由で `known_field_id` に追加し、`band_checks.rs` コンパイル時検証と未割当オフセット（`3710..=3799`）の fail-closed 検証を固定（pin 非バンプ）。**s-1042:** `Texture2D`（`k = 38` → 帯域 `3800..=3899`: `TEXTURE_2D_ASSET_URI = 3800` / `TEXTURE_2D_COLOR_SPACE = 3801`［`texture_color_space::{SRGB=0, LINEAR=1}`］/ `TEXTURE_2D_WRAP_MODE = 3802`［`texture_wrap_mode::{REPEAT=0, CLAMP=1, MIRROR=2}`］/ `TEXTURE_2D_FILTER_MODE = 3803`［`texture_filter_mode::{LINEAR=0, NEAREST=1}`］）を `is_texture_2d_field_id` 経由で `known_field_id` に追加し、`band_checks.rs` コンパイル時検証と URI・Enum・未割当オフセットの fail-closed 検証を固定（pin 非バンプ）。**s-1043 / s-1044 / s-1045 / s-1046:** `LilToonMaterial`（`k = 39` → 帯域 `3900..=3999`、基本核 `3900..=3915`: `LILTOON_BASE_COLOR = 3900` / `LILTOON_SHADER_REF = 3901` / 1影 `LILTOON_SHADOW_{COLOR,STRENGTH,BORDER,BLUR} = 3902..=3905` / 2影 `LILTOON_SHADOW_2ND_{COLOR,STRENGTH,BORDER,BLUR} = 3906..=3909` / 光源制御 `LILTOON_{AS_UNLIT,AMBIENT_STRENGTH,LIGHT_MIN_LIMIT,LIGHT_MAX_LIMIT,SHADOW_MAIN_STRENGTH} = 3910..=3914` / `LILTOON_EMISSIVE_RGBA = 3915`；**s-1044** テクスチャスロット・法線/UV `3916..=3922`: `LILTOON_{BASE_COLOR,NORMAL,SHADOW_MASK,EMISSION,ALPHA_MASK}_TEX = 3916..=3920`［`u64` LE `ComponentRef`］/ `LILTOON_NORMAL_SCALE = 3921`［`f32` LE `[0.0, 2.0]`］/ `LILTOON_MAIN_UV_SCALE_OFFSET = 3922`［`4×f32` LE `[-1000.0, 1000.0]`］；**s-1045** リム・MatCap・光沢 `3923..=3939`: `LILTOON_RIM_{COLOR,STRENGTH,POWER,BORDER,BLUR,DIR_MASK,SHADE_STRENGTH} = 3923..=3929` / `LILTOON_MATCAP_{TEX,COLOR,STRENGTH,BLEND_MODE,MASK_STRENGTH} = 3930..=3934`［`matcap_blend_mode::{ADD=0, MULTIPLY=1, SCREEN=2}`］/ `LILTOON_SPECULAR_{COLOR,STRENGTH,BORDER,BLUR,METALLIC} = 3935..=3939`；**s-1046** 透過モード・カリング・アウトライン拡張 `3940..=3947`: `LILTOON_RENDER_MODE = 3940`［`liltoon_render_mode::{OPAQUE=0, CUTOUT=1, TRANSPARENT=2}`］/ `LILTOON_CULL_MODE = 3941`［`liltoon_cull_mode::{BACK=0, FRONT=1, OFF=2}`］/ `LILTOON_ALPHA_CUTOFF = 3942` / `LILTOON_OUTLINE_{COLOR,WIDTH,DISTANCE_SCALE,BASE_COLOR_MIX,WIDTH_MASK_TEX} = 3943..=3947`）を `is_lil_toon_field_id` 経由で `known_field_id` に追加し、`lil_toon_band_checks.rs` コンパイル時検証と未割当オフセット（`3948..=3999`）・未知 Enum 値の fail-closed 検証を固定（pin 非バンプ）。**s-1058:** `FluxTool`（`k = 40` → 帯域 `4000..=4099` 予約；マーカー専用のため新規 `edit_field_id` 定数は追加せず、`edit_field/tests.rs` で全 `4000..=4099` が `known_field_id` にて fail-closed 拒否されることを固定、pin 非バンプ）。**s-1059:** `NodeBrowser`（`k = 41` → 帯域 `4100..=4199`: `NODE_BROWSER_DOMAIN = 4100`［`node_browser_domain::{FORMULA=0, SHADER=1}`］/ `NODE_BROWSER_CATEGORY_HASH = 4101`［`u32` LE FNV-1a、ルート=`0`］）を `is_ui_field_id` 経由で `known_field_id` に追加し、`band_checks.rs` コンパイル時検証と未割当オフセット・不正ドメイン値の fail-closed 検証を固定（pin 非バンプ）。**s-1103:** `MeshRenderer` 新帯域（`k = 7` → `700..=799`）へ `MESH_RENDERER_MATERIALS = 700`（`u64` LE `ComponentRef` 配列、`MAX_MESH_MATERIAL_SLOTS = 16`、`MAX_MESH_MATERIAL_SLOTS_BYTES = 128`、空配列許可、8B 非倍数／上限超過は `is_valid_mesh_material_slots_bytes` / `encode_component_ref_list` / `decode_component_ref_list` で fail-closed 拒否）を `is_procedural_box_field_id` 経由で `known_field_id` に追加し、`band_checks.rs` コンパイル時検証と未割当 `701..=799` の fail-closed 拒否を固定（pin 非バンプ・凍結帯域 `MESH_RENDERER_MATERIAL = 64` 維持）。**s-1119（UIX Phase B）:** `edit_field_ids/ui_phase_b_ids.rs` へ `TextField`（`k = 42` → `4200..=4208`: `TEXT` / `PLACEHOLDER` / `MAX_CHARS` / `IS_PASSWORD` / `READ_ONLY` / `TEXT_COLOR` / `CARET_COLOR` / `SELECTION_COLOR` / `FONT_SIZE`）、`ModalOverlay`（`k = 43` → `4300..=4303`: `ACTIVE` / `DIM_COLOR` / `CLOSE_ON_BACKDROP` / `Z_ORDER`）、`GridLayout`（`k = 44` → `4400..=4403`: `CELL_SIZE` / `PADDING` / `COLUMNS` / `ALIGN`）、`ContentSizeFitter`（`k = 45` → `4500..=4501`: `HORIZONTAL` / `VERTICAL`）の計 19 フィールドを `is_ui_field_id` 経由で `known_field_id` に追加し、`ui_phase_b_band_checks.rs` コンパイル時検証と未割当オフセットの fail-closed 拒否を固定（pin 非バンプ）。**s-1148（Avatar 基盤）:** `edit_field_ids/avatar_ids.rs` と `edit_field/avatar.rs` へ `AvatarRoot`（`k = 46` → `4600..=4699`: `AVATAR_ASSET_URI = 4600`［`alch://` URI］/ `AVATAR_OWNER_SUB = 4601`［UTF-8 ≤128B・制御文字／前後空白禁止］/ `AVATAR_EYE_HEIGHT_M = 4602`［`f32` LE `[0.2, 3.5]`・既定 `1.6`］/ `AVATAR_SCHEMA_VERSION = 4603`［`u32` LE `1..=1`］）および揮発 `AvatarWearer`（`k = 47` → `4700..=4799`: `AVATAR_WEARER_ASSET_URI = 4700`［`alch://` URI］/ `AVATAR_WEARER_SOURCE_NODE = 4701`［`u32` LE `EntityRef`・`0`＝インベントリ直接着用］）の計 6 フィールドを `is_avatar_field_id` 経由で `known_field_id` に追加し、`avatar_band_checks.rs` コンパイル時検証と未割当オフセット（`4604..=4699` / `4702..=4799`）の fail-closed 拒否を固定（pin 非バンプ）。**PlanarMirror Phase 1:** `PlanarMirror`（`k = 48` → `4800..=4899`: `PLANAR_MIRROR_MAX_DISTANCE = 4800`［`f32` LE `[0.5, 100.0]`・既定 `10.0`］/ `PLANAR_MIRROR_RESOLUTION_SCALE = 4801`［`f32` LE `[0.125, 1.0]`・既定 `0.5`］/ `PLANAR_MIRROR_LAYER_MODE = 4802`［`u32` LE・`0 = AvatarsOnly` のみ受理］）を `is_planar_mirror_field_id` 経由で `known_field_id` に追加し、`band_checks.rs` コンパイル時検証と未割当オフセット（`4803..=4899`）の fail-closed 拒否を固定（pin 非バンプ） |
| `asset_uri` + `testdata/asset_uri_vectors.json` | **s-814:** フェデレーション対応統一 Asset URI（`alch:///blob/<64-hex>` / `alch://<authority>/blob/<64-hex>` / 空文字；`MAX_ASSET_URI_BYTES = 256`）の構文検証・正規化・エンコード/デコード（pin 非バンプ）。私的/予約 TLD（`local` / `localhost` / `internal` 等）・IP リテラル・ポート・query/fragment・制御文字・`/vcs/` 予約経路を fail-closed 拒否。Rust と Elixir（`World.AssetUri`）が同一 JSON ベクタを照合 |
| `wire_aead` / `wire_crypto` | Room-key AEAD・Intent/Frame 署名。**s-1205:** `VisualOverridesState` / `GrabCorrect` の host 署名 |
| `audio_wire` | 音声の署名正規バイト（ドメイン接頭辞 `alchemy/audio/v1`）・チェックポイント digest・ゼロアロケーション受信経路 |
| `voice_report_intake` + `bin/voice_report_intake` | 通報 `VoiceReportClip` の上限検査・正規バイト列と digest の生成（署名検証と帰属は world 側） |
| `wt_ticket` + `testdata/wt_ticket/` | WebTransport ticket claim 契約（x0155・pin 非バンプ）。署名／JWKS は world；Gateway / relay-agent は同一ベクタを参照（コピー禁止） |
| `wt_control` | WT Gateway 制御フレーム・close code（含 `lease_denied`）・`protocols`・P2 `allowed_prefix`（x0156 / x015c / x015d・pin 非バンプ） |
| `wt_lease` + `testdata/wt_lease/` | リース更新 PoP（`alchemy/wt-lease/v1|…`）・`KIND_LEASE_RENEW` / `_ACK`・`ClaimTimeMode::WithinRenewable` と連携（x015d・pin 非バンプ） |
| `space_transport` + `testdata/space_transport/`（`vectors.json`） | D11 kind→carriage・Echo・狭い join キー（`input` / `frame` / `snapshot` / `manifest`）と共有ベクタ。s-692 の制御 Stream は `KIND_JOIN_READY`（Relay 接続・購読後の空 ACK）、`KIND_MANIFEST_QUERY`（同 kind の応答）、`KIND_INPUT_BIND`（Room Token を含む AEAD 入力）。連続 `KIND_INPUT` は Datagram のまま。Frame は MTU に応じて Datagram / uni Stream。ヘッダは `u16 BE kind` + `u32 BE len`（6 B）。Gateway / `client-core` / `web-guest` 間の共通契約で、ブラウザの対応 kind も共有ベクタに照合する |
| `host_ipc` | 親 client ↔ host-server IPC（行形式・OsRng トークン・supervised `BOOTSTRAP`/`READY`。standalone は従来の loopback TCP ヘルパも残す。pin 非バンプ） |
| `sim_capability` | ロール→能力ビット表（`INTENT_*` / `HTTP_*`）および **s-887:** 共有インスペクター／編集レーン共通の単一権限ゲート境界（`EDIT_SCENE = 1 << 16` / `OPERATE_INSPECTOR = 1 << 17`、`RoomEditContext`・`EditAuthTier`・`resolve_edit_auth_tier`・`edit_caps_for_context`・`can_edit_scene`・`can_operate_inspector`；既存の `caps_for_role("guest" | "host")` 既定割り当ては不変、空 `sub`・未知ロール・未一致 host/owner は fail-closed、pin 非バンプ） |
| `vcs_object*` | Spatial VCS CBOR（content-addressed） |
| `src/bin/` | Elixir Port エントリ |
