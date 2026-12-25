//! Known `EditSetField.field_id` classification predicates (fail-closed wire gate).

use crate::edit_field_id;

/// True when `field_id` is a Material or Light sparse property (R1-4).
#[inline]
pub fn is_material_or_light_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::MATERIAL_SHADER
            | edit_field_id::MATERIAL_METALLIC
            | edit_field_id::MATERIAL_ROUGHNESS
            | edit_field_id::MATERIAL_EMISSIVE_RGBA
            | edit_field_id::MATERIAL_SHADER_REF
            | edit_field_id::MATERIAL_DYNAMIC_PARAMS
            | edit_field_id::LIGHT_KIND
            | edit_field_id::LIGHT_COLOR_RGBA
            | edit_field_id::LIGHT_RANGE
            | edit_field_id::LIGHT_SPOT_ANGLES
    )
}

/// True when `field_id` is a Dual-AST Logic sparse property (S15).
#[inline]
pub fn is_logic_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::LOGIC_KIND
            | edit_field_id::LOGIC_SOURCE_ENTITY
            | edit_field_id::LOGIC_SOURCE_COMPONENT
            | edit_field_id::LOGIC_TARGET_ENTITY
            | edit_field_id::LOGIC_TARGET_COMPONENT
            | edit_field_id::LOGIC_TARGET_OP
            | edit_field_id::LOGIC_COMPARE_OP
            | edit_field_id::LOGIC_VALUE_A
            | edit_field_id::LOGIC_VALUE_B
            | edit_field_id::LOGIC_PULSE
    )
}

/// True when `field_id` is a procedural-box / Resonite-like sparse property (s-714 / s-883).
#[inline]
pub fn is_procedural_box_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::GRABBABLE_SCALABLE
            | edit_field_id::BOX_MESH_SIZE
            | edit_field_id::BOX_MESH_UV_SCALE
            | edit_field_id::MESH_RENDERER_MESH
            | edit_field_id::MESH_RENDERER_MATERIAL
            | edit_field_id::MESH_RENDERER_MATERIALS
            | edit_field_id::BOX_COLLIDER_SIZE
            | edit_field_id::BOX_COLLIDER_OFFSET
    )
}

/// True when `field_id` is a procedural-sphere component property (`SphereMesh` / `SphereCollider` · s-772).
#[inline]
pub fn is_procedural_sphere_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::SPHERE_MESH_RADIUS
            | edit_field_id::SPHERE_MESH_SEGMENTS
            | edit_field_id::SPHERE_COLLIDER_RADIUS
    )
}

