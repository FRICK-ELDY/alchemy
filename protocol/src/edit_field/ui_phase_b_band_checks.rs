//! Compile-time band membership checks for UIX Phase B field IDs (ComponentKind `42..=45` · s-1119).

use crate::edit_field_id::{
    component_field_id, CONTENT_SIZE_FITTER_HORIZONTAL, CONTENT_SIZE_FITTER_VERTICAL,
    GRID_LAYOUT_ALIGN, GRID_LAYOUT_CELL_SIZE, GRID_LAYOUT_COLUMNS, GRID_LAYOUT_PADDING,
    MODAL_OVERLAY_ACTIVE, MODAL_OVERLAY_CLOSE_ON_BACKDROP, MODAL_OVERLAY_DIM_COLOR,
    MODAL_OVERLAY_Z_ORDER, TEXT_FIELD_CARET_COLOR, TEXT_FIELD_FONT_SIZE, TEXT_FIELD_IS_PASSWORD,
    TEXT_FIELD_MAX_CHARS, TEXT_FIELD_PLACEHOLDER, TEXT_FIELD_READ_ONLY, TEXT_FIELD_SELECTION_COLOR,
    TEXT_FIELD_TEXT, TEXT_FIELD_TEXT_COLOR,
};

const _: () = {
    assert!(matches!(component_field_id(42, 0), Some(TEXT_FIELD_TEXT)));
    assert!(matches!(
        component_field_id(42, 1),
        Some(TEXT_FIELD_PLACEHOLDER)
    ));
    assert!(matches!(
        component_field_id(42, 2),
        Some(TEXT_FIELD_MAX_CHARS)
    ));
    assert!(matches!(
        component_field_id(42, 3),
        Some(TEXT_FIELD_IS_PASSWORD)
    ));
    assert!(matches!(
        component_field_id(42, 4),
        Some(TEXT_FIELD_READ_ONLY)
    ));
    assert!(matches!(
        component_field_id(42, 5),
        Some(TEXT_FIELD_TEXT_COLOR)
    ));
    assert!(matches!(
        component_field_id(42, 6),
        Some(TEXT_FIELD_CARET_COLOR)
    ));
    assert!(matches!(
        component_field_id(42, 7),
        Some(TEXT_FIELD_SELECTION_COLOR)
    ));
    assert!(matches!(
        component_field_id(42, 8),
        Some(TEXT_FIELD_FONT_SIZE)
    ));
    assert!(matches!(
        component_field_id(43, 0),
        Some(MODAL_OVERLAY_ACTIVE)
    ));
    assert!(matches!(
        component_field_id(43, 1),
        Some(MODAL_OVERLAY_DIM_COLOR)
    ));
    assert!(matches!(
        component_field_id(43, 2),
        Some(MODAL_OVERLAY_CLOSE_ON_BACKDROP)
    ));
    assert!(matches!(
        component_field_id(43, 3),
        Some(MODAL_OVERLAY_Z_ORDER)
    ));
    assert!(matches!(
        component_field_id(44, 0),
        Some(GRID_LAYOUT_CELL_SIZE)
    ));
    assert!(matches!(
        component_field_id(44, 1),
        Some(GRID_LAYOUT_PADDING)
    ));
    assert!(matches!(
        component_field_id(44, 2),
        Some(GRID_LAYOUT_COLUMNS)
    ));
    assert!(matches!(component_field_id(44, 3), Some(GRID_LAYOUT_ALIGN)));
    assert!(matches!(
        component_field_id(45, 0),
        Some(CONTENT_SIZE_FITTER_HORIZONTAL)
    ));
    assert!(matches!(
        component_field_id(45, 1),
        Some(CONTENT_SIZE_FITTER_VERTICAL)
    ));
};
