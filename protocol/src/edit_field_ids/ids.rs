//! Edit-lane reject codes and `EditSetField` field IDs.

/// `EditCommit.reject_reason` codes (x00b2 / x00b3 / x00b7).
pub mod edit_reject {
    pub const NONE: u32 = 0;
    pub const AUTH: u32 = 1;
    pub const RATE: u32 = 2;
    pub const SIG: u32 = 3;
    pub const OP_UNSUPPORTED: u32 = 4;
    pub const OPS_COUNT: u32 = 5;
    pub const PAYLOAD: u32 = 6;
    pub const WORLD: u32 = 7;
    /// Optimistic lock failed (`expected_parent` / `expected_value_hash`).
    pub const STALE_PRECONDITION: u32 = 8;
    pub const NOT_FOUND: u32 = 9;
    pub const CYCLE: u32 = 10;
    /// Ready delivery / FrameBridge queue / tick-barrier apply failed
    /// (mirrors rolled back when applicable; tip unchanged).
    pub const APPLY: u32 = 11;
    /// Scene writer forbidden / active-host Save rejected by world (x00b7).
    pub const SAVE_FORBIDDEN: u32 = 12;
    /// Save packed CAS exhausted / revision conflict (x00b7).
    pub const SAVE_CONFLICT: u32 = 13;
    /// SoftLease held by another actor (x00e2 structural edit lock).
    pub const SOFT_LEASE: u32 = 14;
}

/// `EditSetField.field_id` (x00b3 / x00f2 / s-769). Value encodings are little-endian / UTF-8 as noted.
///
/// ## Field ID numbering bands (s-769)
///
/// - `1..=99` (`LEGACY_FROZEN_MIN..=LEGACY_FROZEN_MAX`): frozen legacy band for existing node fields
///   and the initial 8 component kinds (`discriminant 1..=8`). Do not allocate new IDs here.
/// - `k * 100 ..= k * 100 + 99` (`k >= 1`, `local_idx in 0..=99`): component-scoped band for all
///   new component fields (both new fields on existing kinds `k = 1..=8` and new kinds `k >= 9`).
///   Use [`component_field_id`] / [`is_in_component_band`] so `k == 0` is rejected fail-closed.
pub mod edit_field_id {
    /// Minimum ID in the frozen legacy `edit_field_id` band (`1..=99`, inclusive · s-769).
    pub const LEGACY_FROZEN_MIN: u32 = 1;
    /// Maximum ID in the frozen legacy `edit_field_id` band (`1..=99`, inclusive · s-769).
    pub const LEGACY_FROZEN_MAX: u32 = 99;
    /// Stride allocated to each `ComponentKind` discriminant `k >= 1` (`k * 100 ..= k * 100 + 99` · s-769).
    pub const COMPONENT_FIELD_STRIDE: u32 = 100;
    /// Maximum local field offset within a component band (`0..=99`, inclusive · s-769).
    pub const COMPONENT_FIELD_LOCAL_MAX: u32 = 99;

    /// True when `field_id` lies in the frozen legacy band (`1..=99`, inclusive · s-769).
    #[inline]
    pub const fn is_legacy_frozen(field_id: u32) -> bool {
        field_id >= LEGACY_FROZEN_MIN && field_id <= LEGACY_FROZEN_MAX
    }

    /// Compute a component-scoped `edit_field_id` for `kind_discriminant >= 1` and `local_idx <= 99` (s-769).
    ///
    /// Returns `None` fail-closed when `kind_discriminant == 0` (would collide with `1..=99`)
    /// or when `local_idx > COMPONENT_FIELD_LOCAL_MAX`.
    #[inline]
    pub const fn component_field_id(kind_discriminant: u16, local_idx: u32) -> Option<u32> {
        if kind_discriminant == 0 || local_idx > COMPONENT_FIELD_LOCAL_MAX {
            return None;
        }
        Some((kind_discriminant as u32) * COMPONENT_FIELD_STRIDE + local_idx)
    }

    /// True when `field_id` lies in the closed band `k * 100 ..= k * 100 + 99` for `k >= 1` (s-769).
    ///
    /// Always returns `false` for `kind_discriminant == 0`.
    #[inline]
    pub const fn is_in_component_band(kind_discriminant: u16, field_id: u32) -> bool {
        if kind_discriminant == 0 {
            return false;
        }
        let start = (kind_discriminant as u32) * COMPONENT_FIELD_STRIDE;
        field_id >= start && field_id <= start + COMPONENT_FIELD_LOCAL_MAX
    }

    /// `u32` LE flags (`SceneEntry.flags` / live mirror).
    pub const FLAGS: u32 = 1;
    /// 4×`f32` LE = RGBA.
    pub const COLOR_RGBA: u32 = 2;
    /// 64-char lowercase hex blake3 (UTF-8), same as `SceneEntry.blake3`.
    pub const BLAKE3: u32 = 3;
    /// World position X (`f64` LE) — Inspector scrub Commit (x00f2).
    pub const POS_X: u32 = 4;
    /// World position Y (`f64` LE).
    pub const POS_Y: u32 = 5;
    /// World position Z (`f64` LE).
    pub const POS_Z: u32 = 6;
    /// Cuboid collider / draw proxy half-extent in meters (`f32` LE, `> 0.0` = box; S12).
    /// Definition property mirrored in sparse `SceneStore` / `RoomSnapshot` (not live-editable
    /// via `EditSetField` until dynamic collider resize is implemented).
    pub const HALF_EXTENT: u32 = 7;
    /// Node display name (UTF-8, ≤ 64 bytes, no ASCII control characters; S13).
    pub const NODE_NAME: u32 = 8;
    /// Node active toggle (`u8`: `0` = inactive, `1` = active; default `true`; S13).
    pub const NODE_ACTIVE: u32 = 9;