/// True when `field_id` is a UIX component property (`Canvas`..`Button` `1100..=1699`,
/// `HorizontalLayout`/`LayoutElement`/`Mask` `2000..=2299`,
/// `Checkbox`/`Slider`/`ScrollRect`/`InteractionBlock` `2300..=2699`,
/// `OutlinedArc`/`ArcLayout` `2700..=2899`, `SceneInspector` `2900..=2999` · s-866 / s-868 / s-869 / s-886).
#[inline]
pub fn is_ui_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::UI_CANVAS_WIDTH_M
            | edit_field_id::UI_CANVAS_HEIGHT_M
            | edit_field_id::UI_CANVAS_RES_X
            | edit_field_id::UI_CANVAS_RES_Y
            | edit_field_id::UI_CANVAS_BG_COLOR
            | edit_field_id::UI_CANVAS_INTERACTABLE
            | edit_field_id::UI_CANVAS_COLLIDER
            | edit_field_id::UI_RECT_ANCHORS
            | edit_field_id::UI_RECT_OFFSETS
            | edit_field_id::VERTICAL_LAYOUT_SPACING
            | edit_field_id::VERTICAL_LAYOUT_PADDING
            | edit_field_id::VERTICAL_LAYOUT_ALIGN
            | edit_field_id::UI_IMAGE_COLOR
            | edit_field_id::UI_IMAGE_BORDER_COLOR
            | edit_field_id::UI_IMAGE_CORNER_RADIUS
            | edit_field_id::UI_IMAGE_BORDER_WIDTH
            | edit_field_id::UI_TEXT_CONTENT
            | edit_field_id::UI_TEXT_COLOR
            | edit_field_id::UI_TEXT_SIZE
            | edit_field_id::UI_TEXT_ALIGN
            | edit_field_id::UI_BUTTON_HOVER_COLOR
            | edit_field_id::UI_BUTTON_PRESS_COLOR
            | edit_field_id::UI_BUTTON_PULSE
            | edit_field_id::HORIZONTAL_LAYOUT_SPACING
            | edit_field_id::HORIZONTAL_LAYOUT_PADDING
            | edit_field_id::HORIZONTAL_LAYOUT_ALIGN
            | edit_field_id::LAYOUT_ELEMENT_MIN_WIDTH
            | edit_field_id::LAYOUT_ELEMENT_MIN_HEIGHT
            | edit_field_id::LAYOUT_ELEMENT_PREFERRED_WIDTH
            | edit_field_id::LAYOUT_ELEMENT_PREFERRED_HEIGHT
            | edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_WIDTH
            | edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_HEIGHT
            | edit_field_id::LAYOUT_ELEMENT_IGNORE_LAYOUT
            | edit_field_id::MASK_SHOW_MASK_GRAPHIC
            | edit_field_id::CHECKBOX_CHECKED
            | edit_field_id::CHECKBOX_CHECK_COLOR
            | edit_field_id::CHECKBOX_HOVER_COLOR
            | edit_field_id::SLIDER_VALUE
            | edit_field_id::SLIDER_MIN
            | edit_field_id::SLIDER_MAX
            | edit_field_id::SLIDER_WHOLE_NUMBERS
            | edit_field_id::SLIDER_DIRECTION
            | edit_field_id::SLIDER_FILL_COLOR
            | edit_field_id::SLIDER_HANDLE_COLOR
            | edit_field_id::SCROLL_RECT_HORIZONTAL
            | edit_field_id::SCROLL_RECT_VERTICAL
            | edit_field_id::SCROLL_RECT_CONTENT_WIDTH
            | edit_field_id::SCROLL_RECT_CONTENT_HEIGHT
            | edit_field_id::SCROLL_RECT_SENSITIVITY
            | edit_field_id::INTERACTION_BLOCK_BLOCKS_RAYS
            | edit_field_id::INTERACTION_BLOCK_CURSOR_KIND
            | edit_field_id::OUTLINED_ARC_START_ANGLE
            | edit_field_id::OUTLINED_ARC_SWEEP_ANGLE
            | edit_field_id::OUTLINED_ARC_INNER_RADIUS
            | edit_field_id::OUTLINED_ARC_OUTER_RADIUS
            | edit_field_id::OUTLINED_ARC_FILL_COLOR
            | edit_field_id::OUTLINED_ARC_BORDER_COLOR
            | edit_field_id::OUTLINED_ARC_BORDER_WIDTH
            | edit_field_id::ARC_LAYOUT_START_ANGLE
            | edit_field_id::ARC_LAYOUT_TOTAL_ARC
            | edit_field_id::ARC_LAYOUT_SEPARATION
            | edit_field_id::ARC_LAYOUT_INNER_RADIUS
            | edit_field_id::ARC_LAYOUT_OUTER_RADIUS
            | edit_field_id::ARC_LAYOUT_CLOCKWISE
            | edit_field_id::ARC_LAYOUT_LABEL_RADIUS
            | edit_field_id::SCENE_INSPECTOR_ROOT_ENTITY
            | edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY
            | edit_field_id::NODE_BROWSER_DOMAIN
            | edit_field_id::NODE_BROWSER_CATEGORY_HASH
            | edit_field_id::TEXT_FIELD_TEXT
            | edit_field_id::TEXT_FIELD_PLACEHOLDER
            | edit_field_id::TEXT_FIELD_MAX_CHARS
            | edit_field_id::TEXT_FIELD_IS_PASSWORD
            | edit_field_id::TEXT_FIELD_READ_ONLY
            | edit_field_id::TEXT_FIELD_TEXT_COLOR
            | edit_field_id::TEXT_FIELD_CARET_COLOR
            | edit_field_id::TEXT_FIELD_SELECTION_COLOR
            | edit_field_id::TEXT_FIELD_FONT_SIZE
            | edit_field_id::MODAL_OVERLAY_ACTIVE
            | edit_field_id::MODAL_OVERLAY_DIM_COLOR
            | edit_field_id::MODAL_OVERLAY_CLOSE_ON_BACKDROP
            | edit_field_id::MODAL_OVERLAY_Z_ORDER
            | edit_field_id::GRID_LAYOUT_CELL_SIZE
            | edit_field_id::GRID_LAYOUT_PADDING
            | edit_field_id::GRID_LAYOUT_COLUMNS
            | edit_field_id::GRID_LAYOUT_ALIGN
            | edit_field_id::CONTENT_SIZE_FITTER_HORIZONTAL
            | edit_field_id::CONTENT_SIZE_FITTER_VERTICAL
    )
}

