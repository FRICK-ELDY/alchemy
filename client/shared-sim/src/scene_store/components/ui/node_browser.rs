//! `NodeBrowser` component specification (`UI` category, band `4100..=4199` · s-1059).
//!
//! Guarantees:
//! - Defines `Domain` (`4100`: `0 = Formula`, `1 = Shader`) and `CategoryHash` (`4101`: `u32`
//!   FNV-1a hash of the active category path, `0` = root) so a shared room `SceneStore` Slot
//!   (`ObjectRoot` + `Canvas` + driven `BoxCollider` + `Grabbable` + `NodeBrowser`) represents a
//!   live spatial node browser panel analogous to [`ComponentKind::SceneInspector`].
//! - Rejects unknown `NODE_BROWSER_DOMAIN` enum values fail-closed in both `validate` and
//!   `wire_decode`.
//!
//! Non-guarantees:
//! - Ring 2 summary bit projection (`arena_summary_bit = None`).
//! - Room permission enforcement (enforced by `host-server` via `OPERATE_INSPECTOR`).

use alchemy_protocol::{edit_field_id, node_browser_domain};

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_u32_prop, encode_u32_prop, validate_any_u32, ComponentCategory, ComponentSpec,
    FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

fn validate_node_browser_domain(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(d) if node_browser_domain::is_valid(*d))
}

fn decode_node_browser_domain(bytes: &[u8]) -> Option<PropValue> {
    let val = decode_u32_prop(bytes)?;
    validate_node_browser_domain(&val).then_some(val)
}

/// Sparse field specifications for [`ComponentKind::NodeBrowser`].
pub static NODE_BROWSER_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::NODE_BROWSER_DOMAIN,
        label: "Domain",
        kind: FieldValueKind::U32Enum {
            labels: &["Formula", "Shader"],
        },
        default_value: || PropValue::U32(node_browser_domain::FORMULA),
        validate: validate_node_browser_domain,
        wire_encode: encode_u32_prop,
        wire_decode: decode_node_browser_domain,
    },
    FieldSpec {
        field_id: edit_field_id::NODE_BROWSER_CATEGORY_HASH,
        label: "Category Hash",
        kind: FieldValueKind::U32Range {
            min: 0,
            max: u32::MAX,
        },
        default_value: || PropValue::U32(0),
        validate: validate_any_u32,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::NodeBrowser`].
pub static NODE_BROWSER_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::NodeBrowser,
    title: "NodeBrowser",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI"],
    arena_summary_bit: None,
    fields: NODE_BROWSER_FIELD_SPECS,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_store::components::lookup_field_spec;

    #[test]
    fn node_browser_spec_registration_and_band() {
        assert_eq!(ComponentKind::NodeBrowser.as_u16(), 41);
        assert_eq!(
            ComponentKind::from_u16(41),
            Some(ComponentKind::NodeBrowser)
        );
        let spec = ComponentSpec::lookup(ComponentKind::NodeBrowser);
        assert_eq!(spec.title, "NodeBrowser");
        assert_eq!(spec.role, ComponentRole::Ui);
        assert_eq!(spec.category, ComponentCategory::UI);
        assert_eq!(spec.category_path, &["UI"]);
        assert_eq!(spec.arena_summary_bit, None);
        assert_eq!(spec.fields.len(), 2);

        let domain_spec = match lookup_field_spec(edit_field_id::NODE_BROWSER_DOMAIN) {
            Some(s) => s,
            None => panic!("NODE_BROWSER_DOMAIN must be registered"),
        };
        assert_eq!(
            (domain_spec.default_value)(),
            PropValue::U32(node_browser_domain::FORMULA)
        );
        let hash_spec = match lookup_field_spec(edit_field_id::NODE_BROWSER_CATEGORY_HASH) {
            Some(s) => s,
            None => panic!("NODE_BROWSER_CATEGORY_HASH must be registered"),
        };
        assert_eq!((hash_spec.default_value)(), PropValue::U32(0));
    }

    #[test]
    fn node_browser_domain_rejects_invalid_values_fail_closed() {
        let domain_spec = match lookup_field_spec(edit_field_id::NODE_BROWSER_DOMAIN) {
            Some(s) => s,
            None => panic!("NODE_BROWSER_DOMAIN must be registered"),
        };
        for valid in [node_browser_domain::FORMULA, node_browser_domain::SHADER] {
            let val = PropValue::U32(valid);
            assert!((domain_spec.validate)(&val));
            let encoded = match (domain_spec.wire_encode)(&val) {
                Some(b) => b,
                None => panic!("valid domain {valid} must encode"),
            };
            assert_eq!((domain_spec.wire_decode)(&encoded), Some(val));
        }
        for invalid in [2u32, 3, 99, u32::MAX] {
            let val = PropValue::U32(invalid);
            assert!(
                !(domain_spec.validate)(&val),
                "invalid domain {invalid} must fail validate"
            );
            assert_eq!(
                (domain_spec.wire_decode)(&invalid.to_le_bytes()),
                None,
                "invalid domain {invalid} must fail wire_decode"
            );
        }
        assert_eq!((domain_spec.wire_decode)(&[0, 1]), None);
    }
}