    // --- Material component fields (R1-4; additive on EditSetField.field_id) ---
    /// Shader kind (`u32` LE: `0 = PBS`, `1 = Toon`).
    pub const MATERIAL_SHADER: u32 = 10;
    /// PBS metallic (`f32` LE, `0..=1`).
    pub const MATERIAL_METALLIC: u32 = 11;
    /// PBS roughness (`f32` LE, `0.04..=1`).
    pub const MATERIAL_ROUGHNESS: u32 = 12;
    /// Emissive radiance (`4×f32` LE, Linear RGB + unused `w`).
    pub const MATERIAL_EMISSIVE_RGBA: u32 = 13;
    /// Primitive node shape kind (`u32` LE: `0 = Empty`, `1 = Box`, `2 = Sphere`; S13).
    pub const PRIMITIVE_KIND: u32 = 14;

    // --- Light component fields (R1-4; additive on EditSetField.field_id) ---
    /// Light kind (`u32` LE: `0 = None`, `1 = Directional`, `2 = Point`, `3 = Spot`).
    pub const LIGHT_KIND: u32 = 20;
    /// Light color + intensity (`4×f32` LE: Linear RGB + intensity).
    pub const LIGHT_COLOR_RGBA: u32 = 21;
    /// Point/Spot light range in meters (`f32` LE, `> 0`).
    pub const LIGHT_RANGE: u32 = 22;
    /// Spot light cone cosines (`4×f32` LE: `[inner_cos, outer_cos, 0, 0]`).
    pub const LIGHT_SPOT_ANGLES: u32 = 23;

    // --- Dense Transform Rotation / Scale Commit fields (S4 · §9) ---
    /// World orientation quaternion (`4×f32` LE: `[qx, qy, qz, qw]`, unit length).
    pub const ROT_QUAT: u32 = 30;
    /// Scale X (`f32` LE, `0.01..=100.0`).
    pub const SCALE_X: u32 = 34;
    /// Scale Y (`f32` LE, `0.01..=100.0`).
    pub const SCALE_Y: u32 = 35;
    /// Scale Z (`f32` LE, `0.01..=100.0`).
    pub const SCALE_Z: u32 = 36;

    // --- Dual-AST Logic component fields (S15) ---
    /// Logic node kind (`u32` LE: `0 = Switch`, `1 = Timer`, `2 = Variable`, `3 = Branch`, `4 = Driver`).
    pub const LOGIC_KIND: u32 = 40;
    /// Source entity reference (`u32` LE EntityRef; `0` = self / unset).
    pub const LOGIC_SOURCE_ENTITY: u32 = 41;
    /// Source component reference (`u64` LE ComponentRef; `0` = unset).
    pub const LOGIC_SOURCE_COMPONENT: u32 = 42;
    /// Target entity reference (`u32` LE EntityRef; `0` = unset).
    pub const LOGIC_TARGET_ENTITY: u32 = 43;
    /// Target component reference (`u64` LE ComponentRef; `0` = unset).
    pub const LOGIC_TARGET_COMPONENT: u32 = 44;
    /// Target drive operation (`u32` LE: `0 = ToggleLight`, `1 = SetLightIntensity`, `2 = SetEmissive`, `3 = MoveDoorY`, `4 = RotateDoorYaw`, `5 = SetNodeActive`, `6 = ToggleVariable`).
    pub const LOGIC_TARGET_OP: u32 = 45;
    /// Branch compare operator (`u32` LE: `0 = Truthy`, `1 = Equal`, `2 = Greater`, `3 = Less`, `4 = Not`).
    pub const LOGIC_COMPARE_OP: u32 = 46;
    /// Primary parameter / initial state (`f32` LE, `-1000.0..=1000.0`; Switch 0/1, Timer period sec, Variable state).
    pub const LOGIC_VALUE_A: u32 = 47;
    /// Secondary parameter (`f32` LE, `-1000.0..=1000.0`; threshold / door offset m / yaw deg / intensity).
    pub const LOGIC_VALUE_B: u32 = 48;
    /// Monotonic trigger pulse counter (`u32` LE; incremented on interact / Fire button).
    pub const LOGIC_PULSE: u32 = 49;
    /// Optional subtree edit-scope owner subject (`UTF-8` string; empty = inherit parent · S22).
    pub const EDIT_SCOPE_OWNER_SUB: u32 = 50;

    // --- Procedural box / Resonite-like component fields (s-714 registry; projection = s-715) ---
    /// Grabbable scalable toggle (`u8` bool; default `true`).
    pub const GRABBABLE_SCALABLE: u32 = 60;
    /// BoxMesh local half-extent Size (`3×f32` LE meters, each `> 0`).
    pub const BOX_MESH_SIZE: u32 = 61;
    /// BoxMesh UV scale (`3×f32` LE, each `> 0`; default `[1,1,1]`).
    pub const BOX_MESH_UV_SCALE: u32 = 62;
    /// MeshRenderer mesh `ComponentRef` (`u64` LE; `0` = same-entity implicit resolve · s-715).
    pub const MESH_RENDERER_MESH: u32 = 63;
    /// MeshRenderer material `ComponentRef` (`u64` LE; `0` = same-entity implicit resolve · s-715).
    pub const MESH_RENDERER_MATERIAL: u32 = 64;
    /// BoxCollider local half-extent Size (`3×f32` LE meters, each `> 0`).
    pub const BOX_COLLIDER_SIZE: u32 = 65;