/// True when `field_id` is a `RigidBody` component property (band `1700..=1799` · s-787 / s-789).
#[inline]
pub fn is_rigid_body_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::RIGID_BODY_MOTION_TYPE
            | edit_field_id::RIGID_BODY_MASS
            | edit_field_id::RIGID_BODY_GRAVITY_SCALE
            | edit_field_id::RIGID_BODY_LINEAR_DAMPING
    )
}

/// True when `field_id` is a `QuadMesh` component property (band `1800..=1899` · s-812).
#[inline]
pub fn is_procedural_quad_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::QUAD_MESH_WIDTH | edit_field_id::QUAD_MESH_DEPTH
    )
}

/// True when `field_id` is a `StaticMesh` component property (band `1900..=1999` · s-814).
#[inline]
pub fn is_static_mesh_field_id(field_id: u32) -> bool {
    matches!(field_id, edit_field_id::STATIC_MESH_ASSET_URI)
}

/// True when `field_id` is a `FormulaRoot` or `FormulaNode` component property
/// (bands `3100..=3199` and `3200..=3299` · s-909).
#[inline]
pub fn is_formula_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::FORMULA_ROOT_UNPACKED
            | edit_field_id::FORMULA_ROOT_ENABLED
            | edit_field_id::FORMULA_ROOT_SCHEMA_VERSION
            | edit_field_id::FORMULA_NODE_OP
            | edit_field_id::FORMULA_NODE_VALUE_TYPE
            | edit_field_id::FORMULA_NODE_IN_A
            | edit_field_id::FORMULA_NODE_IN_B
            | edit_field_id::FORMULA_NODE_IN_C
            | edit_field_id::FORMULA_NODE_IMPULSE_IN
            | edit_field_id::FORMULA_NODE_SOURCE_ENTITY
            | edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID
            | edit_field_id::FORMULA_NODE_TARGET_ENTITY
            | edit_field_id::FORMULA_NODE_TARGET_COMPONENT
            | edit_field_id::FORMULA_NODE_TARGET_FIELD_ID
            | edit_field_id::FORMULA_NODE_FIELD_CHANNEL
            | edit_field_id::FORMULA_NODE_CONST_F32X4
            | edit_field_id::FORMULA_NODE_CONST_U32
            | edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT
    )
}

/// True when `field_id` is a procedural-cone component property (`ConeMesh` / `ConeCollider` · s-926).
#[inline]
pub fn is_procedural_cone_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::CONE_MESH_RADIUS
            | edit_field_id::CONE_MESH_HEIGHT
            | edit_field_id::CONE_MESH_SIDES
            | edit_field_id::CONE_COLLIDER_RADIUS
            | edit_field_id::CONE_COLLIDER_HEIGHT
            | edit_field_id::CONE_COLLIDER_OFFSET
    )
}

