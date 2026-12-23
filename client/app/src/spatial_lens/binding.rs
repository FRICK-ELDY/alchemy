//! Structured `binding_id: u32` bit layout for Spatial Lens (S3 · §7.2).
//!
//! Guarantees:
//! - Bit 31 (`is_inspector`): `0` = Hierarchy space, `1` = Inspector element.
//! - Bit 30 (`HIERARCHY_COLLAPSE_BIT`, when Bit 31 = `0`):
//!   - `0` = Hierarchy visible row (`1 + visible_row_index`)
//!   - `1` = Hierarchy collapse chevron toggle (`HIERARCHY_COLLAPSE_BIT | (1 + visible_row_index)`)
//! - Bits 30..28 (`section`, 3 bits, when Bit 31 = `1`):
//!   - `0` = Chrome / Action (`Close`, `Home`, `Clear`, `Attach Menu`, ...)
//!   - `1` = Slot basic attribute (`Name`, `Active`, `Pos`, `Rot`, `Scale`, `Ready`)
//!   - `2` = Component header (`sub_slot`: `0 = Collapse`, `1 = Enabled`, `2 = Remove`)
//!   - `3` = Component field (`comp_slot`, `field_idx`, `sub_slot`)
//! - Bits 27..16 (`comp_slot`, 12 bits): component display index within selected entity (0..4095).
//! - Bits 15..4 (`field_idx`, 12 bits): field index within `ComponentSpec::fields` or action/slot id.
//! - Bits 3..0 (`sub_slot`, 4 bits): Vec3 axis (`0..=2`), Color channel (`0..=3`), header button.
//! - Two components of the same `ComponentKind` on the same entity have distinct `comp_slot`s,
//!   so their `binding_id`s never collide.
//!
//! Non-guarantees:
//! - More than 4096 components per entity or more than 4096 fields per component.
//! - Attach browser (s-716 / s-771): more than 16 direct child categories per hierarchy level
//!   (`sub_slot` 4-bit = [`alchemy_shared_sim::MAX_CATEGORY_PATH_SUBCATEGORIES`]);
//!   ChromeAction `field_idx` values `>= ACTION_ATTACH_KIND_BASE` (64) are reserved for
//!   `ComponentKind` discriminants — do not allocate new ACTION_* IDs in that range.

#![forbid(unsafe_code)]

/// Inspector bit flag (bit 31).
pub const INSPECTOR_BIT: u32 = 0x8000_0000;

/// Hierarchy collapse chevron toggle flag within non-Inspector space (bit 30 · s-904).
pub const HIERARCHY_COLLAPSE_BIT: u32 = 0x4000_0000;

/// Payload mask for Hierarchy row indices (bits 29..0).
const HIERARCHY_ROW_MASK: u32 = !(INSPECTOR_BIT | HIERARCHY_COLLAPSE_BIT);

/// Inspector section (bits 30..28).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum InspectorSection {
    ChromeAction = 0,
    SlotAttr = 1,
    ComponentHeader = 2,
    ComponentField = 3,
}

impl InspectorSection {
    #[inline]
    pub const fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            0 => Some(Self::ChromeAction),
            1 => Some(Self::SlotAttr),
            2 => Some(Self::ComponentHeader),
            3 => Some(Self::ComponentField),
            _ => None,
        }
    }
}

/// Decoded structured Inspector `binding_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodedInspectorBinding {
    pub section: InspectorSection,
    pub comp_slot: u16,
    pub field_idx: u16,
    pub sub_slot: u8,
}

/// Encode a hierarchy visible row index (`0`-based) into a non-zero `binding_id`.
#[inline]
pub const fn encode_hierarchy_binding(visible_row_index: u32) -> u32 {
    let clamped = if visible_row_index >= HIERARCHY_ROW_MASK {
        HIERARCHY_ROW_MASK - 1
    } else {
        visible_row_index
    };
    clamped + 1
}

/// Decode a hierarchy `binding_id` back to its `0`-based visible row index.
#[inline]
pub const fn decode_hierarchy_binding(binding: u32) -> Option<u32> {
    if binding == 0 || (binding & (INSPECTOR_BIT | HIERARCHY_COLLAPSE_BIT)) != 0 {
        None
    } else {
        Some(binding - 1)
    }
}

/// Encode a hierarchy collapse chevron toggle for a `0`-based visible row index (s-904).
#[inline]
pub const fn encode_hierarchy_collapse_binding(visible_row_index: u32) -> u32 {
    HIERARCHY_COLLAPSE_BIT | encode_hierarchy_binding(visible_row_index)
}