    // --- Material post-s-769 component band (ComponentKind = 1 → band 100..=199; s-1041 / s-1050) ---
    /// Material shader `ComponentRef` (`u64` LE; `0` = unset / fallback to `MATERIAL_SHADER`,
    /// accepts `ComponentRole::Shader` · s-1041).
    pub const MATERIAL_SHADER_REF: u32 = 100;
    /// Material typed dynamic shader parameter overrides (canonical binary pack `ADPM` v1,
    /// `<= 1024` B, empty = no overrides · s-1050).
    pub const MATERIAL_DYNAMIC_PARAMS: u32 = 101;

    // --- MeshRenderer post-s-769 component band (ComponentKind = 7 → band 700..=799; s-1103) ---
    /// MeshRenderer submesh material `ComponentRef` array (`N × u64` LE, `N <= MAX_MESH_MATERIAL_SLOTS`).
    pub const MESH_RENDERER_MATERIALS: u32 = 700;
    // --- BoxCollider post-s-769 component band (ComponentKind = 8 → band 800..=899; s-883) ---
    /// BoxCollider local center Offset (`3×f32` LE meters, each finite; default `[0, 0, 0]`).
    pub const BOX_COLLIDER_OFFSET: u32 = 800;

    // --- SphereMesh (ComponentKind = 9 → band 900..=999; s-772) ---
    /// SphereMesh radius (`f32` LE meters, finite `> 0`; default `0.5`).
    pub const SPHERE_MESH_RADIUS: u32 = 900;
    /// SphereMesh tessellation preset (`u32` LE enum: `0 = Low (12)`, `1 = Medium (24)`, `2 = High (36)`).
    pub const SPHERE_MESH_SEGMENTS: u32 = 901;

    // --- SphereCollider (ComponentKind = 10 → band 1000..=1099; s-772) ---
    /// SphereCollider radius (`f32` LE meters, finite `> 0`; default `0.5`).
    pub const SPHERE_COLLIDER_RADIUS: u32 = 1000;

    // --- UIX components (ComponentKind = 11..=16, 20..=22 → bands 1100..=1699, 2000..=2299; s-866) ---
    // Canvas (ComponentKind = 11 → band 1100..=1199)
    /// Canvas physical width in meters (`f32` LE, `0.05..=20.0`; default `1.0`).
    pub const UI_CANVAS_WIDTH_M: u32 = 1100;
    /// Canvas physical height in meters (`f32` LE, `0.05..=20.0`; default `0.6`).
    pub const UI_CANVAS_HEIGHT_M: u32 = 1101;
    /// Canvas virtual pixel width (`f32` LE, `64.0..=4096.0`; default `640.0`).
    pub const UI_CANVAS_RES_X: u32 = 1102;
    /// Canvas virtual pixel height (`f32` LE, `64.0..=4096.0`; default `384.0`).
    pub const UI_CANVAS_RES_Y: u32 = 1103;
    /// Canvas background RGBA (`4×f32` LE; default dark smoke).
    pub const UI_CANVAS_BG_COLOR: u32 = 1104;
    /// Canvas laser interaction toggle (`u8` bool; default `true`).
    pub const UI_CANVAS_INTERACTABLE: u32 = 1105;
    /// Canvas driven collider `ComponentRef` (`u64` LE; `0` = unset, `BoxCollider` only at projection · s-884).
    pub const UI_CANVAS_COLLIDER: u32 = 1106;

    // RectTransform (ComponentKind = 12 → band 1200..=1299)
    /// RectTransform normalized anchors `[min_x, min_y, max_x, max_y]` (`4×f32` LE in `0.0..=1.0`, `min <= max`).
    pub const UI_RECT_ANCHORS: u32 = 1200;
    /// RectTransform pixel offsets `[min_x, min_y, max_x, max_y]` (`4×f32` LE, `-10000.0..=10000.0`).
    pub const UI_RECT_OFFSETS: u32 = 1201;

    // VerticalLayout (ComponentKind = 13 → band 1300..=1399; 1300 retired on HorizontalLayout split · s-866)
    /// VerticalLayout child spacing in virtual px (`f32` LE, `0.0..=512.0`).
    pub const VERTICAL_LAYOUT_SPACING: u32 = 1301;
    /// VerticalLayout inner padding `[top, right, bottom, left]` in virtual px (`4×f32` LE, `0.0..=512.0`).
    pub const VERTICAL_LAYOUT_PADDING: u32 = 1302;
    /// VerticalLayout cross-axis align (`u32` LE enum: `0 = Start`, `1 = Center`, `2 = End`, `3 = Stretch`).
    pub const VERTICAL_LAYOUT_ALIGN: u32 = 1303;

    // Image (ComponentKind = 14 → band 1400..=1499)
    /// Image fill RGBA (`4×f32` LE).
    pub const UI_IMAGE_COLOR: u32 = 1400;
    /// Image border RGBA (`4×f32` LE).
    pub const UI_IMAGE_BORDER_COLOR: u32 = 1401;
    /// Image corner radius in virtual px (`f32` LE, `0.0..=256.0`).
    pub const UI_IMAGE_CORNER_RADIUS: u32 = 1402;
    /// Image border width in virtual px (`f32` LE, `0.0..=64.0`).
    pub const UI_IMAGE_BORDER_WIDTH: u32 = 1403;

