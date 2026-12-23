//! Compile-time `k * 100 + local_idx` band membership assertions for all post-s-769 component fields.

use crate::edit_field_id::{
    component_field_id, ARC_LAYOUT_CLOCKWISE, ARC_LAYOUT_INNER_RADIUS, ARC_LAYOUT_LABEL_RADIUS,
    ARC_LAYOUT_OUTER_RADIUS, ARC_LAYOUT_SEPARATION, ARC_LAYOUT_START_ANGLE, ARC_LAYOUT_TOTAL_ARC,
    BOX_COLLIDER_OFFSET, CHECKBOX_CHECKED, CHECKBOX_CHECK_COLOR, CHECKBOX_HOVER_COLOR,
    CONE_COLLIDER_HEIGHT, CONE_COLLIDER_OFFSET, CONE_COLLIDER_RADIUS, CONE_MESH_HEIGHT,
    CONE_MESH_RADIUS, CONE_MESH_SIDES, FORMULA_NODE_CONST_F32X4, FORMULA_NODE_CONST_U32,
    FORMULA_NODE_FIELD_CHANNEL, FORMULA_NODE_IMPULSE_IN, FORMULA_NODE_IMPULSE_IN_SLOT,
    FORMULA_NODE_IN_A, FORMULA_NODE_IN_B, FORMULA_NODE_IN_C, FORMULA_NODE_OP,
    FORMULA_NODE_SOURCE_ENTITY, FORMULA_NODE_SOURCE_FIELD_ID, FORMULA_NODE_TARGET_COMPONENT,
    FORMULA_NODE_TARGET_ENTITY, FORMULA_NODE_TARGET_FIELD_ID, FORMULA_NODE_VALUE_TYPE,
    FORMULA_ROOT_ENABLED, FORMULA_ROOT_SCHEMA_VERSION, FORMULA_ROOT_UNPACKED,
    HORIZONTAL_LAYOUT_ALIGN, HORIZONTAL_LAYOUT_PADDING, HORIZONTAL_LAYOUT_SPACING,
    INTERACTION_BLOCK_BLOCKS_RAYS, INTERACTION_BLOCK_CURSOR_KIND, LAYOUT_ELEMENT_FLEXIBLE_HEIGHT,
    LAYOUT_ELEMENT_FLEXIBLE_WIDTH, LAYOUT_ELEMENT_IGNORE_LAYOUT, LAYOUT_ELEMENT_MIN_HEIGHT,
    LAYOUT_ELEMENT_MIN_WIDTH, LAYOUT_ELEMENT_PREFERRED_HEIGHT, LAYOUT_ELEMENT_PREFERRED_WIDTH,
    LILTOON_AMBIENT_STRENGTH, LILTOON_AS_UNLIT, LILTOON_BASE_COLOR, LILTOON_EMISSIVE_RGBA,
    LILTOON_LIGHT_MAX_LIMIT, LILTOON_LIGHT_MIN_LIMIT, LILTOON_SHADER_REF, LILTOON_SHADOW_2ND_BLUR,
    LILTOON_SHADOW_2ND_BORDER, LILTOON_SHADOW_2ND_COLOR, LILTOON_SHADOW_2ND_STRENGTH,
    LILTOON_SHADOW_BLUR, LILTOON_SHADOW_BORDER, LILTOON_SHADOW_COLOR, LILTOON_SHADOW_MAIN_STRENGTH,
    LILTOON_SHADOW_STRENGTH, MASK_SHOW_MASK_GRAPHIC, MATERIAL_SHADER_REF,
    NODE_BROWSER_CATEGORY_HASH, NODE_BROWSER_DOMAIN, OUTLINED_ARC_BORDER_COLOR,
    OUTLINED_ARC_BORDER_WIDTH, OUTLINED_ARC_FILL_COLOR, OUTLINED_ARC_INNER_RADIUS,
    OUTLINED_ARC_OUTER_RADIUS, OUTLINED_ARC_START_ANGLE, OUTLINED_ARC_SWEEP_ANGLE, QUAD_MESH_DEPTH,
    QUAD_MESH_WIDTH, RIGID_BODY_GRAVITY_SCALE, RIGID_BODY_LINEAR_DAMPING, RIGID_BODY_MASS,
    RIGID_BODY_MOTION_TYPE, SCENE_INSPECTOR_ROOT_ENTITY, SCENE_INSPECTOR_SELECTED_ENTITY,
    SCROLL_RECT_CONTENT_HEIGHT, SCROLL_RECT_CONTENT_WIDTH, SCROLL_RECT_HORIZONTAL,
    SCROLL_RECT_SENSITIVITY, SCROLL_RECT_VERTICAL, SHADER_ROOT_MODE, SHADER_ROOT_SCHEMA_VERSION,
    SHADER_ROOT_UNPACKED, SLIDER_DIRECTION, SLIDER_FILL_COLOR, SLIDER_HANDLE_COLOR, SLIDER_MAX,
    SLIDER_MIN, SLIDER_VALUE, SLIDER_WHOLE_NUMBERS, SPHERE_COLLIDER_RADIUS, SPHERE_MESH_RADIUS,
    SPHERE_MESH_SEGMENTS, STATIC_MESH_ASSET_URI, TEXTURE_2D_ASSET_URI, TEXTURE_2D_COLOR_SPACE,
    TEXTURE_2D_FILTER_MODE, TEXTURE_2D_WRAP_MODE, UI_BUTTON_HOVER_COLOR, UI_BUTTON_PRESS_COLOR,
    UI_BUTTON_PULSE, UI_CANVAS_BG_COLOR, UI_CANVAS_COLLIDER, UI_CANVAS_HEIGHT_M,
    UI_CANVAS_INTERACTABLE, UI_CANVAS_RES_X, UI_CANVAS_RES_Y, UI_CANVAS_WIDTH_M,
    UI_IMAGE_BORDER_COLOR, UI_IMAGE_BORDER_WIDTH, UI_IMAGE_COLOR, UI_IMAGE_CORNER_RADIUS,
    UI_RECT_ANCHORS, UI_RECT_OFFSETS, UI_TEXT_ALIGN, UI_TEXT_COLOR, UI_TEXT_CONTENT, UI_TEXT_SIZE,
    VERTICAL_LAYOUT_ALIGN, VERTICAL_LAYOUT_PADDING, VERTICAL_LAYOUT_SPACING,
};