/// True when `field_id` is a `ShaderRoot` component property (band `3600..=3699` · s-1041).
#[inline]
pub fn is_shader_root_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::SHADER_ROOT_MODE
            | edit_field_id::SHADER_ROOT_UNPACKED
            | edit_field_id::SHADER_ROOT_SCHEMA_VERSION
    )
}

/// True when `field_id` is a `ShaderNode` component property (band `3700..=3799` · s-1047).
#[inline]
pub fn is_shader_node_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::SHADER_NODE_OP
            | edit_field_id::SHADER_NODE_VALUE_TYPE
            | edit_field_id::SHADER_NODE_IN_A
            | edit_field_id::SHADER_NODE_IN_B
            | edit_field_id::SHADER_NODE_IN_C
            | edit_field_id::SHADER_NODE_IN_D
            | edit_field_id::SHADER_NODE_CONST_F32X4
            | edit_field_id::SHADER_NODE_PARAM_RANGE
            | edit_field_id::SHADER_NODE_PARAM_U32
            | edit_field_id::SHADER_NODE_TEXTURE_REF
    )
}

/// True when `field_id` is a `Texture2D` component property (band `3800..=3899` · s-1042).
#[inline]
pub fn is_texture_2d_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::TEXTURE_2D_ASSET_URI
            | edit_field_id::TEXTURE_2D_COLOR_SPACE
            | edit_field_id::TEXTURE_2D_WRAP_MODE
            | edit_field_id::TEXTURE_2D_FILTER_MODE
    )
}

/// True when `field_id` is a `LilToonMaterial` component property (band `3900..=3999` · s-1043 / s-1044 / s-1045 / s-1046).
#[inline]
pub fn is_lil_toon_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::LILTOON_BASE_COLOR
            | edit_field_id::LILTOON_SHADER_REF
            | edit_field_id::LILTOON_SHADOW_COLOR
            | edit_field_id::LILTOON_SHADOW_STRENGTH
            | edit_field_id::LILTOON_SHADOW_BORDER
            | edit_field_id::LILTOON_SHADOW_BLUR
            | edit_field_id::LILTOON_SHADOW_2ND_COLOR
            | edit_field_id::LILTOON_SHADOW_2ND_STRENGTH
            | edit_field_id::LILTOON_SHADOW_2ND_BORDER
            | edit_field_id::LILTOON_SHADOW_2ND_BLUR
            | edit_field_id::LILTOON_AS_UNLIT
            | edit_field_id::LILTOON_AMBIENT_STRENGTH
            | edit_field_id::LILTOON_LIGHT_MIN_LIMIT
            | edit_field_id::LILTOON_LIGHT_MAX_LIMIT
            | edit_field_id::LILTOON_SHADOW_MAIN_STRENGTH
            | edit_field_id::LILTOON_EMISSIVE_RGBA
            | edit_field_id::LILTOON_BASE_COLOR_TEX
            | edit_field_id::LILTOON_NORMAL_TEX
            | edit_field_id::LILTOON_SHADOW_MASK_TEX
            | edit_field_id::LILTOON_EMISSION_TEX
            | edit_field_id::LILTOON_ALPHA_MASK_TEX
            | edit_field_id::LILTOON_NORMAL_SCALE
            | edit_field_id::LILTOON_MAIN_UV_SCALE_OFFSET
            | edit_field_id::LILTOON_RIM_COLOR
            | edit_field_id::LILTOON_RIM_STRENGTH
            | edit_field_id::LILTOON_RIM_POWER
            | edit_field_id::LILTOON_RIM_BORDER
            | edit_field_id::LILTOON_RIM_BLUR
            | edit_field_id::LILTOON_RIM_DIR_MASK
            | edit_field_id::LILTOON_RIM_SHADE_STRENGTH
            | edit_field_id::LILTOON_MATCAP_TEX
            | edit_field_id::LILTOON_MATCAP_COLOR
            | edit_field_id::LILTOON_MATCAP_STRENGTH
            | edit_field_id::LILTOON_MATCAP_BLEND_MODE
            | edit_field_id::LILTOON_MATCAP_MASK_STRENGTH
            | edit_field_id::LILTOON_SPECULAR_COLOR
            | edit_field_id::LILTOON_SPECULAR_STRENGTH
            | edit_field_id::LILTOON_SPECULAR_BORDER
            | edit_field_id::LILTOON_SPECULAR_BLUR
            | edit_field_id::LILTOON_SPECULAR_METALLIC
            | edit_field_id::LILTOON_RENDER_MODE
            | edit_field_id::LILTOON_CULL_MODE
            | edit_field_id::LILTOON_ALPHA_CUTOFF
            | edit_field_id::LILTOON_OUTLINE_COLOR
            | edit_field_id::LILTOON_OUTLINE_WIDTH
            | edit_field_id::LILTOON_OUTLINE_DISTANCE_SCALE
            | edit_field_id::LILTOON_OUTLINE_BASE_COLOR_MIX
            | edit_field_id::LILTOON_OUTLINE_WIDTH_MASK_TEX
    )
}