    // Text (ComponentKind = 15 → band 1500..=1599)
    /// Text UTF-8 content (`<= MAX_UI_TEXT_BYTES`, no ASCII control characters).
    pub const UI_TEXT_CONTENT: u32 = 1500;
    /// Text foreground RGBA (`4×f32` LE).
    pub const UI_TEXT_COLOR: u32 = 1501;
    /// Text font size in virtual px (`f32` LE, `8.0..=160.0`).
    pub const UI_TEXT_SIZE: u32 = 1502;
    /// Text horizontal alignment (`u32` LE enum: `0 = Left`, `1 = Center`, `2 = Right`).
    pub const UI_TEXT_ALIGN: u32 = 1503;

    // Button (ComponentKind = 16 → band 1600..=1699)
    /// Button hover highlight RGBA (`4×f32` LE).
    pub const UI_BUTTON_HOVER_COLOR: u32 = 1600;
    /// Button press highlight RGBA (`4×f32` LE).
    pub const UI_BUTTON_PRESS_COLOR: u32 = 1601;
    /// Button monotonic trigger pulse counter (`u32` LE; incremented on laser click).
    pub const UI_BUTTON_PULSE: u32 = 1602;

    // --- RigidBody (ComponentKind = 17 → band 1700..=1799; s-787 / s-789) ---
    /// RigidBody motion type (`u32` LE enum: `0 = Dynamic`, `1 = Kinematic`, `2 = Static`; default `0`).
    pub const RIGID_BODY_MOTION_TYPE: u32 = 1700;
    /// RigidBody mass in kg (`f32` LE, finite `> 0`; default `1.0`).
    pub const RIGID_BODY_MASS: u32 = 1701;
    /// RigidBody per-body gravity multiplier (`f32` LE, finite in `[-10.0, 10.0]`; default `1.0`, `0.0` = zero-G, `< 0` = upward · s-789).
    pub const RIGID_BODY_GRAVITY_SCALE: u32 = 1702;
    /// RigidBody linear velocity damping (`f32` LE, finite in `[0.0, 1.0]` [1/s]; default `0.0` · s-789).
    pub const RIGID_BODY_LINEAR_DAMPING: u32 = 1703;

    // --- QuadMesh (ComponentKind = 18 → band 1800..=1899; s-812) ---
    /// QuadMesh full width along local X in meters (`f32` LE, finite `> 0`; default `1.0` · s-812).
    pub const QUAD_MESH_WIDTH: u32 = 1800;
    /// QuadMesh full depth along local Z in meters (`f32` LE, finite `> 0`; default `1.0` · s-812).
    pub const QUAD_MESH_DEPTH: u32 = 1801;

    // --- StaticMesh (ComponentKind = 19 → band 1900..=1999; s-814) ---
    /// StaticMesh federated Asset URI (`alch://[<authority>]/blob/<64-hex>` or `""` unset; UTF-8 ≤ `MAX_ASSET_URI_BYTES` · s-814).
    pub const STATIC_MESH_ASSET_URI: u32 = 1900;

    // --- HorizontalLayout (ComponentKind = 20 → band 2000..=2099; s-866) ---
    /// HorizontalLayout child spacing in virtual px (`f32` LE, `0.0..=512.0`).
    pub const HORIZONTAL_LAYOUT_SPACING: u32 = 2000;
    /// HorizontalLayout inner padding `[top, right, bottom, left]` in virtual px (`4×f32` LE, `0.0..=512.0`).
    pub const HORIZONTAL_LAYOUT_PADDING: u32 = 2001;
    /// HorizontalLayout cross-axis align (`u32` LE enum: `0 = Start`, `1 = Center`, `2 = End`, `3 = Stretch`).
    pub const HORIZONTAL_LAYOUT_ALIGN: u32 = 2002;

    // --- LayoutElement (ComponentKind = 21 → band 2100..=2199; s-866) ---
    /// LayoutElement minimum width in virtual px (`f32` LE, `-1.0..=4096.0`; `< 0` = unset).
    pub const LAYOUT_ELEMENT_MIN_WIDTH: u32 = 2100;
    /// LayoutElement minimum height in virtual px (`f32` LE, `-1.0..=4096.0`; `< 0` = unset).
    pub const LAYOUT_ELEMENT_MIN_HEIGHT: u32 = 2101;
    /// LayoutElement preferred width in virtual px (`f32` LE, `-1.0..=4096.0`; `< 0` = unset).
    pub const LAYOUT_ELEMENT_PREFERRED_WIDTH: u32 = 2102;
    /// LayoutElement preferred height in virtual px (`f32` LE, `-1.0..=4096.0`; `< 0` = unset).
    pub const LAYOUT_ELEMENT_PREFERRED_HEIGHT: u32 = 2103;
    /// LayoutElement flexible width weight (`f32` LE, `-1.0..=100.0`; `< 0` = unset).
    pub const LAYOUT_ELEMENT_FLEXIBLE_WIDTH: u32 = 2104;
    /// LayoutElement flexible height weight (`f32` LE, `-1.0..=100.0`; `< 0` = unset).
    pub const LAYOUT_ELEMENT_FLEXIBLE_HEIGHT: u32 = 2105;
    /// LayoutElement ignore parent layout flag (`u8` bool; default `false`).
    pub const LAYOUT_ELEMENT_IGNORE_LAYOUT: u32 = 2106;

    // --- Mask (ComponentKind = 22 → band 2200..=2299; s-866) ---
    /// Mask show-mask-graphic toggle (`u8` bool; default `true`).
    pub const MASK_SHOW_MASK_GRAPHIC: u32 = 2200;