const _: () = {
    assert!(matches!(
        component_field_id(1, 0),
        Some(MATERIAL_SHADER_REF)
    ));
    assert!(matches!(
        component_field_id(8, 0),
        Some(BOX_COLLIDER_OFFSET)
    ));
    assert!(matches!(component_field_id(9, 0), Some(SPHERE_MESH_RADIUS)));
    assert!(matches!(
        component_field_id(9, 1),
        Some(SPHERE_MESH_SEGMENTS)
    ));
    assert!(matches!(
        component_field_id(10, 0),
        Some(SPHERE_COLLIDER_RADIUS)
    ));
    assert!(matches!(component_field_id(11, 0), Some(UI_CANVAS_WIDTH_M)));
    assert!(matches!(
        component_field_id(11, 1),
        Some(UI_CANVAS_HEIGHT_M)
    ));
    assert!(matches!(component_field_id(11, 2), Some(UI_CANVAS_RES_X)));
    assert!(matches!(component_field_id(11, 3), Some(UI_CANVAS_RES_Y)));
    assert!(matches!(
        component_field_id(11, 4),
        Some(UI_CANVAS_BG_COLOR)
    ));
    assert!(matches!(
        component_field_id(11, 5),
        Some(UI_CANVAS_INTERACTABLE)
    ));
    assert!(matches!(
        component_field_id(11, 6),
        Some(UI_CANVAS_COLLIDER)
    ));
    assert!(matches!(component_field_id(12, 0), Some(UI_RECT_ANCHORS)));
    assert!(matches!(component_field_id(12, 1), Some(UI_RECT_OFFSETS)));
    assert!(matches!(
        component_field_id(13, 1),
        Some(VERTICAL_LAYOUT_SPACING)
    ));
    assert!(matches!(
        component_field_id(13, 2),
        Some(VERTICAL_LAYOUT_PADDING)
    ));
    assert!(matches!(
        component_field_id(13, 3),
        Some(VERTICAL_LAYOUT_ALIGN)
    ));
    assert!(matches!(component_field_id(14, 0), Some(UI_IMAGE_COLOR)));
    assert!(matches!(
        component_field_id(14, 1),
        Some(UI_IMAGE_BORDER_COLOR)
    ));
    assert!(matches!(
        component_field_id(14, 2),
        Some(UI_IMAGE_CORNER_RADIUS)
    ));
    assert!(matches!(
        component_field_id(14, 3),
        Some(UI_IMAGE_BORDER_WIDTH)
    ));
    assert!(matches!(component_field_id(15, 0), Some(UI_TEXT_CONTENT)));
    assert!(matches!(component_field_id(15, 1), Some(UI_TEXT_COLOR)));
    assert!(matches!(component_field_id(15, 2), Some(UI_TEXT_SIZE)));
    assert!(matches!(component_field_id(15, 3), Some(UI_TEXT_ALIGN)));
    assert!(matches!(
        component_field_id(16, 0),
        Some(UI_BUTTON_HOVER_COLOR)
    ));
    assert!(matches!(
        component_field_id(16, 1),
        Some(UI_BUTTON_PRESS_COLOR)
    ));
    assert!(matches!(component_field_id(16, 2), Some(UI_BUTTON_PULSE)));
    assert!(matches!(
        component_field_id(17, 0),
        Some(RIGID_BODY_MOTION_TYPE)
    ));
    assert!(matches!(component_field_id(17, 1), Some(RIGID_BODY_MASS)));
    assert!(matches!(
        component_field_id(17, 2),
        Some(RIGID_BODY_GRAVITY_SCALE)
    ));
    assert!(matches!(
        component_field_id(17, 3),
        Some(RIGID_BODY_LINEAR_DAMPING)
    ));
    assert!(matches!(component_field_id(18, 0), Some(QUAD_MESH_WIDTH)));
    assert!(matches!(component_field_id(18, 1), Some(QUAD_MESH_DEPTH)));
    assert!(matches!(
        component_field_id(19, 0),
        Some(STATIC_MESH_ASSET_URI)
    ));
    assert!(matches!(
        component_field_id(20, 0),
        Some(HORIZONTAL_LAYOUT_SPACING)
    ));
    assert!(matches!(
        component_field_id(20, 1),
        Some(HORIZONTAL_LAYOUT_PADDING)
    ));
    assert!(matches!(
        component_field_id(20, 2),
        Some(HORIZONTAL_LAYOUT_ALIGN)
    ));
    assert!(matches!(
        component_field_id(21, 0),
        Some(LAYOUT_ELEMENT_MIN_WIDTH)
    ));
    assert!(matches!(
        component_field_id(21, 1),
        Some(LAYOUT_ELEMENT_MIN_HEIGHT)
    ));
    assert!(matches!(
        component_field_id(21, 2),
        Some(LAYOUT_ELEMENT_PREFERRED_WIDTH)
    ));
    assert!(matches!(
        component_field_id(21, 3),
        Some(LAYOUT_ELEMENT_PREFERRED_HEIGHT)
    ));
    assert!(matches!(
        component_field_id(21, 4),
        Some(LAYOUT_ELEMENT_FLEXIBLE_WIDTH)
    ));
    assert!(matches!(
        component_field_id(21, 5),
        Some(LAYOUT_ELEMENT_FLEXIBLE_HEIGHT)
    ));
    assert!(matches!(
        component_field_id(21, 6),
        Some(LAYOUT_ELEMENT_IGNORE_LAYOUT)
    ));
    assert!(matches!(
        component_field_id(22, 0),
        Some(MASK_SHOW_MASK_GRAPHIC)
    ));
    assert!(matches!(component_field_id(23, 0), Some(CHECKBOX_CHECKED)));
    assert!(matches!(
        component_field_id(23, 1),
        Some(CHECKBOX_CHECK_COLOR)
    ));
    assert!(matches!(
        component_field_id(23, 2),
        Some(CHECKBOX_HOVER_COLOR)
    ));
    assert!(matches!(component_field_id(24, 0), Some(SLIDER_VALUE)));
    assert!(matches!(component_field_id(24, 1), Some(SLIDER_MIN)));
    assert!(matches!(component_field_id(24, 2), Some(SLIDER_MAX)));
    assert!(matches!(
        component_field_id(24, 3),
        Some(SLIDER_WHOLE_NUMBERS)
    ));
    assert!(matches!(component_field_id(24, 4), Some(SLIDER_DIRECTION)));
    assert!(matches!(component_field_id(24, 5), Some(SLIDER_FILL_COLOR)));
    assert!(matches!(
        component_field_id(24, 6),
        Some(SLIDER_HANDLE_COLOR)
    ));
    assert!(matches!(
        component_field_id(25, 0),
        Some(SCROLL_RECT_HORIZONTAL)
    ));
    assert!(matches!(
        component_field_id(25, 1),
        Some(SCROLL_RECT_VERTICAL)
    ));
    assert!(matches!(
        component_field_id(25, 2),
        Some(SCROLL_RECT_CONTENT_WIDTH)
    ));
    assert!(matches!(
        component_field_id(25, 3),
        Some(SCROLL_RECT_CONTENT_HEIGHT)
    ));
    assert!(matches!(
        component_field_id(25, 4),
        Some(SCROLL_RECT_SENSITIVITY)
    ));
    assert!(matches!(
        component_field_id(26, 0),
        Some(INTERACTION_BLOCK_BLOCKS_RAYS)
    ));
    assert!(matches!(
        component_field_id(26, 1),
        Some(INTERACTION_BLOCK_CURSOR_KIND)
    ));
    assert!(matches!(
        component_field_id(27, 0),
        Some(OUTLINED_ARC_START_ANGLE)
    ));
    assert!(matches!(
        component_field_id(27, 1),
        Some(OUTLINED_ARC_SWEEP_ANGLE)
    ));
    assert!(matches!(
        component_field_id(27, 2),
        Some(OUTLINED_ARC_INNER_RADIUS)
    ));
    assert!(matches!(
        component_field_id(27, 3),
        Some(OUTLINED_ARC_OUTER_RADIUS)
    ));
    assert!(matches!(
        component_field_id(27, 4),
        Some(OUTLINED_ARC_FILL_COLOR)
    ));
    assert!(matches!(
        component_field_id(27, 5),
        Some(OUTLINED_ARC_BORDER_COLOR)
    ));
    assert!(matches!(
        component_field_id(27, 6),
        Some(OUTLINED_ARC_BORDER_WIDTH)
    ));
    assert!(matches!(
        component_field_id(28, 0),
        Some(ARC_LAYOUT_START_ANGLE)
    ));
    assert!(matches!(
        component_field_id(28, 1),
        Some(ARC_LAYOUT_TOTAL_ARC)
    ));
    assert!(matches!(
        component_field_id(28, 2),
        Some(ARC_LAYOUT_SEPARATION)
    ));
    assert!(matches!(
        component_field_id(28, 3),
        Some(ARC_LAYOUT_INNER_RADIUS)
    ));
    assert!(matches!(
        component_field_id(28, 4),
        Some(ARC_LAYOUT_OUTER_RADIUS)
    ));
    assert!(matches!(
        component_field_id(28, 5),
        Some(ARC_LAYOUT_CLOCKWISE)
    ));
    assert!(matches!(
        component_field_id(28, 6),
        Some(ARC_LAYOUT_LABEL_RADIUS)
    ));
    assert!(matches!(
        component_field_id(29, 0),
        Some(SCENE_INSPECTOR_ROOT_ENTITY)
    ));
    assert!(matches!(
        component_field_id(29, 1),
        Some(SCENE_INSPECTOR_SELECTED_ENTITY)
    ));
    assert!(matches!(
        component_field_id(31, 0),
        Some(FORMULA_ROOT_UNPACKED)
    ));
    assert!(matches!(
        component_field_id(31, 1),
        Some(FORMULA_ROOT_ENABLED)
    ));
    assert!(matches!(
        component_field_id(31, 2),
        Some(FORMULA_ROOT_SCHEMA_VERSION)
    ));
    assert!(matches!(component_field_id(32, 0), Some(FORMULA_NODE_OP)));
    assert!(matches!(
        component_field_id(32, 1),
        Some(FORMULA_NODE_VALUE_TYPE)
    ));
    assert!(matches!(component_field_id(32, 2), Some(FORMULA_NODE_IN_A)));
    assert!(matches!(component_field_id(32, 3), Some(FORMULA_NODE_IN_B)));
    assert!(matches!(component_field_id(32, 4), Some(FORMULA_NODE_IN_C)));
    assert!(matches!(
        component_field_id(32, 5),
        Some(FORMULA_NODE_IMPULSE_IN)
    ));
    assert!(matches!(
        component_field_id(32, 6),
        Some(FORMULA_NODE_SOURCE_ENTITY)
    ));
    assert!(matches!(
        component_field_id(32, 7),
        Some(FORMULA_NODE_SOURCE_FIELD_ID)
    ));
    assert!(matches!(
        component_field_id(32, 8),
        Some(FORMULA_NODE_TARGET_ENTITY)
    ));
    assert!(matches!(
        component_field_id(32, 9),
        Some(FORMULA_NODE_TARGET_COMPONENT)
    ));
    assert!(matches!(
        component_field_id(32, 10),
        Some(FORMULA_NODE_TARGET_FIELD_ID)
    ));
    assert!(matches!(
        component_field_id(32, 11),
        Some(FORMULA_NODE_FIELD_CHANNEL)
    ));
    assert!(matches!(
        component_field_id(32, 12),
        Some(FORMULA_NODE_CONST_F32X4)
    ));
    assert!(matches!(
        component_field_id(32, 13),
        Some(FORMULA_NODE_CONST_U32)
    ));
    assert!(matches!(
        component_field_id(32, 14),
        Some(FORMULA_NODE_IMPULSE_IN_SLOT)
    ));
    assert!(matches!(component_field_id(33, 0), Some(CONE_MESH_RADIUS)));
    assert!(matches!(component_field_id(33, 1), Some(CONE_MESH_HEIGHT)));
    assert!(matches!(component_field_id(33, 2), Some(CONE_MESH_SIDES)));
    assert!(matches!(
        component_field_id(34, 0),
        Some(CONE_COLLIDER_RADIUS)
    ));
    assert!(matches!(
        component_field_id(34, 1),
        Some(CONE_COLLIDER_HEIGHT)
    ));
    assert!(matches!(
        component_field_id(34, 2),
        Some(CONE_COLLIDER_OFFSET)
    ));
    assert!(matches!(component_field_id(36, 0), Some(SHADER_ROOT_MODE)));
    assert!(matches!(
        component_field_id(36, 1),
        Some(SHADER_ROOT_UNPACKED)
    ));
    assert!(matches!(
        component_field_id(36, 2),
        Some(SHADER_ROOT_SCHEMA_VERSION)
    ));
    assert!(matches!(
        component_field_id(38, 0),
        Some(TEXTURE_2D_ASSET_URI)
    ));
    assert!(matches!(
        component_field_id(38, 1),
        Some(TEXTURE_2D_COLOR_SPACE)
    ));
    assert!(matches!(
        component_field_id(38, 2),
        Some(TEXTURE_2D_WRAP_MODE)
    ));
    assert!(matches!(
        component_field_id(38, 3),
        Some(TEXTURE_2D_FILTER_MODE)
    ));
    assert!(matches!(
        component_field_id(39, 0),
        Some(LILTOON_BASE_COLOR)
    ));
    assert!(matches!(
        component_field_id(39, 1),
        Some(LILTOON_SHADER_REF)
    ));
    assert!(matches!(
        component_field_id(39, 2),
        Some(LILTOON_SHADOW_COLOR)
    ));
    assert!(matches!(
        component_field_id(39, 3),
        Some(LILTOON_SHADOW_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 4),
        Some(LILTOON_SHADOW_BORDER)
    ));
    assert!(matches!(
        component_field_id(39, 5),
        Some(LILTOON_SHADOW_BLUR)
    ));
    assert!(matches!(
        component_field_id(39, 6),
        Some(LILTOON_SHADOW_2ND_COLOR)
    ));
    assert!(matches!(
        component_field_id(39, 7),
        Some(LILTOON_SHADOW_2ND_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 8),
        Some(LILTOON_SHADOW_2ND_BORDER)
    ));
    assert!(matches!(
        component_field_id(39, 9),
        Some(LILTOON_SHADOW_2ND_BLUR)
    ));
    assert!(matches!(component_field_id(39, 10), Some(LILTOON_AS_UNLIT)));
    assert!(matches!(
        component_field_id(39, 11),
        Some(LILTOON_AMBIENT_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 12),
        Some(LILTOON_LIGHT_MIN_LIMIT)
    ));
    assert!(matches!(
        component_field_id(39, 13),
        Some(LILTOON_LIGHT_MAX_LIMIT)
    ));
    assert!(matches!(
        component_field_id(39, 14),
        Some(LILTOON_SHADOW_MAIN_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 15),
        Some(LILTOON_EMISSIVE_RGBA)
    ));
    assert!(matches!(
        component_field_id(41, 0),
        Some(NODE_BROWSER_DOMAIN)
    ));
    assert!(matches!(
        component_field_id(41, 1),
        Some(NODE_BROWSER_CATEGORY_HASH)
    ));
};