/// Decode a hierarchy collapse chevron toggle `binding_id` back to its `0`-based visible row index (s-904).
#[inline]
pub const fn decode_hierarchy_collapse_binding(binding: u32) -> Option<u32> {
    if (binding & INSPECTOR_BIT) != 0 || (binding & HIERARCHY_COLLAPSE_BIT) == 0 {
        return None;
    }
    let payload = binding & HIERARCHY_ROW_MASK;
    if payload == 0 {
        None
    } else {
        Some(payload - 1)
    }
}

/// Encode a structured Inspector `binding_id`.
#[inline]
pub const fn encode_inspector_binding(
    section: InspectorSection,
    comp_slot: u16,
    field_idx: u16,
    sub_slot: u8,
) -> u32 {
    INSPECTOR_BIT
        | (((section as u32) & 0x7) << 28)
        | (((comp_slot as u32) & 0x0FFF) << 16)
        | (((field_idx as u32) & 0x0FFF) << 4)
        | ((sub_slot as u32) & 0x0F)
}

/// Decode a structured Inspector `binding_id`.
#[inline]
pub const fn decode_inspector_binding(binding: u32) -> Option<DecodedInspectorBinding> {
    if (binding & INSPECTOR_BIT) == 0 {
        return None;
    }
    let section_bits = ((binding >> 28) & 0x7) as u8;
    let Some(section) = InspectorSection::from_bits(section_bits) else {
        return None;
    };
    Some(DecodedInspectorBinding {
        section,
        comp_slot: ((binding >> 16) & 0x0FFF) as u16,
        field_idx: ((binding >> 4) & 0x0FFF) as u16,
        sub_slot: (binding & 0x0F) as u8,
    })
}

/// Action IDs for [`InspectorSection::ChromeAction`].
pub const ACTION_CLOSE_PANEL: u16 = 0;
pub const ACTION_CLEAR_HIERARCHY: u16 = 1;
pub const ACTION_OPEN_ROOT: u16 = 2;
pub const ACTION_CLEAR_SELECTION: u16 = 3;
pub const ACTION_TOGGLE_ATTACH_MENU: u16 = 4;
/// Legacy fixed Attach buttons (s-716 replaces with registry browser · keep IDs unused).
#[allow(dead_code)]
pub const ACTION_ATTACH_MATERIAL: u16 = 5;
#[allow(dead_code)]
pub const ACTION_ATTACH_LIGHT: u16 = 6;
pub const ACTION_ATTACH_MENU_BG: u16 = 7;
/// Node CRUD & subtree Prefab actions (S13).
pub const ACTION_CREATE_EMPTY: u16 = 8;
pub const ACTION_CREATE_BOX: u16 = 9;
pub const ACTION_CREATE_SPHERE: u16 = 10;
pub const ACTION_CREATE_LIGHT: u16 = 11;
pub const ACTION_DELETE_NODE: u16 = 12;
pub const ACTION_REPARENT_MODE: u16 = 13;
pub const ACTION_REPARENT_ROOT: u16 = 14;
pub const ACTION_SAVE_PREFAB: u16 = 15;
/// 3D Gizmo & multi-selection direct manipulation actions (S14).
pub const ACTION_GIZMO_TRANSLATE: u16 = 16;
pub const ACTION_GIZMO_ROTATE: u16 = 17;
pub const ACTION_GIZMO_SCALE: u16 = 18;
pub const ACTION_GIZMO_SPACE: u16 = 19;
pub const ACTION_GIZMO_SNAP: u16 = 20;
pub const ACTION_MULTI_SELECT_TOGGLE: u16 = 21;
pub const ACTION_MULTI_DUPLICATE: u16 = 22;
pub const ACTION_MULTI_DELETE: u16 = 23;
/// Dual-AST Logic component attach action (S15 · unused after s-716 browser).
#[allow(dead_code)]
pub const ACTION_ATTACH_LOGIC: u16 = 24;
/// Hierarchy search filter field focus (S28 / P2-2).
pub const ACTION_HIERARCHY_FILTER: u16 = 25;
/// Attach browser: drill down into direct child category (`sub_slot` = index into current level's
/// `CategoryPathChildren::subcategories`, max 16 · s-716 / s-771).
pub const ACTION_ATTACH_SELECT_CATEGORY: u16 = 26;
/// Attach browser: step up one level in `category_path` hierarchy (s-716 / s-771).
pub const ACTION_ATTACH_BROWSER_BACK: u16 = 27;
/// Inspector: create Empty child under selection (s-717).
pub const ACTION_CREATE_CHILD_ENTITY: u16 = 28;
/// Inspector: create Empty parent then Reparent selection under it (s-717).
pub const ACTION_CREATE_PARENT_ENTITY: u16 = 29;
/// Inspector: focus Formula DSL text surface editing buffer (s-912).
pub const ACTION_FORMULA_TEXT_FOCUS: u16 = 30;
/// Inspector: Apply Formula DSL text buffer via AST Diff (s-912).
pub const ACTION_FORMULA_APPLY: u16 = 31;
/// Inspector: Revert Formula DSL text buffer to live SceneStore snapshot (s-912).
pub const ACTION_FORMULA_REVERT: u16 = 32;
/// Inspector: Toggle Pack / Unpack (`FORMULA_ROOT_UNPACKED`) on selected `FormulaRoot` (s-914).
pub const ACTION_FORMULA_TOGGLE_UNPACK: u16 = 33;
/// Inspector / Detached Code Panel: toggle Embedded vs Detached code editor panel mode (s-1061).
pub const ACTION_FORMULA_TOGGLE_DETACH: u16 = 34;
/// Code editor vertical scroll up button (s-1061).
pub const ACTION_FORMULA_SCROLL_UP: u16 = 35;
/// Code editor vertical scroll down button (s-1061).
pub const ACTION_FORMULA_SCROLL_DOWN: u16 = 36;
/// Code editor horizontal scroll left button (s-1061).
pub const ACTION_FORMULA_SCROLL_LEFT: u16 = 37;
/// Code editor horizontal scroll right button (s-1061).
pub const ACTION_FORMULA_SCROLL_RIGHT: u16 = 38;
/// Code editor diagnostic row click jump (`sub_slot` = diagnostic index `0..16` · s-1061).
pub const ACTION_FORMULA_DIAG_JUMP: u16 = 39;
/// Attach browser kind click: `field_idx = BASE + ComponentKind::as_u16()` (s-716).
pub const ACTION_ATTACH_KIND_BASE: u16 = 64;