/// True when `field_id` is an `AvatarRoot` or `AvatarWearer` component property
/// (bands `4600..=4699` and `4700..=4799` · s-1148).
#[inline]
pub fn is_avatar_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::AVATAR_ASSET_URI
            | edit_field_id::AVATAR_OWNER_SUB
            | edit_field_id::AVATAR_EYE_HEIGHT_M
            | edit_field_id::AVATAR_SCHEMA_VERSION
            | edit_field_id::AVATAR_WEARER_ASSET_URI
            | edit_field_id::AVATAR_WEARER_SOURCE_NODE
    )
}

/// True when `field_id` is a `PlanarMirror` component property (band `4800..=4899`).
#[inline]
pub fn is_planar_mirror_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::PLANAR_MIRROR_MAX_DISTANCE
            | edit_field_id::PLANAR_MIRROR_RESOLUTION_SCALE
            | edit_field_id::PLANAR_MIRROR_LAYER_MODE
    )
}

/// True when `field_id` is a known SetField id (x00b3 + x00f2 POS + S8 ROT/SCALE + R1-4 Material/Light
/// + S13 Node Name/Active + S15 Logic + s-714 procedural box + s-772 procedural sphere
/// + World UI + s-787 RigidBody + s-812 QuadMesh + s-814 StaticMesh + s-909 Formula
/// + s-926 procedural cone + s-1041 ShaderRoot + s-1042 Texture2D + s-1043 LilToonMaterial
/// + s-1148 AvatarRoot/AvatarWearer + PlanarMirror).
pub fn known_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::FLAGS
            | edit_field_id::COLOR_RGBA
            | edit_field_id::BLAKE3
            | edit_field_id::POS_X
            | edit_field_id::POS_Y
            | edit_field_id::POS_Z
            | edit_field_id::NODE_NAME
            | edit_field_id::NODE_ACTIVE
            | edit_field_id::ROT_QUAT
            | edit_field_id::SCALE_X
            | edit_field_id::SCALE_Y
            | edit_field_id::SCALE_Z
    ) || is_material_or_light_field_id(field_id)
        || is_logic_field_id(field_id)
        || is_procedural_box_field_id(field_id)
        || is_procedural_sphere_field_id(field_id)
        || is_ui_field_id(field_id)
        || is_rigid_body_field_id(field_id)
        || is_procedural_quad_field_id(field_id)
        || is_static_mesh_field_id(field_id)
        || is_formula_field_id(field_id)
        || is_procedural_cone_field_id(field_id)
        || is_shader_root_field_id(field_id)
        || is_shader_node_field_id(field_id)
        || is_texture_2d_field_id(field_id)
        || is_lil_toon_field_id(field_id)
        || is_avatar_field_id(field_id)
        || is_planar_mirror_field_id(field_id)
}