    // --- Checkbox (ComponentKind = 23 → band 2300..=2399; s-868) ---
    /// Checkbox checked state (`u8` bool; default `false`).
    pub const CHECKBOX_CHECKED: u32 = 2300;
    /// Checkbox active check indicator RGBA (`4×f32` LE).
    pub const CHECKBOX_CHECK_COLOR: u32 = 2301;
    /// Checkbox hover highlight RGBA (`4×f32` LE).
    pub const CHECKBOX_HOVER_COLOR: u32 = 2302;

    // --- Slider (ComponentKind = 24 → band 2400..=2499; s-868) ---
    /// Slider current numeric value (`f32` LE, `-10000.0..=10000.0`; default `0.0`).
    pub const SLIDER_VALUE: u32 = 2400;
    /// Slider minimum bound (`f32` LE, `-10000.0..=10000.0`; default `0.0`).
    pub const SLIDER_MIN: u32 = 2401;
    /// Slider maximum bound (`f32` LE, `-10000.0..=10000.0`; default `1.0`).
    pub const SLIDER_MAX: u32 = 2402;
    /// Slider snap-to-integer toggle (`u8` bool; default `false`).
    pub const SLIDER_WHOLE_NUMBERS: u32 = 2403;
    /// Slider orientation (`u32` LE enum: `0 = Horizontal`, `1 = Vertical`; default `0`).
    pub const SLIDER_DIRECTION: u32 = 2404;
    /// Slider active fill bar RGBA (`4×f32` LE).
    pub const SLIDER_FILL_COLOR: u32 = 2405;
    /// Slider handle knob RGBA (`4×f32` LE).
    pub const SLIDER_HANDLE_COLOR: u32 = 2406;

    // --- ScrollRect (ComponentKind = 25 → band 2500..=2599; s-868) ---
    /// ScrollRect horizontal scrolling toggle (`u8` bool; default `false`).
    pub const SCROLL_RECT_HORIZONTAL: u32 = 2500;
    /// ScrollRect vertical scrolling toggle (`u8` bool; default `true`).
    pub const SCROLL_RECT_VERTICAL: u32 = 2501;
    /// ScrollRect virtual content width in px (`f32` LE, `0.0..=16384.0`; `0.0` = auto).
    pub const SCROLL_RECT_CONTENT_WIDTH: u32 = 2502;
    /// ScrollRect virtual content height in px (`f32` LE, `0.0..=16384.0`; `0.0` = auto).
    pub const SCROLL_RECT_CONTENT_HEIGHT: u32 = 2503;
    /// ScrollRect wheel/drag sensitivity multiplier (`f32` LE, `0.01..=100.0`; default `1.0`).
    pub const SCROLL_RECT_SENSITIVITY: u32 = 2504;

    // --- InteractionBlock (ComponentKind = 26 → band 2600..=2699; s-868) ---
    /// InteractionBlock ray-blocking toggle (`u8` bool; default `true`).
    pub const INTERACTION_BLOCK_BLOCKS_RAYS: u32 = 2600;
    /// InteractionBlock laser cursor hint (`u32` LE enum: `0 = Default`, `1 = Interaction`, `2 = Slider`).
    pub const INTERACTION_BLOCK_CURSOR_KIND: u32 = 2601;

    // --- OutlinedArc (ComponentKind = 27 → band 2700..=2799; s-869) ---
    /// OutlinedArc start angle in degrees (`f32` LE, `-360.0..=360.0`, visual Y-up `0° = +X`, `90° = +Y`; default `0.0`).
    pub const OUTLINED_ARC_START_ANGLE: u32 = 2700;
    /// OutlinedArc sweep angle in degrees (`f32` LE, `> 0.0` and `<= 360.0`; default `90.0`).
    pub const OUTLINED_ARC_SWEEP_ANGLE: u32 = 2701;
    /// OutlinedArc inner radius ratio relative to `min(w, h) * 0.5` (`f32` LE, `0.0..=1.0`, `< outer`; default `0.4`).
    pub const OUTLINED_ARC_INNER_RADIUS: u32 = 2702;
    /// OutlinedArc outer radius ratio relative to `min(w, h) * 0.5` (`f32` LE, `0.0..=1.0`, `> inner`; default `0.95`).
    pub const OUTLINED_ARC_OUTER_RADIUS: u32 = 2703;
    /// OutlinedArc fill RGBA (`4×f32` LE).
    pub const OUTLINED_ARC_FILL_COLOR: u32 = 2704;
    /// OutlinedArc outline border RGBA (`4×f32` LE).
    pub const OUTLINED_ARC_BORDER_COLOR: u32 = 2705;
    /// OutlinedArc outline border width in virtual px (`f32` LE, `0.0..=64.0`; default `1.5`).
    pub const OUTLINED_ARC_BORDER_WIDTH: u32 = 2706;