/// Encode a clickable Formula diagnostic jump row (`diag_index` in `0..16` · s-1061).
#[inline]
pub const fn formula_diag_binding(diag_index: usize) -> u32 {
    if diag_index >= 16 {
        return 0;
    }
    encode_inspector_binding(
        InspectorSection::ChromeAction,
        0,
        ACTION_FORMULA_DIAG_JUMP,
        diag_index as u8,
    )
}

/// Decode a clickable Formula diagnostic jump row binding -> diagnostic index `0..16` (s-1061).
#[inline]
pub const fn decode_formula_diag_index(binding: u32) -> Option<usize> {
    let Some(dec) = decode_inspector_binding(binding) else {
        return None;
    };
    if !matches!(dec.section, InspectorSection::ChromeAction)
        || dec.comp_slot != 0
        || dec.field_idx != ACTION_FORMULA_DIAG_JUMP
    {
        return None;
    }
    Some(dec.sub_slot as usize)
}

/// Encode Attach-browser subcategory row (`listed_index` into current level's sorted direct
/// child categories, max 16 via 4-bit `sub_slot` · s-771).
#[inline]
pub const fn attach_category_binding(listed_index: u16) -> u32 {
    encode_inspector_binding(
        InspectorSection::ChromeAction,
        0,
        ACTION_ATTACH_SELECT_CATEGORY,
        (listed_index & 0x0F) as u8,
    )
}

/// Encode Attach-browser kind row for `kind`.
/// `kind_disc` should keep `BASE.wrapping_add(disc)` meaningful before the 12-bit `field_idx` mask;
/// oversized discs fold via `u16` wrap then `encode_inspector_binding`'s `& 0x0FFF`.
#[inline]
pub const fn attach_kind_binding(kind_disc: u16) -> u32 {
    encode_inspector_binding(
        InspectorSection::ChromeAction,
        0,
        ACTION_ATTACH_KIND_BASE.wrapping_add(kind_disc),
        0,
    )
}

