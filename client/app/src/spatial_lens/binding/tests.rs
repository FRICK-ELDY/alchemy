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
fn duplicate_component_slots_produce_distinct_bindings() -> Result<(), String> {
    let light0_range = comp_field_binding(0, 1, 0);
    let light1_range = comp_field_binding(1, 1, 0);
    assert_ne!(light0_range, light1_range);

    let d0 = decode_inspector_binding(light0_range).ok_or_else(|| "decode 0".to_owned())?;
    let d1 = decode_inspector_binding(light1_range).ok_or_else(|| "decode 1".to_owned())?;
    assert_eq!(d0.section, InspectorSection::ComponentField);
    assert_eq!(d0.comp_slot, 0);
    assert_eq!(d0.field_idx, 1);
    assert_eq!(d0.sub_slot, 0);
    assert_eq!(d1.comp_slot, 1);
    assert_eq!(d1.field_idx, 1);
    Ok(())
}

#[test]
fn attach_browser_category_and_kind_bindings_roundtrip() -> Result<(), String> {
    let cat = attach_category_binding(3);
    let dec = decode_inspector_binding(cat).ok_or_else(|| "cat".to_owned())?;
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
    Ok(())
}

#[test]
fn component_header_and_slot_attr_roundtrip() -> Result<(), String> {
    let collapse = comp_header_binding(3, COMP_HEADER_COLLAPSE);
    let enabled = comp_header_binding(3, COMP_HEADER_ENABLED);
    let remove = comp_header_binding(3, COMP_HEADER_REMOVE);
    assert_ne!(collapse, enabled);
    assert_ne!(enabled, remove);

    let dec = decode_inspector_binding(remove).ok_or_else(|| "decode remove".to_owned())?;
    assert_eq!(dec.section, InspectorSection::ComponentHeader);
    assert_eq!(dec.comp_slot, 3);
    assert_eq!(dec.sub_slot, COMP_HEADER_REMOVE);

    let pos_y = slot_attr_binding(SLOT_ATTR_POS, 1);
    let dec_pos = decode_inspector_binding(pos_y).ok_or_else(|| "decode pos_y".to_owned())?;
    assert_eq!(dec_pos.section, InspectorSection::SlotAttr);
    assert_eq!(dec_pos.field_idx, SLOT_ATTR_POS);
    assert_eq!(dec_pos.sub_slot, 1);
    Ok(())
}

#[test]
fn formula_completion_and_template_bindings_roundtrip() {
    let pick = formula_completion_binding(4);
    assert_eq!(decode_formula_completion_index(pick), Some(4));
    assert_eq!(decode_formula_template_index(pick), None);

    let tmpl = formula_template_binding(2);
    assert_eq!(decode_formula_template_index(tmpl), Some(2));
    assert_eq!(decode_formula_completion_index(tmpl), None);

    // Non-zero comp_slot must fail closed.
    let bad = encode_inspector_binding(
        InspectorSection::ChromeAction,
        1,
        ACTION_FORMULA_COMPLETION_PICK,
        0,
    );
    assert_eq!(decode_formula_completion_index(bad), None);
}