    // --- ArcLayout (ComponentKind = 28 → band 2800..=2899; s-869) ---
    /// ArcLayout starting angle in degrees (`f32` LE, `-360.0..=360.0`; default `90.0` = 12 o'clock).
    pub const ARC_LAYOUT_START_ANGLE: u32 = 2800;
    /// ArcLayout total arc span in degrees (`f32` LE, `> 0.0` and `<= 360.0`; default `360.0`).
    pub const ARC_LAYOUT_TOTAL_ARC: u32 = 2801;
    /// ArcLayout angular gap between adjacent sectors in degrees (`f32` LE, `0.0..=90.0`; default `4.0`).
    pub const ARC_LAYOUT_SEPARATION: u32 = 2802;
    /// ArcLayout sector inner radius ratio (`f32` LE, `0.0..=1.0`, `< outer`; default `0.38`).
    pub const ARC_LAYOUT_INNER_RADIUS: u32 = 2803;
    /// ArcLayout sector outer radius ratio (`f32` LE, `0.0..=1.0`, `> inner`; default `0.94`).
    pub const ARC_LAYOUT_OUTER_RADIUS: u32 = 2804;
    /// ArcLayout clockwise ordering toggle (`u8` bool: `true` = clockwise, `false` = CCW; default `true`).
    pub const ARC_LAYOUT_CLOCKWISE: u32 = 2805;
    /// ArcLayout label center radius ratio (`f32` LE, `0.0..=1.0`; `0.0` = auto midpoint of inner/outer).
    pub const ARC_LAYOUT_LABEL_RADIUS: u32 = 2806;

    // --- SceneInspector (ComponentKind = 29 → band 2900..=2999; s-886) ---
    /// SceneInspector hierarchy root entity reference (`u32` LE EntityRef; `0` = world root / unset).
    pub const SCENE_INSPECTOR_ROOT_ENTITY: u32 = 2900;
    /// SceneInspector selected entity reference (`u32` LE EntityRef; `0` = unset).
    pub const SCENE_INSPECTOR_SELECTED_ENTITY: u32 = 2901;

    // --- FormulaRoot (ComponentKind = 31 → band 3100..=3199; s-909) ---
    /// FormulaRoot unpacked spatial editor visibility toggle (`u8` bool; default `false` = Packed).
    pub const FORMULA_ROOT_UNPACKED: u32 = 3100;
    /// FormulaRoot evaluation enabled toggle (`u8` bool; default `true`).
    pub const FORMULA_ROOT_ENABLED: u32 = 3101;
    /// FormulaRoot schema version (`u32` LE; `1..=1`, default `1`; unknown versions fail closed).
    pub const FORMULA_ROOT_SCHEMA_VERSION: u32 = 3102;

    // --- FormulaNode (ComponentKind = 32 → band 3200..=3299; s-909) ---
    /// FormulaNode operation discriminant (`u32` LE enum).
    pub const FORMULA_NODE_OP: u32 = 3200;
    /// FormulaNode output value type discriminant (`u32` LE enum).
    pub const FORMULA_NODE_VALUE_TYPE: u32 = 3201;
    /// FormulaNode Dataflow input port A (`u64` LE ComponentRef; `0` = unset).
    pub const FORMULA_NODE_IN_A: u32 = 3202;
    /// FormulaNode Dataflow input port B (`u64` LE ComponentRef; `0` = unset).
    pub const FORMULA_NODE_IN_B: u32 = 3203;
    /// FormulaNode Dataflow input port C (`u64` LE ComponentRef; `0` = unset).
    pub const FORMULA_NODE_IN_C: u32 = 3204;
    /// FormulaNode Impulse input port (`u64` LE ComponentRef; `0` = unset).
    pub const FORMULA_NODE_IMPULSE_IN: u32 = 3205;
    /// FormulaNode watched source entity reference (`u32` LE EntityRef; `0` = unset).
    pub const FORMULA_NODE_SOURCE_ENTITY: u32 = 3206;
    /// FormulaNode external source component field ID (`u32` LE `0..=100_000`; `0` = node output).
    pub const FORMULA_NODE_SOURCE_FIELD_ID: u32 = 3207;
    /// FormulaNode target entity reference (`u32` LE EntityRef; `0` = unset).
    pub const FORMULA_NODE_TARGET_ENTITY: u32 = 3208;
    /// FormulaNode target component reference (`u64` LE ComponentRef; `0` = unset).
    pub const FORMULA_NODE_TARGET_COMPONENT: u32 = 3209;
    /// FormulaNode target component field ID (`u32` LE `0..=100_000`; `0` = unset).
    pub const FORMULA_NODE_TARGET_FIELD_ID: u32 = 3210;
    /// FormulaNode multi-component field channel selector (`u32` LE enum: `0=Whole, 1=X/R, 2=Y/G, 3=Z/B, 4=W/A`).
    pub const FORMULA_NODE_FIELD_CHANNEL: u32 = 3211;
    /// FormulaNode constant float payload (`4×f32` LE, finite).
    pub const FORMULA_NODE_CONST_F32X4: u32 = 3212;
    /// FormulaNode constant unsigned integer / enum / flag payload (`u32` LE).
    pub const FORMULA_NODE_CONST_U32: u32 = 3213;
    /// FormulaNode upstream Impulse output slot selector (`u32` LE `0..=1`: `0=Primary/True`, `1=Alt/False` · s-1057).
    pub const FORMULA_NODE_IMPULSE_IN_SLOT: u32 = 3214;

    // --- ConeMesh (ComponentKind = 33 → band 3300..=3399; s-926) ---
    /// ConeMesh base radius (`f32` LE meters, finite `> 0`; default `0.5`).
    pub const CONE_MESH_RADIUS: u32 = 3300;
    /// ConeMesh full height (`f32` LE meters, finite `> 0`; default `1.0`).
    pub const CONE_MESH_HEIGHT: u32 = 3301;
    /// ConeMesh tessellation preset (`u32` LE enum: `0 = Low (12)`, `1 = Medium (24)`, `2 = High (36)`).
    pub const CONE_MESH_SIDES: u32 = 3302;

