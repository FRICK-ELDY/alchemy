//! Wire enum value constants and fail-closed `is_valid` predicates for `EditSetField` / `EditCreateNode`.

/// `EditCreateNode.primitive_kind` / `edit_field_id::PRIMITIVE_KIND` values (S13).
pub mod primitive_kind {
    pub const EMPTY: u32 = 0;
    pub const BOX: u32 = 1;
    pub const SPHERE: u32 = 2;

    #[inline]
    pub const fn is_valid(kind: u32) -> bool {
        matches!(kind, EMPTY | BOX | SPHERE)
    }
}

/// `edit_field_id::SHADER_ROOT_MODE` values (s-1041).
pub mod shader_mode {
    pub const PBS: u32 = 0;
    pub const LIL_TOON: u32 = 1;
    pub const DUAL_AST: u32 = 2;

    #[inline]
    pub const fn is_valid(v: u32) -> bool {
        matches!(v, PBS | LIL_TOON | DUAL_AST)
    }
}

/// `edit_field_id::TEXTURE_2D_COLOR_SPACE` values (s-1042).
pub mod texture_color_space {
    pub const SRGB: u32 = 0;
    pub const LINEAR: u32 = 1;

    #[inline]
    pub const fn is_valid(v: u32) -> bool {
        matches!(v, SRGB | LINEAR)
    }
}

/// `edit_field_id::TEXTURE_2D_WRAP_MODE` values (s-1042).
pub mod texture_wrap_mode {
    pub const REPEAT: u32 = 0;
    pub const CLAMP: u32 = 1;
    pub const MIRROR: u32 = 2;

    #[inline]
    pub const fn is_valid(v: u32) -> bool {
        matches!(v, REPEAT | CLAMP | MIRROR)
    }
}

/// `edit_field_id::TEXTURE_2D_FILTER_MODE` values (s-1042).
pub mod texture_filter_mode {
    pub const LINEAR: u32 = 0;
    pub const NEAREST: u32 = 1;

    #[inline]
    pub const fn is_valid(v: u32) -> bool {
        matches!(v, LINEAR | NEAREST)
    }
}

/// `edit_field_id::NODE_BROWSER_DOMAIN` values (s-1059).
pub mod node_browser_domain {
    pub const FORMULA: u32 = 0;
    pub const SHADER: u32 = 1;

    #[inline]
    pub const fn is_valid(v: u32) -> bool {
        matches!(v, FORMULA | SHADER)
    }
}

/// `edit_field_id::LILTOON_MATCAP_BLEND_MODE` values (s-1045).
pub mod matcap_blend_mode {
    pub const ADD: u32 = 0;
    pub const MULTIPLY: u32 = 1;
    pub const SCREEN: u32 = 2;

    #[inline]
    pub const fn is_valid(v: u32) -> bool {
        matches!(v, ADD | MULTIPLY | SCREEN)
    }
}

/// `edit_field_id::LILTOON_RENDER_MODE` values (s-1046).
pub mod liltoon_render_mode {
    pub const OPAQUE: u32 = 0;
    pub const CUTOUT: u32 = 1;
    pub const TRANSPARENT: u32 = 2;

    #[inline]
    pub const fn is_valid(v: u32) -> bool {
        matches!(v, OPAQUE | CUTOUT | TRANSPARENT)
    }
}

/// `edit_field_id::LILTOON_CULL_MODE` values (s-1046).
pub mod liltoon_cull_mode {
    pub const BACK: u32 = 0;
    pub const FRONT: u32 = 1;
    pub const OFF: u32 = 2;

    #[inline]
    pub const fn is_valid(v: u32) -> bool {
        matches!(v, BACK | FRONT | OFF)
    }
}