/// Decode Attach-browser subcategory binding → `sub_slot` index (`0..16`), fail-closed on
/// non-zero unused `comp_slot` bits (s-771).
#[inline]
pub const fn decode_attach_category_slot(binding: u32) -> Option<u8> {
    let Some(dec) = decode_inspector_binding(binding) else {
        return None;
    };
    if !matches!(dec.section, InspectorSection::ChromeAction)
        || dec.comp_slot != 0
        || dec.field_idx != ACTION_ATTACH_SELECT_CATEGORY
    {
        return None;
    }
    Some(dec.sub_slot)
}

/// Decode Attach-browser kind binding → wire discriminant, if in kind range.
/// `field_idx == ACTION_ATTACH_KIND_BASE` maps to discriminant `0`; non-zero unused `comp_slot`
/// or `sub_slot` bits fail closed (`None`).
#[inline]
pub const fn decode_attach_kind_disc(binding: u32) -> Option<u16> {
    let Some(dec) = decode_inspector_binding(binding) else {
        return None;
    };
    if !matches!(dec.section, InspectorSection::ChromeAction)
        || dec.comp_slot != 0
        || dec.sub_slot != 0
    {
        return None;
    }
    if dec.field_idx < ACTION_ATTACH_KIND_BASE {
        return None;
    }
    Some(dec.field_idx - ACTION_ATTACH_KIND_BASE)
}

/// Slot attribute IDs for [`InspectorSection::SlotAttr`].
pub const SLOT_ATTR_POS: u16 = 0;
pub const SLOT_ATTR_READY: u16 = 1;
pub const SLOT_ATTR_NAME: u16 = 2;
pub const SLOT_ATTR_ACTIVE: u16 = 3;
pub const SLOT_ATTR_ROT: u16 = 4;
pub const SLOT_ATTR_SCALE: u16 = 5;

/// Sub-slot IDs for [`InspectorSection::ComponentHeader`].
pub const COMP_HEADER_COLLAPSE: u8 = 0;
pub const COMP_HEADER_ENABLED: u8 = 1;
pub const COMP_HEADER_REMOVE: u8 = 2;

/// Sub-slot IDs for [`InspectorSection::ComponentField`] reference/trigger controls (S15).
pub const COMP_FIELD_SUB_PRIMARY: u8 = 0;
pub const COMP_FIELD_SUB_CLEAR: u8 = 1;

/// Helper: encode a Chrome/Action binding.
#[inline]
pub const fn action_binding(action_id: u16) -> u32 {
    encode_inspector_binding(InspectorSection::ChromeAction, 0, action_id, 0)
}

/// Helper: encode a Slot basic attribute binding.
#[inline]
pub const fn slot_attr_binding(attr_id: u16, sub_slot: u8) -> u32 {
    encode_inspector_binding(InspectorSection::SlotAttr, 0, attr_id, sub_slot)
}

/// Helper: encode a Component header button binding.
#[inline]
pub const fn comp_header_binding(comp_slot: u16, button: u8) -> u32 {
    encode_inspector_binding(InspectorSection::ComponentHeader, comp_slot, 0, button)
}