    // --- ConeCollider (ComponentKind = 34 → band 3400..=3499; s-926) ---
    /// ConeCollider base radius (`f32` LE meters, finite `> 0`; default `0.5`).
    pub const CONE_COLLIDER_RADIUS: u32 = 3400;
    /// ConeCollider full height (`f32` LE meters, finite `> 0`; default `1.0`).
    pub const CONE_COLLIDER_HEIGHT: u32 = 3401;
    /// ConeCollider local center Offset (`3×f32` LE meters, each finite; default `[0, 0, 0]`).
    pub const CONE_COLLIDER_OFFSET: u32 = 3402;

    // --- ShaderRoot (ComponentKind = 36 → band 3600..=3699; s-1041) ---
    /// ShaderRoot pipeline mode (`u32` LE enum: `0 = PBS`, `1 = lilToon`, `2 = DualAST`; default `0` · s-1041).
    pub const SHADER_ROOT_MODE: u32 = 3600;
    /// ShaderRoot unpacked spatial editor visibility toggle (`u8` bool; default `false` = Packed · s-1041).
    pub const SHADER_ROOT_UNPACKED: u32 = 3601;
    /// ShaderRoot schema version (`u32` LE; `1..=1`, default `1`; unknown versions fail closed · s-1041).
    pub const SHADER_ROOT_SCHEMA_VERSION: u32 = 3602;

    // --- ShaderNode (ComponentKind = 37 → band 3700..=3799; s-1047) ---
    /// ShaderNode operation discriminant (`u32` LE enum).
    pub const SHADER_NODE_OP: u32 = 3700;
    /// ShaderNode output value type discriminant (`u32` LE enum).
    pub const SHADER_NODE_VALUE_TYPE: u32 = 3701;
    /// ShaderNode input port A (`u64` LE ComponentRef; `0` = unset).
    pub const SHADER_NODE_IN_A: u32 = 3702;
    /// ShaderNode input port B (`u64` LE ComponentRef; `0` = unset).
    pub const SHADER_NODE_IN_B: u32 = 3703;
    /// ShaderNode input port C (`u64` LE ComponentRef; `0` = unset).
    pub const SHADER_NODE_IN_C: u32 = 3704;
    /// ShaderNode input port D (`u64` LE ComponentRef; `0` = unset).
    pub const SHADER_NODE_IN_D: u32 = 3705;
    /// ShaderNode constant / parameter default payload (`4×f32` LE, finite).
    pub const SHADER_NODE_CONST_F32X4: u32 = 3706;
    /// ShaderNode parameter UI range `[min, max, step, flags]` (`4×f32` LE, finite, `min <= max`).
    pub const SHADER_NODE_PARAM_RANGE: u32 = 3707;
    /// ShaderNode auxiliary `u32` parameter (e.g. channel selector / blend mode).
    pub const SHADER_NODE_PARAM_U32: u32 = 3708;
    /// ShaderNode default `Texture2D` reference (`u64` LE ComponentRef, `ComponentRole::Texture`; `0` = unset).
    pub const SHADER_NODE_TEXTURE_REF: u32 = 3709;

    // --- Texture2D (ComponentKind = 38 → band 3800..=3899; s-1042) ---
    /// Texture2D federated Asset URI (`alch://[<authority>]/blob/<64-hex>` or `""` unset; UTF-8 ≤ `MAX_ASSET_URI_BYTES` · s-1042).
    pub const TEXTURE_2D_ASSET_URI: u32 = 3800;
    /// Texture2D color space (`u32` LE enum: `0 = sRGB`, `1 = Linear`; default `0` · s-1042).
    pub const TEXTURE_2D_COLOR_SPACE: u32 = 3801;
    /// Texture2D wrap mode (`u32` LE enum: `0 = Repeat`, `1 = Clamp`, `2 = Mirror`; default `0` · s-1042).
    pub const TEXTURE_2D_WRAP_MODE: u32 = 3802;
    /// Texture2D filter mode (`u32` LE enum: `0 = Linear`, `1 = Nearest`; default `0` · s-1042).
    pub const TEXTURE_2D_FILTER_MODE: u32 = 3803;

    // --- LilToonMaterial (ComponentKind = 39 → band 3900..=3999; s-1043 / s-1044 / s-1045 / s-1046) ---
    pub use super::super::lil_toon_ids::{
        LILTOON_ALPHA_CUTOFF, LILTOON_ALPHA_MASK_TEX, LILTOON_AMBIENT_STRENGTH, LILTOON_AS_UNLIT,
        LILTOON_BASE_COLOR, LILTOON_BASE_COLOR_TEX, LILTOON_CULL_MODE, LILTOON_EMISSION_TEX,
        LILTOON_EMISSIVE_RGBA, LILTOON_LIGHT_MAX_LIMIT, LILTOON_LIGHT_MIN_LIMIT,
        LILTOON_MAIN_UV_SCALE_OFFSET, LILTOON_MATCAP_BLEND_MODE, LILTOON_MATCAP_COLOR,
        LILTOON_MATCAP_MASK_STRENGTH, LILTOON_MATCAP_STRENGTH, LILTOON_MATCAP_TEX,
        LILTOON_NORMAL_SCALE, LILTOON_NORMAL_TEX, LILTOON_OUTLINE_BASE_COLOR_MIX,
        LILTOON_OUTLINE_COLOR, LILTOON_OUTLINE_DISTANCE_SCALE, LILTOON_OUTLINE_WIDTH,
        LILTOON_OUTLINE_WIDTH_MASK_TEX, LILTOON_RENDER_MODE, LILTOON_RIM_BLUR, LILTOON_RIM_BORDER,
        LILTOON_RIM_COLOR, LILTOON_RIM_DIR_MASK, LILTOON_RIM_POWER, LILTOON_RIM_SHADE_STRENGTH,
        LILTOON_RIM_STRENGTH, LILTOON_SHADER_REF, LILTOON_SHADOW_2ND_BLUR,
        LILTOON_SHADOW_2ND_BORDER, LILTOON_SHADOW_2ND_COLOR, LILTOON_SHADOW_2ND_STRENGTH,
        LILTOON_SHADOW_BLUR, LILTOON_SHADOW_BORDER, LILTOON_SHADOW_COLOR,
        LILTOON_SHADOW_MAIN_STRENGTH, LILTOON_SHADOW_MASK_TEX, LILTOON_SHADOW_STRENGTH,
        LILTOON_SPECULAR_BLUR, LILTOON_SPECULAR_BORDER, LILTOON_SPECULAR_COLOR,
        LILTOON_SPECULAR_METALLIC, LILTOON_SPECULAR_STRENGTH,
    };

