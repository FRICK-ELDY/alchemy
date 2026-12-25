//! Compile-time band membership checks for Avatar component field IDs (ComponentKind `46..=47` · s-1148).

use crate::edit_field_id::{
    component_field_id, AVATAR_ASSET_URI, AVATAR_EYE_HEIGHT_M, AVATAR_OWNER_SUB,
    AVATAR_SCHEMA_VERSION, AVATAR_WEARER_ASSET_URI, AVATAR_WEARER_SOURCE_NODE,
};

const _: () = {
    assert!(matches!(component_field_id(46, 0), Some(AVATAR_ASSET_URI)));
    assert!(matches!(component_field_id(46, 1), Some(AVATAR_OWNER_SUB)));
    assert!(matches!(
        component_field_id(46, 2),
        Some(AVATAR_EYE_HEIGHT_M)
    ));
    assert!(matches!(
        component_field_id(46, 3),
        Some(AVATAR_SCHEMA_VERSION)
    ));
    assert!(matches!(
        component_field_id(47, 0),
        Some(AVATAR_WEARER_ASSET_URI)
    ));
    assert!(matches!(
        component_field_id(47, 1),
        Some(AVATAR_WEARER_SOURCE_NODE)
    ));
};