/// Helper: encode a Component field binding.
#[inline]
pub const fn comp_field_binding(comp_slot: u16, field_idx: u16, sub_slot: u8) -> u32 {
    encode_inspector_binding(
        InspectorSection::ComponentField,
        comp_slot,
        field_idx,
        sub_slot,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hierarchy_binding_roundtrips_and_never_sets_inspector_bit() {
        for idx in [0u32, 1, 42, 1024] {
            let b = encode_hierarchy_binding(idx);
            assert_ne!(b, 0);
            assert_eq!(b & INSPECTOR_BIT, 0);
            assert_eq!(b & HIERARCHY_COLLAPSE_BIT, 0);
            assert_eq!(decode_hierarchy_binding(b), Some(idx));
            assert_eq!(decode_hierarchy_collapse_binding(b), None);
            assert_eq!(decode_inspector_binding(b), None);
        }
        assert_eq!(decode_hierarchy_binding(0), None);
        assert_eq!(decode_hierarchy_binding(HIERARCHY_COLLAPSE_BIT | 1), None);
    }

    #[test]
    fn hierarchy_collapse_binding_roundtrips_without_collision() {
        for idx in [0u32, 1, 42, 1024] {
            let c = encode_hierarchy_collapse_binding(idx);
            let r = encode_hierarchy_binding(idx);
            assert_ne!(c, 0);
            assert_ne!(c, r);
            assert_eq!(c & INSPECTOR_BIT, 0);
            assert_ne!(c & HIERARCHY_COLLAPSE_BIT, 0);
            assert_eq!(decode_hierarchy_collapse_binding(c), Some(idx));
            assert_eq!(decode_hierarchy_binding(c), None);
            assert_eq!(decode_inspector_binding(c), None);
        }
        assert_eq!(decode_hierarchy_collapse_binding(0), None);
        assert_eq!(
            decode_hierarchy_collapse_binding(HIERARCHY_COLLAPSE_BIT),
            None,
            "zero payload with HIERARCHY_COLLAPSE_BIT must fail closed"
        );
        assert_eq!(
            decode_hierarchy_collapse_binding(action_binding(ACTION_OPEN_ROOT)),
            None
        );
        assert_eq!(
            decode_hierarchy_collapse_binding(comp_header_binding(0, COMP_HEADER_COLLAPSE)),
            None
        );
    }

    #[test]
    fn duplicate_component_slots_produce_distinct_bindings() {
        let light0_range = comp_field_binding(0, 1, 0);
        let light1_range = comp_field_binding(1, 1, 0);
        assert_ne!(light0_range, light1_range);

        let d0 = decode_inspector_binding(light0_range).expect("decode 0");
        let d1 = decode_inspector_binding(light1_range).expect("decode 1");
        assert_eq!(d0.section, InspectorSection::ComponentField);
        assert_eq!(d0.comp_slot, 0);
        assert_eq!(d0.field_idx, 1);
        assert_eq!(d0.sub_slot, 0);
        assert_eq!(d1.comp_slot, 1);
        assert_eq!(d1.field_idx, 1);
    }

    #[test]
    fn attach_browser_category_and_kind_bindings_roundtrip() {
        let cat = attach_category_binding(3);
        let dec = decode_inspector_binding(cat).expect("cat");
        assert_eq!(dec.section, InspectorSection::ChromeAction);
        assert_eq!(dec.field_idx, ACTION_ATTACH_SELECT_CATEGORY);
        assert_eq!(dec.sub_slot, 3);
        assert_eq!(decode_attach_category_slot(cat), Some(3));
        assert_eq!(
            decode_attach_category_slot(encode_inspector_binding(
                InspectorSection::ChromeAction,
                1,
                ACTION_ATTACH_SELECT_CATEGORY,
                3,
            )),
            None,
            "non-zero comp_slot must fail closed for category binding"
        );

        let kind = attach_kind_binding(7);
        assert_eq!(decode_attach_kind_disc(kind), Some(7));
        assert_eq!(
            decode_attach_kind_disc(encode_inspector_binding(
                InspectorSection::ChromeAction,
                1,
                ACTION_ATTACH_KIND_BASE + 7,
                0,
            )),
            None,
            "non-zero comp_slot must fail closed for kind binding"
        );
        assert_eq!(
            decode_attach_kind_disc(encode_inspector_binding(
                InspectorSection::ChromeAction,
                0,
                ACTION_ATTACH_KIND_BASE + 7,
                1,
            )),
            None,
            "non-zero sub_slot must fail closed for kind binding"
        );
        assert_eq!(
            decode_attach_kind_disc(action_binding(ACTION_TOGGLE_ATTACH_MENU)),
            None
        );
        assert_eq!(
            decode_attach_kind_disc(action_binding(ACTION_ATTACH_KIND_BASE)),
            Some(0)
        );
        assert_eq!(decode_attach_kind_disc(attach_kind_binding(0)), Some(0));
    }

    #[test]
    fn component_header_and_slot_attr_roundtrip() {
        let collapse = comp_header_binding(3, COMP_HEADER_COLLAPSE);
        let enabled = comp_header_binding(3, COMP_HEADER_ENABLED);
        let remove = comp_header_binding(3, COMP_HEADER_REMOVE);
        assert_ne!(collapse, enabled);
        assert_ne!(enabled, remove);

        let dec = decode_inspector_binding(remove).expect("decode remove");
        assert_eq!(dec.section, InspectorSection::ComponentHeader);
        assert_eq!(dec.comp_slot, 3);
        assert_eq!(dec.sub_slot, COMP_HEADER_REMOVE);

        let pos_y = slot_attr_binding(SLOT_ATTR_POS, 1);
        let dec_pos = decode_inspector_binding(pos_y).expect("decode pos_y");
        assert_eq!(dec_pos.section, InspectorSection::SlotAttr);
        assert_eq!(dec_pos.field_idx, SLOT_ATTR_POS);
        assert_eq!(dec_pos.sub_slot, 1);
    }
}