    // --- NodeBrowser (ComponentKind = 41 → band 4100..=4199; s-1059) ---
    /// NodeBrowser active catalog domain (`u32` LE enum: `0 = Formula`, `1 = Shader`; default `0`).
    pub const NODE_BROWSER_DOMAIN: u32 = 4100;
    /// NodeBrowser current category path FNV-1a hash (`u32` LE; `0` = root).
    pub const NODE_BROWSER_CATEGORY_HASH: u32 = 4101;

    // --- TextField (ComponentKind = 42 → band 4200..=4299; s-1119) ---
    /// TextField UTF-8 text content (`bytes`, ≤ 1024 B, sanitized single-line).
    pub const TEXT_FIELD_TEXT: u32 = 4200;
    /// TextField UTF-8 placeholder shown when empty (`bytes`, ≤ 256 B).
    pub const TEXT_FIELD_PLACEHOLDER: u32 = 4201;
    /// TextField maximum character count ceiling (`u32` LE, `1..=1024`; default `256`).
    pub const TEXT_FIELD_MAX_CHARS: u32 = 4202;
    /// TextField password mask toggle (`u8` bool; `true` renders `*` per char and bypasses IME preedit).
    pub const TEXT_FIELD_IS_PASSWORD: u32 = 4203;
    /// TextField read-only toggle (`u8` bool; default `false`).
    pub const TEXT_FIELD_READ_ONLY: u32 = 4204;
    /// TextField text RGBA color (`4×f32` LE in `0.0..=1.0`).
    pub const TEXT_FIELD_TEXT_COLOR: u32 = 4205;
    /// TextField caret RGBA color (`4×f32` LE in `0.0..=1.0`).
    pub const TEXT_FIELD_CARET_COLOR: u32 = 4206;
    /// TextField selection highlight RGBA color (`4×f32` LE in `0.0..=1.0`).
    pub const TEXT_FIELD_SELECTION_COLOR: u32 = 4207;
    /// TextField font size in virtual pixels (`f32` LE, `8.0..=160.0`; default `18.0`).
    pub const TEXT_FIELD_FONT_SIZE: u32 = 4208;

    // --- ModalOverlay (ComponentKind = 43 → band 4300..=4399; s-1119) ---
    /// ModalOverlay active toggle (`u8` bool; when `true`, renders topmost and blocks background hits).
    pub const MODAL_OVERLAY_ACTIVE: u32 = 4300;
    /// ModalOverlay backdrop dim RGBA color (`4×f32` LE in `0.0..=1.0`).
    pub const MODAL_OVERLAY_DIM_COLOR: u32 = 4301;
    /// ModalOverlay backdrop click-to-close hint (`u8` bool; default `false`).
    pub const MODAL_OVERLAY_CLOSE_ON_BACKDROP: u32 = 4302;
    /// ModalOverlay stacking priority among concurrent active modals (`u32` LE, `0..=1000`; default `100`).
    pub const MODAL_OVERLAY_Z_ORDER: u32 = 4303;

    // --- GridLayout (ComponentKind = 44 → band 4400..=4499; s-1119) ---
    /// GridLayout cell dimensions and gaps `[cell_w, cell_h, spacing_x, spacing_y]` (`4×f32` LE).
    pub const GRID_LAYOUT_CELL_SIZE: u32 = 4400;
    /// GridLayout inner padding `[top, right, bottom, left]` (`4×f32` LE, `0.0..=512.0`).
    pub const GRID_LAYOUT_PADDING: u32 = 4401;
    /// GridLayout fixed column count (`u32` LE, `0..=64`; `0` = auto-fit from container width).
    pub const GRID_LAYOUT_COLUMNS: u32 = 4402;
    /// GridLayout cell alignment (`u32` LE enum: `0 = Start`, `1 = Center`, `2 = End`, `3 = Stretch`).
    pub const GRID_LAYOUT_ALIGN: u32 = 4403;

    // --- ContentSizeFitter (ComponentKind = 45 → band 4500..=4599; s-1119) ---
    /// ContentSizeFitter horizontal fit mode (`u32` LE enum: `0 = Unconstrained`, `1 = MinSize`, `2 = PreferredSize`).
    pub const CONTENT_SIZE_FITTER_HORIZONTAL: u32 = 4500;
    /// ContentSizeFitter vertical fit mode (`u32` LE enum: `0 = Unconstrained`, `1 = MinSize`, `2 = PreferredSize`).
    pub const CONTENT_SIZE_FITTER_VERTICAL: u32 = 4501;
}
