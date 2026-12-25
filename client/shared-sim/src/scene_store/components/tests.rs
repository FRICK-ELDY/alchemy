use std::collections::HashSet;

use alchemy_protocol::{
    edit_field_id, encode_color_rgba, encode_f32, encode_f32x3, encode_flags, known_field_id,
};

use super::super::PropValue;
use super::*;

#[test]
fn component_kind_u16_roundtrip_and_unique_dense_indices() {
    let kinds = [
        ComponentKind::Material,
        ComponentKind::Light,
        ComponentKind::Logic,
        ComponentKind::ObjectRoot,
        ComponentKind::Grabbable,
        ComponentKind::BoxMesh,
        ComponentKind::MeshRenderer,
        ComponentKind::BoxCollider,
        ComponentKind::SphereMesh,
        ComponentKind::SphereCollider,
        ComponentKind::Canvas,
        ComponentKind::RectTransform,
        ComponentKind::VerticalLayout,
        ComponentKind::Image,
        ComponentKind::Text,
        ComponentKind::Button,
        ComponentKind::RigidBody,
        ComponentKind::QuadMesh,
        ComponentKind::StaticMesh,
        ComponentKind::HorizontalLayout,
        ComponentKind::LayoutElement,
        ComponentKind::Mask,
        ComponentKind::Checkbox,
        ComponentKind::Slider,
        ComponentKind::ScrollRect,
        ComponentKind::InteractionBlock,
        ComponentKind::OutlinedArc,
        ComponentKind::ArcLayout,
        ComponentKind::SceneInspector,
        ComponentKind::ContextRadialRoot,
        ComponentKind::FormulaRoot,
        ComponentKind::FormulaNode,
        ComponentKind::ConeMesh,
        ComponentKind::ConeCollider,
        ComponentKind::DevTool,
        ComponentKind::ShaderRoot,
        ComponentKind::ShaderNode,
        ComponentKind::Texture2D,
        ComponentKind::LilToonMaterial,
        ComponentKind::FluxTool,
        ComponentKind::NodeBrowser,
        ComponentKind::TextField,
        ComponentKind::ModalOverlay,
        ComponentKind::GridLayout,
        ComponentKind::ContentSizeFitter,
        ComponentKind::AvatarRoot,
        ComponentKind::AvatarWearer,
        ComponentKind::PlanarMirror,
    ];
    assert_eq!(kinds.len(), ComponentKind::COUNT);
    assert_eq!(ALL_COMPONENT_SPECS.len(), ComponentKind::COUNT);

    let mut seen_discs = HashSet::new();
    let mut seen_indices = HashSet::new();
    for (pos, &spec) in ALL_COMPONENT_SPECS.iter().enumerate() {
        let kind = spec.kind;
        assert_eq!(ComponentKind::from_u16(kind.as_u16()), Some(kind));
        assert_eq!(kind.index(), pos);
        assert!(kind.index() < ComponentKind::COUNT);
        assert!(
            seen_discs.insert(kind.as_u16()),
            "duplicate discriminant {}",
            kind.as_u16()
        );
        assert!(
            seen_indices.insert(kind.index()),
            "duplicate dense index {}",
            kind.index()
        );
        assert_eq!(ComponentSpec::lookup(kind).kind, kind);
        assert_eq!(
            kind.arena_summary_bit(),
            ComponentSpec::lookup(kind).arena_summary_bit
        );
    }
    for kind in kinds {
        assert!(seen_discs.contains(&kind.as_u16()));
    }
    assert_eq!(ComponentKind::from_u16(0), None);
    assert_eq!(
        ComponentKind::from_u16(29),
        Some(ComponentKind::SceneInspector)
    );
    assert_eq!(
        ComponentKind::from_u16(30),
        Some(ComponentKind::ContextRadialRoot)
    );
    assert_eq!(
        ComponentKind::from_u16(31),
        Some(ComponentKind::FormulaRoot)
    );
    assert_eq!(
        ComponentKind::from_u16(32),
        Some(ComponentKind::FormulaNode)
    );
    assert_eq!(ComponentKind::from_u16(33), Some(ComponentKind::ConeMesh));
    assert_eq!(
        ComponentKind::from_u16(34),
        Some(ComponentKind::ConeCollider)
    );
    assert_eq!(ComponentKind::from_u16(35), Some(ComponentKind::DevTool));
    assert_eq!(ComponentKind::from_u16(36), Some(ComponentKind::ShaderRoot));
    assert_eq!(ComponentKind::from_u16(37), Some(ComponentKind::ShaderNode));
    assert_eq!(ComponentKind::from_u16(38), Some(ComponentKind::Texture2D));
    assert_eq!(
        ComponentKind::from_u16(39),
        Some(ComponentKind::LilToonMaterial)
    );
    assert_eq!(ComponentKind::from_u16(40), Some(ComponentKind::FluxTool));
    assert_eq!(
        ComponentKind::from_u16(41),
        Some(ComponentKind::NodeBrowser)
    );
    assert_eq!(ComponentKind::from_u16(42), Some(ComponentKind::TextField));
    assert_eq!(
        ComponentKind::from_u16(43),
        Some(ComponentKind::ModalOverlay)
    );
    assert_eq!(ComponentKind::from_u16(44), Some(ComponentKind::GridLayout));
    assert_eq!(
        ComponentKind::from_u16(45),
        Some(ComponentKind::ContentSizeFitter)
    );
    assert_eq!(ComponentKind::from_u16(46), Some(ComponentKind::AvatarRoot));
    assert_eq!(
        ComponentKind::from_u16(47),
        Some(ComponentKind::AvatarWearer)
    );
    assert_eq!(
        ComponentKind::from_u16(48),
        Some(ComponentKind::PlanarMirror)
    );
    assert_eq!(ComponentKind::from_u16(49), None);
    assert_eq!(ComponentKind::from_u16(99), None);
}

#[test]
fn host_quarantine_accepts_new_kinds_rejects_unknown() {
    // Mirrors host `ComponentKind::from_u16` fail-closed gate (edit AttachComponent).
    for kind in [
        ComponentKind::ObjectRoot,
        ComponentKind::Grabbable,
        ComponentKind::BoxMesh,
        ComponentKind::MeshRenderer,
        ComponentKind::BoxCollider,
        ComponentKind::SphereMesh,
        ComponentKind::SphereCollider,
        ComponentKind::Canvas,
        ComponentKind::RectTransform,
        ComponentKind::VerticalLayout,
        ComponentKind::Image,
        ComponentKind::Text,
        ComponentKind::Button,
        ComponentKind::RigidBody,
        ComponentKind::QuadMesh,
        ComponentKind::StaticMesh,
        ComponentKind::HorizontalLayout,
        ComponentKind::LayoutElement,
        ComponentKind::Mask,
        ComponentKind::Checkbox,
        ComponentKind::Slider,
        ComponentKind::ScrollRect,
        ComponentKind::InteractionBlock,
        ComponentKind::OutlinedArc,
        ComponentKind::ArcLayout,
        ComponentKind::SceneInspector,
        ComponentKind::ContextRadialRoot,
        ComponentKind::FormulaRoot,
        ComponentKind::FormulaNode,
        ComponentKind::ConeMesh,
        ComponentKind::ConeCollider,
        ComponentKind::DevTool,
        ComponentKind::ShaderRoot,
        ComponentKind::ShaderNode,
        ComponentKind::Texture2D,
        ComponentKind::LilToonMaterial,
        ComponentKind::FluxTool,
    ] {
        assert!(ComponentKind::from_u16(kind.as_u16()).is_some());
    }
    assert!(ComponentKind::from_u16(0).is_none());
    assert!(ComponentKind::from_u16(u16::MAX).is_none());
}

#[test]
fn w1_mesh_renderer_owns_mesh_render_summary_bits() {
    assert_eq!(ComponentKind::Material.arena_summary_bit(), None);
    assert_eq!(
        ComponentSpec::lookup(ComponentKind::Material).arena_summary_bit,
        None
    );
    assert_eq!(
        ComponentKind::MeshRenderer.arena_summary_bit(),
        Some(crate::sim_arena::COMP_MESH_RENDER)
    );
    assert_eq!(
        ComponentKind::BoxCollider.arena_summary_bit(),
        Some(crate::sim_arena::COMP_COLLIDER)
    );
    assert_eq!(
        ComponentKind::Grabbable.arena_summary_bit(),
        Some(crate::sim_arena::COMP_GRABBABLE)
    );
    assert_eq!(ComponentKind::ObjectRoot.arena_summary_bit(), None);
    assert_eq!(ComponentKind::BoxMesh.arena_summary_bit(), None);
    assert_eq!(ComponentKind::SphereMesh.arena_summary_bit(), None);
    assert_eq!(
        ComponentKind::SphereCollider.arena_summary_bit(),
        Some(crate::sim_arena::COMP_COLLIDER)
    );
    assert_eq!(
        ComponentKind::RigidBody.arena_summary_bit(),
        Some(crate::sim_arena::COMP_RIGID_BODY)
    );
    assert_eq!(
        ComponentSpec::lookup(ComponentKind::RigidBody).arena_summary_bit,
        Some(crate::sim_arena::COMP_RIGID_BODY)
    );
    assert_eq!(
        ComponentSpec::lookup(ComponentKind::MeshRenderer).arena_summary_bit,
        Some(crate::sim_arena::COMP_MESH_RENDER)
    );
    assert_eq!(
        ComponentSpec::lookup(ComponentKind::BoxCollider).arena_summary_bit,
        Some(crate::sim_arena::COMP_COLLIDER)
    );
    assert_eq!(
        ComponentSpec::lookup(ComponentKind::Grabbable).arena_summary_bit,
        Some(crate::sim_arena::COMP_GRABBABLE)
    );
}

#[test]
fn category_lists_kinds_including_legacy() {
    let listed = categories_with_component_specs();
    let titles: Vec<&str> = listed.iter().map(|(c, _)| c.title()).collect();
    assert_eq!(
        titles,
        vec![
            "Assets",
            "Rendering",
            "Physics",
            "Interaction",
            "Data",
            "World",
            "UI",
            "Uncategorized",
        ]
    );

    let assets: Vec<_> = component_specs_in_category(ComponentCategory::Assets)
        .iter()
        .map(|s| (s.kind, s.title))
        .collect();
    assert_eq!(
        assets,
        vec![
            (ComponentKind::Material, "PBS Metallic"),
            (ComponentKind::BoxMesh, "BoxMesh"),
            (ComponentKind::SphereMesh, "SphereMesh"),
            (ComponentKind::QuadMesh, "QuadMesh"),
            (ComponentKind::StaticMesh, "StaticMesh"),
            (ComponentKind::ConeMesh, "ConeMesh"),
            (ComponentKind::ShaderRoot, "ShaderRoot"),
            (ComponentKind::ShaderNode, "ShaderNode"),
            (ComponentKind::Texture2D, "Texture2D"),
            (ComponentKind::LilToonMaterial, "lilToon"),
        ]
    );
    assert_eq!(
        component_specs_in_category(ComponentCategory::World)[0].kind,
        ComponentKind::Light
    );
    assert_eq!(
        component_specs_in_category(ComponentCategory::Uncategorized)[0].kind,
        ComponentKind::Logic
    );
    assert_eq!(
        component_specs_in_category(ComponentCategory::Rendering)[0].kind,
        ComponentKind::MeshRenderer
    );
    let physics: Vec<_> = component_specs_in_category(ComponentCategory::Physics)
        .iter()
        .map(|s| s.kind)
        .collect();
    assert_eq!(
        physics,
        vec![
            ComponentKind::BoxCollider,
            ComponentKind::SphereCollider,
            ComponentKind::RigidBody,
            ComponentKind::ConeCollider,
        ]
    );
    assert_eq!(
        component_specs_in_category(ComponentCategory::Interaction)[0].kind,
        ComponentKind::Grabbable
    );
    assert_eq!(
        component_specs_in_category(ComponentCategory::Data)[0].kind,
        ComponentKind::ObjectRoot
    );
    assert_eq!(ALL_COMPONENT_SPECS.len(), ComponentKind::COUNT);
}

#[test]
fn category_paths_are_non_empty_and_aligned_with_legacy_category() {
    for &spec in ALL_COMPONENT_SPECS {
        assert!(
            !spec.category_path.is_empty(),
            "empty category_path on {:?}",
            spec.kind
        );
        for &seg in spec.category_path {
            assert!(
                !seg.is_empty(),
                "empty category_path segment on {:?}",
                spec.kind
            );
        }
        assert_eq!(
            spec.category_path[0],
            spec.category.title(),
            "category_path root mismatch on {:?}",
            spec.kind
        );
    }

    assert_eq!(
        MATERIAL_COMPONENT_SPEC.category_path,
        &["Assets", "Materials"]
    );
    assert_eq!(
        BOX_MESH_COMPONENT_SPEC.category_path,
        &["Assets", "Procedural Meshes"]
    );
    assert_eq!(
        SPHERE_MESH_COMPONENT_SPEC.category_path,
        &["Assets", "Procedural Meshes"]
    );
    assert_eq!(MESH_RENDERER_COMPONENT_SPEC.category_path, &["Rendering"]);
    assert_eq!(
        BOX_COLLIDER_COMPONENT_SPEC.category_path,
        &["Physics", "Colliders"]
    );
    assert_eq!(
        SPHERE_COLLIDER_COMPONENT_SPEC.category_path,
        &["Physics", "Colliders"]
    );
    assert_eq!(
        RIGID_BODY_COMPONENT_SPEC.category_path,
        &["Physics", "Dynamics"]
    );
    assert_eq!(GRABBABLE_COMPONENT_SPEC.category_path, &["Interaction"]);
    assert_eq!(
        DEV_TOOL_COMPONENT_SPEC.category_path,
        &["Interaction", "Tools"]
    );
    assert_eq!(OBJECT_ROOT_COMPONENT_SPEC.category_path, &["Data"]);
    assert_eq!(LIGHT_COMPONENT_SPEC.category_path, &["World"]);
    assert_eq!(LOGIC_COMPONENT_SPEC.category_path, &["Uncategorized"]);
}

#[test]
fn field_ids_are_unique_and_respect_numbering_bands() {
    let mut seen_field_ids = HashSet::new();

    for field in NODE_FIELD_SPECS {
        assert!(
            seen_field_ids.insert(field.field_id),
            "duplicate node field_id {}",
            field.field_id
        );
        assert!(
            edit_field_id::is_legacy_frozen(field.field_id),
            "node field_id {} must lie in frozen 1..=99 band",
            field.field_id
        );
        // `HALF_EXTENT` / `PRIMITIVE_KIND` are definition-only sparse properties (intentionally
        // rejected by live `EditSetField` / `known_field_id`); all other node fields must match.
        let is_definition_only = matches!(
            field.field_id,
            edit_field_id::HALF_EXTENT | edit_field_id::PRIMITIVE_KIND
        );
        assert_eq!(
            known_field_id(field.field_id),
            !is_definition_only,
            "node field_id {} known_field_id mismatch",
            field.field_id
        );
    }

    for &comp in ALL_COMPONENT_SPECS {
        let disc = comp.kind.as_u16();
        assert!(disc >= 1, "component discriminant must be >= 1");
        for field in comp.fields {
            assert!(
                seen_field_ids.insert(field.field_id),
                "duplicate field_id {} on {:?}",
                field.field_id,
                comp.kind
            );
            assert!(
                known_field_id(field.field_id),
                "component field_id {} on {:?} must be accepted by alchemy_protocol::known_field_id",
                field.field_id,
                comp.kind
            );
            // Frozen 1..=99 band is permitted ONLY for the initial 8 kinds (disc 1..=8).
            // Any new component kind (disc >= 9) must allocate strictly in k*100..=k*100+99.
            let in_frozen_legacy = disc <= 8 && edit_field_id::is_legacy_frozen(field.field_id);
            let in_own_band = edit_field_id::is_in_component_band(disc, field.field_id);
            assert!(
                in_frozen_legacy || in_own_band,
                "field_id {} on {:?} (disc={disc}) violates numbering band (own band {}..={})",
                field.field_id,
                comp.kind,
                (disc as u32) * edit_field_id::COMPONENT_FIELD_STRIDE,
                (disc as u32) * edit_field_id::COMPONENT_FIELD_STRIDE
                    + edit_field_id::COMPONENT_FIELD_LOCAL_MAX
            );
        }
    }
}

#[test]
fn all_sparse_fields_are_registered_and_roundtrip_defaults() {
    let ids = [
        edit_field_id::FLAGS,
        edit_field_id::COLOR_RGBA,
        edit_field_id::MATERIAL_SHADER,
        edit_field_id::MATERIAL_METALLIC,
        edit_field_id::MATERIAL_ROUGHNESS,
        edit_field_id::MATERIAL_EMISSIVE_RGBA,
        edit_field_id::LIGHT_KIND,
        edit_field_id::LIGHT_COLOR_RGBA,
        edit_field_id::LIGHT_RANGE,
        edit_field_id::LIGHT_SPOT_ANGLES,
        edit_field_id::LOGIC_KIND,
        edit_field_id::LOGIC_SOURCE_ENTITY,
        edit_field_id::LOGIC_SOURCE_COMPONENT,
        edit_field_id::LOGIC_TARGET_ENTITY,
        edit_field_id::LOGIC_TARGET_COMPONENT,
        edit_field_id::LOGIC_TARGET_OP,
        edit_field_id::LOGIC_COMPARE_OP,
        edit_field_id::LOGIC_VALUE_A,
        edit_field_id::LOGIC_VALUE_B,
        edit_field_id::LOGIC_PULSE,
        edit_field_id::GRABBABLE_SCALABLE,
        edit_field_id::BOX_MESH_SIZE,
        edit_field_id::BOX_MESH_UV_SCALE,
        edit_field_id::MESH_RENDERER_MESH,
        edit_field_id::MESH_RENDERER_MATERIAL,
        edit_field_id::BOX_COLLIDER_SIZE,
        edit_field_id::BOX_COLLIDER_OFFSET,
        edit_field_id::SPHERE_MESH_RADIUS,
        edit_field_id::SPHERE_MESH_SEGMENTS,
        edit_field_id::SPHERE_COLLIDER_RADIUS,
        edit_field_id::RIGID_BODY_MOTION_TYPE,
        edit_field_id::RIGID_BODY_MASS,
        edit_field_id::RIGID_BODY_GRAVITY_SCALE,
        edit_field_id::RIGID_BODY_LINEAR_DAMPING,
        edit_field_id::UI_CANVAS_COLLIDER,
    ];
    for id in ids {
        let spec = lookup_field_spec(id).unwrap_or_else(|| panic!("missing FieldSpec {id}"));
        let def = spec.default_prop();
        assert!((spec.validate)(&def), "default must validate for {id}");
        let enc = spec
            .encode(&def)
            .unwrap_or_else(|| panic!("default encode failed for {id}"));
        let dec = spec
            .decode_and_validate(&enc)
            .unwrap_or_else(|| panic!("default roundtrip failed for {id}"));
        assert_eq!(dec, def);
    }
    // BLAKE3 is registered; empty default is intentionally not a valid 64-hex hash.
    let b3 = lookup_field_spec(edit_field_id::BLAKE3).expect("BLAKE3 spec");
    let hex = "a".repeat(64);
    assert_eq!(
        b3.decode_and_validate(hex.as_bytes()),
        Some(PropValue::Bytes(hex.into_bytes()))
    );
    assert_eq!(b3.decode_and_validate(b"not-a-hash"), None);

    // HALF_EXTENT is registered; 0.0 default is intentionally not a box (>0.0 required; S12).
    let he = lookup_field_spec(edit_field_id::HALF_EXTENT).expect("HALF_EXTENT spec");
    assert_eq!(
        he.decode_and_validate(&encode_f32(0.25)),
        Some(PropValue::F32(0.25))
    );
    assert_eq!(he.decode_and_validate(&encode_f32(0.0)), None);
    assert_eq!(he.decode_and_validate(&encode_f32(-0.5)), None);
}

#[test]
fn range_validation_rejects_out_of_bounds() {
    let shader = lookup_field_spec(edit_field_id::MATERIAL_SHADER).unwrap();
    assert!(shader.decode_and_validate(&encode_flags(1)).is_some());
    assert!(shader.decode_and_validate(&encode_flags(2)).is_none());

    let metallic = lookup_field_spec(edit_field_id::MATERIAL_METALLIC).unwrap();
    assert!(metallic.decode_and_validate(&encode_f32(0.5)).is_some());
    assert!(metallic.decode_and_validate(&encode_f32(-0.01)).is_none());
    assert!(metallic.decode_and_validate(&encode_f32(1.01)).is_none());

    let roughness = lookup_field_spec(edit_field_id::MATERIAL_ROUGHNESS).unwrap();
    assert!(roughness.decode_and_validate(&encode_f32(0.04)).is_some());
    assert!(roughness.decode_and_validate(&encode_f32(0.03)).is_none());

    let range = lookup_field_spec(edit_field_id::LIGHT_RANGE).unwrap();
    assert!(range.decode_and_validate(&encode_f32(0.1)).is_some());
    assert!(range.decode_and_validate(&encode_f32(0.0)).is_none());
    assert!(range.decode_and_validate(&encode_f32(-5.0)).is_none());

    let spot = lookup_field_spec(edit_field_id::LIGHT_SPOT_ANGLES).unwrap();
    assert!(spot
        .decode_and_validate(&encode_color_rgba([0.9, 0.8, 0.0, 0.0]))
        .is_some());
    assert!(spot
        .decode_and_validate(&encode_color_rgba([0.7, 0.8, 0.0, 0.0]))
        .is_none());

    let size = lookup_field_spec(edit_field_id::BOX_MESH_SIZE).unwrap();
    assert!(size
        .decode_and_validate(&encode_f32x3([0.5, 0.5, 0.5]))
        .is_some());
    assert!(size
        .decode_and_validate(&encode_f32x3([0.0, 0.5, 0.5]))
        .is_none());
    assert!(size
        .decode_and_validate(&encode_f32x3([-1.0, 0.5, 0.5]))
        .is_none());

    let collider = lookup_field_spec(edit_field_id::BOX_COLLIDER_SIZE).unwrap();
    assert!(collider
        .decode_and_validate(&encode_f32x3([1.0, 2.0, 3.0]))
        .is_some());
    assert!(collider
        .decode_and_validate(&encode_f32x3([1.0, 0.0, 3.0]))
        .is_none());

    // s-772: SphereMesh & SphereCollider field validation (fail-closed on <= 0, non-finite, out-of-range enum).
    for fid in [
        edit_field_id::SPHERE_MESH_RADIUS,
        edit_field_id::SPHERE_COLLIDER_RADIUS,
    ] {
        let radius = lookup_field_spec(fid).unwrap();
        assert_eq!(
            radius.decode_and_validate(&encode_f32(0.75)),
            Some(PropValue::F32(0.75))
        );
        assert!(radius.decode_and_validate(&encode_f32(0.0)).is_none());
        assert!(radius.decode_and_validate(&encode_f32(-0.5)).is_none());
        assert!(radius.decode_and_validate(&encode_f32(f32::NAN)).is_none());
        assert!(radius
            .decode_and_validate(&encode_f32(f32::INFINITY))
            .is_none());
        assert!(radius
            .decode_and_validate(&encode_f32(f32::NEG_INFINITY))
            .is_none());
        assert!(radius.decode_and_validate(&[0u8; 3]).is_none());
    }
    let segments = lookup_field_spec(edit_field_id::SPHERE_MESH_SEGMENTS).unwrap();
    for valid_preset in 0..=2u32 {
        assert_eq!(
            segments.decode_and_validate(&encode_flags(valid_preset)),
            Some(PropValue::U32(valid_preset))
        );
    }
    assert!(segments.decode_and_validate(&encode_flags(3)).is_none());
    assert!(segments
        .decode_and_validate(&encode_flags(u32::MAX))
        .is_none());
    assert!(segments.decode_and_validate(&[0u8; 2]).is_none());
}

#[test]
fn component_roles_cover_all_registered_kinds_and_ref_filters() {
    let expected = [
        (ComponentKind::BoxMesh, ComponentRole::Mesh),
        (ComponentKind::SphereMesh, ComponentRole::Mesh),
        (ComponentKind::Material, ComponentRole::Material),
        (ComponentKind::MeshRenderer, ComponentRole::Renderer),
        (ComponentKind::BoxCollider, ComponentRole::Collider),
        (ComponentKind::SphereCollider, ComponentRole::Collider),
        (ComponentKind::Grabbable, ComponentRole::Grab),
        (ComponentKind::Light, ComponentRole::Light),
        (ComponentKind::Logic, ComponentRole::Logic),
        (ComponentKind::ObjectRoot, ComponentRole::Marker),
        (ComponentKind::Canvas, ComponentRole::Ui),
        (ComponentKind::RectTransform, ComponentRole::Ui),
        (ComponentKind::VerticalLayout, ComponentRole::Ui),
        (ComponentKind::Image, ComponentRole::Ui),
        (ComponentKind::Text, ComponentRole::Ui),
        (ComponentKind::Button, ComponentRole::Ui),
        (ComponentKind::RigidBody, ComponentRole::PhysicsBody),
        (ComponentKind::QuadMesh, ComponentRole::Mesh),
        (ComponentKind::StaticMesh, ComponentRole::Mesh),
        (ComponentKind::HorizontalLayout, ComponentRole::Ui),
        (ComponentKind::LayoutElement, ComponentRole::Ui),
        (ComponentKind::Mask, ComponentRole::Ui),
        (ComponentKind::Checkbox, ComponentRole::Ui),
        (ComponentKind::Slider, ComponentRole::Ui),
        (ComponentKind::ScrollRect, ComponentRole::Ui),
        (ComponentKind::InteractionBlock, ComponentRole::Ui),
        (ComponentKind::OutlinedArc, ComponentRole::Ui),
        (ComponentKind::ArcLayout, ComponentRole::Ui),
        (ComponentKind::SceneInspector, ComponentRole::Ui),
        (ComponentKind::ContextRadialRoot, ComponentRole::Marker),
        (ComponentKind::FormulaRoot, ComponentRole::Logic),
        (ComponentKind::FormulaNode, ComponentRole::Logic),
        (ComponentKind::ConeMesh, ComponentRole::Mesh),
        (ComponentKind::ConeCollider, ComponentRole::Collider),
        (ComponentKind::DevTool, ComponentRole::Marker),
        (ComponentKind::ShaderRoot, ComponentRole::Shader),
        (ComponentKind::ShaderNode, ComponentRole::Shader),
        (ComponentKind::Texture2D, ComponentRole::Texture),
        (ComponentKind::LilToonMaterial, ComponentRole::Material),
        (ComponentKind::FluxTool, ComponentRole::Marker),
        (ComponentKind::NodeBrowser, ComponentRole::Ui),
        (ComponentKind::TextField, ComponentRole::Ui),
        (ComponentKind::ModalOverlay, ComponentRole::Ui),
        (ComponentKind::GridLayout, ComponentRole::Ui),
        (ComponentKind::ContentSizeFitter, ComponentRole::Ui),
        (ComponentKind::AvatarRoot, ComponentRole::Avatar),
        (ComponentKind::AvatarWearer, ComponentRole::Avatar),
        (ComponentKind::PlanarMirror, ComponentRole::Marker),
    ];
    assert_eq!(expected.len(), ComponentKind::COUNT);
    for (kind, role) in expected {
        assert_eq!(kind.role(), role);
        assert_eq!(ComponentSpec::lookup(kind).role, role);
        assert!(component_specs_with_role(role)
            .iter()
            .any(|s| s.kind == kind));
    }
    for &role in ComponentRole::ALL {
        assert!(
            !component_specs_with_role(role).is_empty(),
            "role {role:?} should have at least one registered kind"
        );
    }

    let mr_mesh = lookup_field_spec(edit_field_id::MESH_RENDERER_MESH).unwrap();
    assert_eq!(
        mr_mesh.kind,
        FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Mesh),
        }
    );
    assert!(mr_mesh.kind.accepts_component_role(ComponentRole::Mesh));
    assert!(!mr_mesh.kind.accepts_component_role(ComponentRole::Material));
    assert!(!mr_mesh.kind.accepts_component_role(ComponentRole::Collider));

    let mr_mat = lookup_field_spec(edit_field_id::MESH_RENDERER_MATERIAL).unwrap();
    assert_eq!(
        mr_mat.kind,
        FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Material),
        }
    );
    assert!(mr_mat.kind.accepts_component_role(ComponentRole::Material));
    assert!(!mr_mat.kind.accepts_component_role(ComponentRole::Mesh));

    for fid in [
        edit_field_id::LOGIC_SOURCE_COMPONENT,
        edit_field_id::LOGIC_TARGET_COMPONENT,
    ] {
        let spec = lookup_field_spec(fid).unwrap();
        assert_eq!(spec.kind, FieldValueKind::ComponentRef { accepts: None });
        for &role in ComponentRole::ALL {
            assert!(
                spec.kind.accepts_component_role(role),
                "Logic ComponentRef {fid} must allow any role ({role:?})"
            );
        }
    }

    let non_ref = lookup_field_spec(edit_field_id::BOX_MESH_SIZE).unwrap();
    assert_eq!(non_ref.kind.component_ref_accepts(), None);
    assert!(!non_ref.kind.accepts_component_role(ComponentRole::Mesh));
}

#[test]
fn collider_asset_view_converts_to_tape_collider_shape() {
    use crate::tape::ColliderShape;

    let view = ColliderAssetView::Box {
        half_extents: [0.25, 0.75, 0.5],
        offset: [0.1, -0.2, 0.3],
    };
    assert!(view.is_valid());
    assert_eq!(view.bounding_half_extents(), [0.25, 0.75, 0.5]);
    assert_eq!(view.local_offset(), [0.1, -0.2, 0.3]);
    assert_eq!(view.uniform_half_extent(), 0.75);

    let exact: ColliderShape = view.into();
    assert_eq!(
        exact,
        ColliderShape::box_shape([0.25, 0.75, 0.5], [0.1, -0.2, 0.3])
    );
    assert_eq!(
        view.to_uniform_tape_collider_shape(),
        ColliderShape::box_shape([0.75, 0.75, 0.75], [0.1, -0.2, 0.3])
    );

    // Invalid extents (NaN / Inf / <= 0 on any axis) must fail closed on both Mesh and Collider views.
    for bad in [
        [f32::NAN, 0.5, 0.5],
        [0.5, f32::INFINITY, 0.5],
        [0.5, 0.5, f32::NEG_INFINITY],
        [0.0, 0.5, 0.5],
        [-1.0, 0.5, 0.5],
    ] {
        let bad_collider = ColliderAssetView::Box {
            half_extents: bad,
            offset: [0.0, 0.0, 0.0],
        };
        assert!(
            !bad_collider.is_valid(),
            "expected invalid collider {bad:?}"
        );
        assert_eq!(bad_collider.uniform_half_extent(), 0.0);
        assert_eq!(
            bad_collider.to_tape_collider_shape(),
            ColliderShape::default()
        );
        assert_eq!(
            bad_collider.to_uniform_tape_collider_shape(),
            ColliderShape::default()
        );

        let bad_mesh = MeshAssetView::Box {
            half_extents: bad,
            uv_scale: [1.0, 1.0, 1.0],
        };
        assert!(!bad_mesh.is_valid(), "expected invalid mesh {bad:?}");
        assert_eq!(bad_mesh.uniform_half_extent(), 0.0);
    }

    // s-883: non-finite BoxCollider offset must fail closed on ColliderAssetView.
    for bad_offset in [
        [f32::NAN, 0.0, 0.0],
        [0.0, f32::INFINITY, 0.0],
        [0.0, 0.0, f32::NEG_INFINITY],
    ] {
        let bad_off_col = ColliderAssetView::Box {
            half_extents: [0.5, 0.5, 0.5],
            offset: bad_offset,
        };
        assert!(
            !bad_off_col.is_valid(),
            "expected invalid offset {bad_offset:?}"
        );
        assert_eq!(bad_off_col.uniform_half_extent(), 0.0);
        assert_eq!(
            bad_off_col.to_tape_collider_shape(),
            ColliderShape::default()
        );
        assert_eq!(
            bad_off_col.to_uniform_tape_collider_shape(),
            ColliderShape::default()
        );
    }

    let bad_uv = MeshAssetView::Box {
        half_extents: [0.5, 0.5, 0.5],
        uv_scale: [1.0, f32::NAN, 1.0],
    };
    assert!(!bad_uv.is_valid());
    assert_eq!(bad_uv.uniform_half_extent(), 0.0);

    // s-772: Sphere ColliderAssetView & MeshAssetView conversions + fail-closed bounds.
    let sphere_col = ColliderAssetView::Sphere { radius: 0.75 };
    assert!(sphere_col.is_valid());
    assert_eq!(sphere_col.bounding_half_extents(), [0.75, 0.75, 0.75]);
    assert_eq!(sphere_col.uniform_half_extent(), 0.75);
    assert_eq!(sphere_col.corner_radius(), 0.75);
    let exact_sphere: ColliderShape = sphere_col.into();
    assert_eq!(exact_sphere, ColliderShape::sphere(0.75));
    assert_eq!(sphere_col.to_uniform_tape_collider_shape(), exact_sphere);

    let sphere_mesh = MeshAssetView::Sphere {
        radius: 1.25,
        segments: 24,
    };
    assert!(sphere_mesh.is_valid());
    assert_eq!(sphere_mesh.bounding_half_extents(), [1.25, 1.25, 1.25]);
    assert_eq!(sphere_mesh.uniform_half_extent(), 1.25);
    assert_eq!(sphere_mesh.corner_radius(), 1.25);

    for bad_r in [0.0, -0.5, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let bad_sc = ColliderAssetView::Sphere { radius: bad_r };
        assert!(!bad_sc.is_valid());
        assert_eq!(bad_sc.uniform_half_extent(), 0.0);
        assert_eq!(bad_sc.to_tape_collider_shape(), ColliderShape::default());
        assert_eq!(
            bad_sc.to_uniform_tape_collider_shape(),
            ColliderShape::default()
        );

        let bad_sm = MeshAssetView::Sphere {
            radius: bad_r,
            segments: 24,
        };
        assert!(!bad_sm.is_valid());
        assert_eq!(bad_sm.uniform_half_extent(), 0.0);
    }

    for bad_segs in [0, 1, 11, 13, 23, 25, 35, 37, u32::MAX] {
        let bad_sm = MeshAssetView::Sphere {
            radius: 0.5,
            segments: bad_segs,
        };
        assert!(!bad_sm.is_valid());
        assert_eq!(bad_sm.uniform_half_extent(), 0.0);
    }

    // s-812: QuadMesh MeshAssetView bounds & fail-closed validation.
    let quad_mesh = MeshAssetView::Quad {
        width: 40.0,
        depth: 10.0,
    };
    assert!(quad_mesh.is_valid());
    assert_eq!(quad_mesh.bounding_half_extents(), [20.0, 0.0, 5.0]);
    assert!((quad_mesh.uniform_half_extent() - 20.0).abs() < 1e-6);
    assert_eq!(quad_mesh.corner_radius(), 0.0);

    for (w, d) in [
        (0.0, 1.0),
        (1.0, 0.0),
        (-2.0, 1.0),
        (1.0, -2.0),
        (f32::NAN, 1.0),
        (1.0, f32::NAN),
        (f32::INFINITY, 1.0),
        (1.0, f32::NEG_INFINITY),
    ] {
        let bad_q = MeshAssetView::Quad { width: w, depth: d };
        assert!(!bad_q.is_valid());
        assert_eq!(bad_q.uniform_half_extent(), 0.0);
    }

    // s-814: StaticMesh MeshAssetView bounds & codec validation.
    let static_mesh = MeshAssetView::Static { blake3: [0xAB; 32] };
    assert!(static_mesh.is_valid());
    assert_eq!(static_mesh.bounding_half_extents(), [0.5, 0.5, 0.5]);
    assert!((static_mesh.uniform_half_extent() - 0.5).abs() < 1e-6);
    assert_eq!(static_mesh.corner_radius(), 0.0);

    let sm_field = lookup_field_spec(edit_field_id::STATIC_MESH_ASSET_URI).unwrap();
    assert_eq!(sm_field.kind, FieldValueKind::AssetUri);
    let uri = "alch://Assets.Example.ORG/blob/FA24848FA7B971718CE6E8DC9BD2D211808FD64E4DDF555FEB66D4F82EE1E72A";
    let decoded = sm_field
        .decode_and_validate(uri.as_bytes())
        .expect("valid federated URI");
    assert_eq!(
        decoded,
        PropValue::Bytes(
            b"alch://assets.example.org/blob/fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a"
                .to_vec()
        )
    );
    assert!((sm_field.validate)(&decoded));
    assert_eq!(
        sm_field.decode_and_validate(b""),
        Some(PropValue::Bytes(Vec::new()))
    );
    assert!(sm_field
        .decode_and_validate(b"https://example.org/mesh.glb")
        .is_none());
    assert!(sm_field
        .decode_and_validate(
            b"alch://localhost/blob/fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a"
        )
        .is_none());
}

#[test]
fn category_path_children_traverses_all_registered_specs_and_enforces_sub_slot_cap() {
    fn walk(prefix: &mut Vec<&'static str>, seen_kinds: &mut Vec<ComponentKind>) {
        let children = category_path_children(prefix);
        assert!(
            children.subcategories.len() <= MAX_CATEGORY_PATH_SUBCATEGORIES,
            "direct subcategories at {prefix:?} exceeded 4-bit sub_slot cap ({}): {:?}",
            MAX_CATEGORY_PATH_SUBCATEGORIES,
            children.subcategories
        );
        // Subcategories must be strictly sorted and deduplicated.
        for pair in children.subcategories.windows(2) {
            assert!(
                pair[0] < pair[1],
                "subcategories not strictly sorted at {prefix:?}: {:?}",
                children.subcategories
            );
        }
        // Components must be sorted by (title, kind.as_u16()).
        for pair in children.components.windows(2) {
            assert!(
                (pair[0].title, pair[0].kind.as_u16()) < (pair[1].title, pair[1].kind.as_u16()),
                "components not strictly sorted at {prefix:?}"
            );
        }
        for spec in &children.components {
            seen_kinds.push(spec.kind);
        }
        for &sub in &children.subcategories {
            prefix.push(sub);
            // Every listed subcategory must be non-empty (no empty categories).
            assert!(
                !category_path_children(prefix).is_empty(),
                "listed subcategory {prefix:?} must not be empty"
            );
            walk(prefix, seen_kinds);
            prefix.pop();
        }
    }

    let mut prefix = Vec::new();
    let mut seen = Vec::new();
    walk(&mut prefix, &mut seen);

    // Every registered ComponentKind must be reachable exactly once.
    assert_eq!(seen.len(), ALL_COMPONENT_SPECS.len());
    let unique: HashSet<_> = seen.iter().copied().collect();
    assert_eq!(unique.len(), ALL_COMPONENT_SPECS.len());

    // Spot-check multi-level Resonite paths.
    let root = category_path_children(&[]);
    assert!(root.components.is_empty());
    assert!(root.subcategories.contains(&"Assets"));
    assert!(root.subcategories.contains(&"Physics"));
    assert!(
        !root.subcategories.contains(&"Transform"),
        "empty Transform category must not appear"
    );

    let assets = category_path_children(&["Assets"]);
    assert_eq!(
        assets.subcategories,
        vec![
            "Materials",
            "Procedural Meshes",
            "Shaders",
            "Static Meshes",
            "Textures",
        ]
    );
    assert!(assets.components.is_empty());

    let static_meshes = category_path_children(&["Assets", "Static Meshes"]);
    assert!(static_meshes.subcategories.is_empty());
    assert_eq!(static_meshes.components.len(), 1);
    assert_eq!(static_meshes.components[0].kind, ComponentKind::StaticMesh);

    let proc_meshes = category_path_children(&["Assets", "Procedural Meshes"]);
    assert!(proc_meshes.subcategories.is_empty());
    assert_eq!(proc_meshes.components.len(), 4);
    assert_eq!(proc_meshes.components[0].kind, ComponentKind::BoxMesh);
    assert_eq!(proc_meshes.components[1].kind, ComponentKind::ConeMesh);
    assert_eq!(proc_meshes.components[2].kind, ComponentKind::QuadMesh);
    assert_eq!(proc_meshes.components[3].kind, ComponentKind::SphereMesh);

    let colliders = category_path_children(&["Physics", "Colliders"]);
    assert!(colliders.subcategories.is_empty());
    assert_eq!(colliders.components.len(), 3);
    assert_eq!(colliders.components[0].kind, ComponentKind::BoxCollider);
    assert_eq!(colliders.components[1].kind, ComponentKind::ConeCollider);
    assert_eq!(colliders.components[2].kind, ComponentKind::SphereCollider);

    let physics = category_path_children(&["Physics"]);
    assert_eq!(physics.subcategories, vec!["Colliders", "Dynamics"]);
    assert!(physics.components.is_empty());

    let dynamics = category_path_children(&["Physics", "Dynamics"]);
    assert!(dynamics.subcategories.is_empty());
    assert_eq!(dynamics.components.len(), 1);
    assert_eq!(dynamics.components[0].kind, ComponentKind::RigidBody);

    // Unknown prefix & empty-segment prefix fail closed to empty.
    assert!(category_path_children(&["NoSuchCategory"]).is_empty());
    assert!(category_path_children(&[""]).is_empty());
    assert!(category_path_children(&["Assets", ""]).is_empty());
}

#[test]
fn category_path_children_from_handles_mixed_level_ordering_empty_guards_and_cap_overflow() {
    static DIRECT_B: ComponentSpec = ComponentSpec {
        kind: ComponentKind::Grabbable,
        title: "ZetaDirect",
        category: ComponentCategory::Physics,
        category_path: &["Physics"],
        role: ComponentRole::Grab,
        arena_summary_bit: None,
        fields: &[],
    };
    static DIRECT_A: ComponentSpec = ComponentSpec {
        kind: ComponentKind::ObjectRoot,
        title: "AlphaDirect",
        category: ComponentCategory::Physics,
        category_path: &["Physics"],
        role: ComponentRole::Marker,
        arena_summary_bit: None,
        fields: &[],
    };
    static SUB_COLLIDER: ComponentSpec = ComponentSpec {
        kind: ComponentKind::BoxCollider,
        title: "BoxCollider",
        category: ComponentCategory::Physics,
        category_path: &["Physics", "Colliders"],
        role: ComponentRole::Collider,
        arena_summary_bit: None,
        fields: &[],
    };
    static SUB_JOINTS: ComponentSpec = ComponentSpec {
        kind: ComponentKind::Logic,
        title: "HingeJoint",
        category: ComponentCategory::Physics,
        category_path: &["Physics", "Joints"],
        role: ComponentRole::Logic,
        arena_summary_bit: None,
        fields: &[],
    };
    static BROKEN_EMPTY: ComponentSpec = ComponentSpec {
        kind: ComponentKind::Light,
        title: "BrokenEmpty",
        category: ComponentCategory::Physics,
        category_path: &[],
        role: ComponentRole::Light,
        arena_summary_bit: None,
        fields: &[],
    };
    static BROKEN_SEG: ComponentSpec = ComponentSpec {
        kind: ComponentKind::Material,
        title: "BrokenSeg",
        category: ComponentCategory::Physics,
        category_path: &["Physics", ""],
        role: ComponentRole::Material,
        arena_summary_bit: None,
        fields: &[],
    };

    static DIRECT_TIE_HI: ComponentSpec = ComponentSpec {
        kind: ComponentKind::MeshRenderer,
        title: "AlphaDirect",
        category: ComponentCategory::Physics,
        category_path: &["Physics"],
        role: ComponentRole::Renderer,
        arena_summary_bit: None,
        fields: &[],
    };

    static DIRECT_DUP_KIND_DIFF_TITLE: ComponentSpec = ComponentSpec {
        kind: ComponentKind::ObjectRoot,
        title: "BetaDuplicateKind",
        category: ComponentCategory::Physics,
        category_path: &["Physics"],
        role: ComponentRole::Marker,
        arena_summary_bit: None,
        fields: &[],
    };

    // Mixed level under ["Physics"]: subcategories ("Colliders", "Joints") and direct components
    // ("AlphaDirect" tie-broken by kind.as_u16(), then "ZetaDirect") coexist; broken paths are
    // ignored fail-closed and duplicate specs (both subcategory & direct kind, even with
    // different titles) are deterministically deduplicated.
    let mixed = category_path_children_from(
        &[
            &DIRECT_B,
            &DIRECT_TIE_HI,
            &DIRECT_DUP_KIND_DIFF_TITLE,
            &SUB_JOINTS,
            &BROKEN_EMPTY,
            &BROKEN_SEG,
            &SUB_COLLIDER,
            &DIRECT_A,
            &DIRECT_A,     // duplicate direct spec must deduplicate by kind
            &SUB_COLLIDER, // duplicate spec must deduplicate subcategory
        ],
        &["Physics"],
    );
    assert_eq!(mixed.subcategories, vec!["Colliders", "Joints"]);
    let direct_pairs: Vec<_> = mixed.components.iter().map(|s| (s.title, s.kind)).collect();
    assert_eq!(
        direct_pairs,
        vec![
            ("AlphaDirect", ComponentKind::ObjectRoot),
            ("AlphaDirect", ComponentKind::MeshRenderer),
            ("ZetaDirect", ComponentKind::Grabbable),
        ]
    );

    // Verify overflow detection when > MAX_CATEGORY_PATH_SUBCATEGORIES (16) siblings exist.
    macro_rules! dummy_spec {
        ($seg:literal) => {{
            static SPEC: ComponentSpec = ComponentSpec {
                kind: ComponentKind::ObjectRoot,
                title: $seg,
                category: ComponentCategory::Data,
                category_path: &[$seg],
                role: ComponentRole::Marker,
                arena_summary_bit: None,
                fields: &[],
            };
            &SPEC
        }};
    }
    let overflow_refs: [&'static ComponentSpec; 17] = [
        dummy_spec!("C00"),
        dummy_spec!("C01"),
        dummy_spec!("C02"),
        dummy_spec!("C03"),
        dummy_spec!("C04"),
        dummy_spec!("C05"),
        dummy_spec!("C06"),
        dummy_spec!("C07"),
        dummy_spec!("C08"),
        dummy_spec!("C09"),
        dummy_spec!("C10"),
        dummy_spec!("C11"),
        dummy_spec!("C12"),
        dummy_spec!("C13"),
        dummy_spec!("C14"),
        dummy_spec!("C15"),
        dummy_spec!("C16"),
    ];
    let over = category_path_children_from(&overflow_refs, &[]);
    assert_eq!(over.subcategories.len(), 17);
    assert!(over.subcategories.len() > MAX_CATEGORY_PATH_SUBCATEGORIES);
}

#[test]
fn s787_rigid_body_field_validation_role_and_view_helpers() {
    assert!(ComponentRole::PhysicsBody.is_spatial_authoring());
    assert_eq!(ComponentKind::RigidBody.as_u16(), 17);
    assert_eq!(
        ComponentKind::RigidBody.arena_summary_bit(),
        Some(crate::sim_arena::COMP_RIGID_BODY)
    );
    assert_eq!(
        crate::rigid_solver::COMP_RIGID_BODY,
        crate::sim_arena::COMP_RIGID_BODY
    );

    let motion = lookup_field_spec(edit_field_id::RIGID_BODY_MOTION_TYPE).unwrap();
    assert_eq!(
        (motion.default_value)(),
        PropValue::U32(RIGID_BODY_DEFAULT_MOTION_TYPE)
    );
    for (v, expected) in [
        (0u32, RigidBodyMotionType::Dynamic),
        (1, RigidBodyMotionType::Kinematic),
        (2, RigidBodyMotionType::Static),
    ] {
        assert_eq!(RigidBodyMotionType::from_u32(v), Some(expected));
        assert_eq!(expected.as_u32(), v);
        assert_eq!(
            motion.decode_and_validate(&encode_flags(v)),
            Some(PropValue::U32(v))
        );
    }
    assert_eq!(RigidBodyMotionType::from_u32(3), None);
    assert!(motion.decode_and_validate(&encode_flags(3)).is_none());
    assert!(motion
        .decode_and_validate(&encode_flags(u32::MAX))
        .is_none());
    assert!(motion.decode_and_validate(&[0u8; 2]).is_none());

    let mass = lookup_field_spec(edit_field_id::RIGID_BODY_MASS).unwrap();
    assert_eq!(
        (mass.default_value)(),
        PropValue::F32(RIGID_BODY_DEFAULT_MASS)
    );
    assert_eq!(
        mass.decode_and_validate(&encode_f32(2.5)),
        Some(PropValue::F32(2.5))
    );
    for bad in [0.0_f32, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(
            mass.decode_and_validate(&encode_f32(bad)).is_none(),
            "expected mass {bad} to fail closed"
        );
    }
    assert!(mass.decode_and_validate(&[0u8; 3]).is_none());

    let dyn_view = RigidBodyView {
        motion_type: RigidBodyMotionType::Dynamic,
        mass: 4.0,
        gravity_scale: RIGID_BODY_DEFAULT_GRAVITY_SCALE,
        linear_damping: RIGID_BODY_DEFAULT_LINEAR_DAMPING,
    };
    assert!(dyn_view.is_valid());
    assert!(dyn_view.is_dynamic());
    assert!((dyn_view.inv_mass() - 0.25).abs() < 1e-12);

    let kin_view = RigidBodyView {
        motion_type: RigidBodyMotionType::Kinematic,
        mass: 4.0,
        gravity_scale: RIGID_BODY_DEFAULT_GRAVITY_SCALE,
        linear_damping: RIGID_BODY_DEFAULT_LINEAR_DAMPING,
    };
    assert!(kin_view.is_valid());
    assert!(!kin_view.is_dynamic());
    assert_eq!(kin_view.inv_mass(), 0.0);

    let static_view = RigidBodyView {
        motion_type: RigidBodyMotionType::Static,
        mass: 4.0,
        gravity_scale: RIGID_BODY_DEFAULT_GRAVITY_SCALE,
        linear_damping: RIGID_BODY_DEFAULT_LINEAR_DAMPING,
    };
    assert!(static_view.is_valid());
    assert!(!static_view.is_dynamic());
    assert_eq!(static_view.inv_mass(), 0.0);

    for bad_mass in [0.0_f32, -2.0, f32::NAN, f32::INFINITY] {
        let bad = RigidBodyView {
            motion_type: RigidBodyMotionType::Dynamic,
            mass: bad_mass,
            gravity_scale: RIGID_BODY_DEFAULT_GRAVITY_SCALE,
            linear_damping: RIGID_BODY_DEFAULT_LINEAR_DAMPING,
        };
        assert!(!bad.is_valid());
        assert!(!bad.is_dynamic());
        assert_eq!(bad.inv_mass(), 0.0);
    }
}

#[test]
fn s789_rigid_body_gravity_scale_and_linear_damping_validation() {
    let gs = lookup_field_spec(edit_field_id::RIGID_BODY_GRAVITY_SCALE).unwrap();
    assert_eq!(
        (gs.default_value)(),
        PropValue::F32(RIGID_BODY_DEFAULT_GRAVITY_SCALE)
    );
    for ok in [-10.0_f32, -1.0, 0.0, 1.0, 10.0] {
        assert_eq!(
            gs.decode_and_validate(&encode_f32(ok)),
            Some(PropValue::F32(ok)),
            "expected gravity_scale {ok} to pass"
        );
    }
    for bad in [
        -10.01_f32,
        10.01,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        assert!(
            gs.decode_and_validate(&encode_f32(bad)).is_none(),
            "expected gravity_scale {bad} to fail closed"
        );
    }
    assert!(gs.decode_and_validate(&[0u8; 3]).is_none());

    let ld = lookup_field_spec(edit_field_id::RIGID_BODY_LINEAR_DAMPING).unwrap();
    assert_eq!(
        (ld.default_value)(),
        PropValue::F32(RIGID_BODY_DEFAULT_LINEAR_DAMPING)
    );
    for ok in [0.0_f32, 0.25, 0.5, 1.0] {
        assert_eq!(
            ld.decode_and_validate(&encode_f32(ok)),
            Some(PropValue::F32(ok)),
            "expected linear_damping {ok} to pass"
        );
    }
    for bad in [-0.01_f32, 1.01, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(
            ld.decode_and_validate(&encode_f32(bad)).is_none(),
            "expected linear_damping {bad} to fail closed"
        );
    }
    assert!(ld.decode_and_validate(&[0u8; 3]).is_none());

    for bad_gs in [-10.5_f32, 10.5, f32::NAN, f32::INFINITY] {
        let bad = RigidBodyView {
            motion_type: RigidBodyMotionType::Dynamic,
            mass: 1.0,
            gravity_scale: bad_gs,
            linear_damping: 0.0,
        };
        assert!(!bad.is_valid());
        assert!(!bad.is_dynamic());
        assert_eq!(bad.inv_mass(), 0.0);
    }
    for bad_ld in [-0.01_f32, 1.01, f32::NAN, f32::NEG_INFINITY] {
        let bad = RigidBodyView {
            motion_type: RigidBodyMotionType::Dynamic,
            mass: 1.0,
            gravity_scale: 1.0,
            linear_damping: bad_ld,
        };
        assert!(!bad.is_valid());
        assert!(!bad.is_dynamic());
        assert_eq!(bad.inv_mass(), 0.0);
    }

    // LOGIC_VALUE_B accepts component k*100 field bands (including 1702/1703) up to LOGIC_VALUE_B_MAX.
    let val_b = lookup_field_spec(edit_field_id::LOGIC_VALUE_B).unwrap();
    for ok in [
        LOGIC_SCALAR_MIN,
        0.0,
        12.0,
        edit_field_id::RIGID_BODY_GRAVITY_SCALE as f32,
        edit_field_id::RIGID_BODY_LINEAR_DAMPING as f32,
        LOGIC_VALUE_B_MAX,
    ] {
        assert_eq!(
            val_b.decode_and_validate(&encode_f32(ok)),
            Some(PropValue::F32(ok))
        );
    }
    for bad in [
        LOGIC_SCALAR_MIN - 1.0,
        LOGIC_VALUE_B_MAX + 1.0,
        f32::NAN,
        f32::INFINITY,
    ] {
        assert!(val_b.decode_and_validate(&encode_f32(bad)).is_none());
    }
}

#[test]
fn s866_uix_naming_categories_f32x4_and_validation() {
    use alchemy_protocol::encode_bool_u8;

    // Resonite-aligned titles and hierarchical category paths.
    let expected_ui: [(ComponentKind, u16, &str, &[&str]); 15] = [
        (ComponentKind::Canvas, 11, "Canvas", &["UI"]),
        (ComponentKind::RectTransform, 12, "RectTransform", &["UI"]),
        (
            ComponentKind::VerticalLayout,
            13,
            "VerticalLayout",
            &["UI", "Layout"],
        ),
        (ComponentKind::Image, 14, "Image", &["UI", "Graphics"]),
        (ComponentKind::Text, 15, "Text", &["UI", "Graphics"]),
        (ComponentKind::Button, 16, "Button", &["UI", "Interaction"]),
        (
            ComponentKind::HorizontalLayout,
            20,
            "HorizontalLayout",
            &["UI", "Layout"],
        ),
        (
            ComponentKind::LayoutElement,
            21,
            "LayoutElement",
            &["UI", "Layout"],
        ),
        (ComponentKind::Mask, 22, "Mask", &["UI", "Graphics"]),
        (
            ComponentKind::Checkbox,
            23,
            "Checkbox",
            &["UI", "Interaction"],
        ),
        (ComponentKind::Slider, 24, "Slider", &["UI", "Interaction"]),
        (
            ComponentKind::ScrollRect,
            25,
            "ScrollRect",
            &["UI", "Interaction"],
        ),
        (
            ComponentKind::InteractionBlock,
            26,
            "InteractionBlock",
            &["UI", "Interaction"],
        ),
        (
            ComponentKind::OutlinedArc,
            27,
            "OutlinedArc",
            &["UI", "Graphics"],
        ),
        (ComponentKind::ArcLayout, 28, "ArcLayout", &["UI", "Layout"]),
    ];
    for (kind, disc, title, path) in expected_ui {
        assert_eq!(kind.as_u16(), disc);
        let spec = ComponentSpec::lookup(kind);
        assert_eq!(spec.title, title);
        assert_eq!(spec.category_path, path);
        assert_eq!(spec.category, ComponentCategory::UI);
        assert_eq!(spec.role, ComponentRole::Ui);
    }

    // Retired UI_LAYOUT_DIRECTION (1300) must not be registered.
    assert!(lookup_field_spec(1300).is_none());

    // RectTransform.Anchors/Offsets and Layout Padding use FieldValueKind::F32x4 (not ColorRgba).
    for (fid, expected_min, expected_max) in [
        (edit_field_id::UI_RECT_ANCHORS, 0.0_f32, 1.0_f32),
        (edit_field_id::UI_RECT_OFFSETS, -10_000.0_f32, 10_000.0_f32),
        (edit_field_id::VERTICAL_LAYOUT_PADDING, 0.0_f32, 512.0_f32),
        (edit_field_id::HORIZONTAL_LAYOUT_PADDING, 0.0_f32, 512.0_f32),
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing F32x4 FieldSpec {fid}");
        };
        assert!(
            matches!(
                spec.kind,
                FieldValueKind::F32x4 { min, max, .. }
                    if (min - expected_min).abs() < 1e-6 && (max - expected_max).abs() < 1e-6
            ),
            "expected FieldValueKind::F32x4 on field {fid}, got {:?}",
            spec.kind
        );
        let def = spec.default_prop();
        assert!((spec.validate)(&def));
        let Some(enc) = spec.encode(&def) else {
            panic!("encode default failed for {fid}");
        };
        assert_eq!(spec.decode_and_validate(&enc), Some(def));
        // Non-finite fails closed.
        assert!(spec
            .decode_and_validate(&encode_color_rgba([f32::NAN, 0.0, 0.0, 0.0]))
            .is_none());
    }

    // Anchors rejects inverted bounds and out-of-range values fail-closed.
    let Some(anchors) = lookup_field_spec(edit_field_id::UI_RECT_ANCHORS) else {
        panic!("missing UI_RECT_ANCHORS");
    };
    assert!(anchors
        .decode_and_validate(&encode_color_rgba([0.6, 0.0, 0.4, 1.0]))
        .is_none());
    assert!(anchors
        .decode_and_validate(&encode_color_rgba([-0.1, 0.0, 1.0, 1.0]))
        .is_none());
    assert!(anchors
        .decode_and_validate(&encode_color_rgba([0.0, 0.0, 1.1, 1.0]))
        .is_none());

    // Padding rejects negative and >512 values fail-closed.
    for fid in [
        edit_field_id::VERTICAL_LAYOUT_PADDING,
        edit_field_id::HORIZONTAL_LAYOUT_PADDING,
    ] {
        let Some(pad) = lookup_field_spec(fid) else {
            panic!("missing padding field {fid}");
        };
        assert!(pad
            .decode_and_validate(&encode_color_rgba([-1.0, 0.0, 0.0, 0.0]))
            .is_none());
        assert!(pad
            .decode_and_validate(&encode_color_rgba([0.0, 513.0, 0.0, 0.0]))
            .is_none());
    }

    // HorizontalLayout, LayoutElement, Mask field roundtrip & bounds.
    for fid in [
        edit_field_id::LAYOUT_ELEMENT_MIN_WIDTH,
        edit_field_id::LAYOUT_ELEMENT_MIN_HEIGHT,
        edit_field_id::LAYOUT_ELEMENT_PREFERRED_WIDTH,
        edit_field_id::LAYOUT_ELEMENT_PREFERRED_HEIGHT,
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing LayoutElement size field {fid}");
        };
        assert_eq!(
            spec.decode_and_validate(&encode_f32(120.0)),
            Some(PropValue::F32(120.0))
        );
        assert!(spec.decode_and_validate(&encode_f32(-1.01)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(4097.0)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(f32::NAN)).is_none());
    }
    for fid in [
        edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_WIDTH,
        edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_HEIGHT,
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing LayoutElement flex field {fid}");
        };
        assert_eq!(
            spec.decode_and_validate(&encode_f32(1.0)),
            Some(PropValue::F32(1.0))
        );
        assert!(spec.decode_and_validate(&encode_f32(-1.01)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(101.0)).is_none());
    }
    for (fid, expected_default) in [
        (edit_field_id::LAYOUT_ELEMENT_IGNORE_LAYOUT, false),
        (edit_field_id::MASK_SHOW_MASK_GRAPHIC, true),
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing bool UIX field {fid}");
        };
        assert_eq!(spec.default_prop(), PropValue::Bool(expected_default));
        assert_eq!(
            spec.decode_and_validate(&encode_bool_u8(!expected_default)),
            Some(PropValue::Bool(!expected_default))
        );
        assert!(spec.decode_and_validate(&[2]).is_none());
    }
}

#[test]
fn uix_wave3_interaction_specs_fail_closed_validation() {
    // Bool fields on Checkbox / Slider / ScrollRect / InteractionBlock.
    for (fid, expected_default) in [
        (edit_field_id::CHECKBOX_CHECKED, false),
        (edit_field_id::SLIDER_WHOLE_NUMBERS, false),
        (edit_field_id::SCROLL_RECT_HORIZONTAL, false),
        (edit_field_id::SCROLL_RECT_VERTICAL, true),
        (edit_field_id::INTERACTION_BLOCK_BLOCKS_RAYS, true),
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing Wave 3 bool field {fid}");
        };
        assert_eq!(spec.default_prop(), PropValue::Bool(expected_default));
        assert_eq!(
            spec.decode_and_validate(&alchemy_protocol::encode_bool_u8(!expected_default)),
            Some(PropValue::Bool(!expected_default))
        );
        assert!(spec.decode_and_validate(&[2]).is_none());
    }

    // Slider scalar bounds & NaN rejection.
    for fid in [
        edit_field_id::SLIDER_VALUE,
        edit_field_id::SLIDER_MIN,
        edit_field_id::SLIDER_MAX,
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing Slider scalar field {fid}");
        };
        assert_eq!(
            spec.decode_and_validate(&encode_f32(0.5)),
            Some(PropValue::F32(0.5))
        );
        assert!(spec.decode_and_validate(&encode_f32(-10_001.0)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(10_001.0)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(f32::NAN)).is_none());
    }

    // Enum bounds.
    let Some(dir_spec) = lookup_field_spec(edit_field_id::SLIDER_DIRECTION) else {
        panic!("missing SLIDER_DIRECTION");
    };
    assert_eq!(
        dir_spec.decode_and_validate(&encode_flags(1)),
        Some(PropValue::U32(1))
    );
    assert!(dir_spec.decode_and_validate(&encode_flags(2)).is_none());

    let Some(cursor_spec) = lookup_field_spec(edit_field_id::INTERACTION_BLOCK_CURSOR_KIND) else {
        panic!("missing INTERACTION_BLOCK_CURSOR_KIND");
    };
    assert_eq!(
        cursor_spec.decode_and_validate(&encode_flags(2)),
        Some(PropValue::U32(2))
    );
    assert!(cursor_spec.decode_and_validate(&encode_flags(3)).is_none());

    // ScrollRect content size & sensitivity bounds.
    for fid in [
        edit_field_id::SCROLL_RECT_CONTENT_WIDTH,
        edit_field_id::SCROLL_RECT_CONTENT_HEIGHT,
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing ScrollRect content field {fid}");
        };
        assert_eq!(
            spec.decode_and_validate(&encode_f32(1024.0)),
            Some(PropValue::F32(1024.0))
        );
        assert!(spec.decode_and_validate(&encode_f32(-0.1)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(20_000.0)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(f32::NAN)).is_none());
        assert!(spec
            .decode_and_validate(&encode_f32(f32::INFINITY))
            .is_none());
        assert!(spec
            .decode_and_validate(&encode_f32(f32::NEG_INFINITY))
            .is_none());
    }
    let Some(sens_spec) = lookup_field_spec(edit_field_id::SCROLL_RECT_SENSITIVITY) else {
        panic!("missing SCROLL_RECT_SENSITIVITY");
    };
    assert_eq!(
        sens_spec.decode_and_validate(&encode_f32(2.0)),
        Some(PropValue::F32(2.0))
    );
    assert!(sens_spec.decode_and_validate(&encode_f32(0.0)).is_none());
    assert!(sens_spec.decode_and_validate(&encode_f32(101.0)).is_none());
    assert!(sens_spec
        .decode_and_validate(&encode_f32(f32::NAN))
        .is_none());
    assert!(sens_spec
        .decode_and_validate(&encode_f32(f32::INFINITY))
        .is_none());
    assert!(sens_spec
        .decode_and_validate(&encode_f32(f32::NEG_INFINITY))
        .is_none());
    for fid in [
        edit_field_id::SLIDER_VALUE,
        edit_field_id::SLIDER_MIN,
        edit_field_id::SLIDER_MAX,
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing Slider field {fid}");
        };
        assert!(spec
            .decode_and_validate(&encode_f32(f32::INFINITY))
            .is_none());
        assert!(spec
            .decode_and_validate(&encode_f32(f32::NEG_INFINITY))
            .is_none());
    }
}

#[test]
fn uix_wave4_outlined_arc_and_arc_layout_fail_closed_validation() {
    // OutlinedArc angle, radius, border width, and non-finite rejection.
    for fid in [
        edit_field_id::OUTLINED_ARC_START_ANGLE,
        edit_field_id::ARC_LAYOUT_START_ANGLE,
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing start angle field {fid}");
        };
        assert_eq!(
            spec.decode_and_validate(&encode_f32(90.0)),
            Some(PropValue::F32(90.0))
        );
        assert_eq!(
            spec.decode_and_validate(&encode_f32(-360.0)),
            Some(PropValue::F32(-360.0))
        );
        assert!(spec.decode_and_validate(&encode_f32(360.1)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(-360.1)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(f32::NAN)).is_none());
        assert!(spec
            .decode_and_validate(&encode_f32(f32::INFINITY))
            .is_none());
        assert!(spec
            .decode_and_validate(&encode_f32(f32::NEG_INFINITY))
            .is_none());
    }

    for fid in [
        edit_field_id::OUTLINED_ARC_SWEEP_ANGLE,
        edit_field_id::ARC_LAYOUT_TOTAL_ARC,
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing sweep/total arc field {fid}");
        };
        assert_eq!(
            spec.decode_and_validate(&encode_f32(180.0)),
            Some(PropValue::F32(180.0))
        );
        assert!(spec.decode_and_validate(&encode_f32(0.0)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(-15.0)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(360.1)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(f32::NAN)).is_none());
    }

    for fid in [
        edit_field_id::OUTLINED_ARC_INNER_RADIUS,
        edit_field_id::OUTLINED_ARC_OUTER_RADIUS,
        edit_field_id::ARC_LAYOUT_INNER_RADIUS,
        edit_field_id::ARC_LAYOUT_OUTER_RADIUS,
        edit_field_id::ARC_LAYOUT_LABEL_RADIUS,
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing radius ratio field {fid}");
        };
        assert_eq!(
            spec.decode_and_validate(&encode_f32(0.5)),
            Some(PropValue::F32(0.5))
        );
        assert!(spec.decode_and_validate(&encode_f32(-0.01)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(1.01)).is_none());
        assert!(spec.decode_and_validate(&encode_f32(f32::NAN)).is_none());
        assert!(spec
            .decode_and_validate(&encode_f32(f32::INFINITY))
            .is_none());
    }

    let Some(sep_spec) = lookup_field_spec(edit_field_id::ARC_LAYOUT_SEPARATION) else {
        panic!("missing ARC_LAYOUT_SEPARATION");
    };
    assert_eq!(
        sep_spec.decode_and_validate(&encode_f32(6.0)),
        Some(PropValue::F32(6.0))
    );
    assert!(sep_spec.decode_and_validate(&encode_f32(-1.0)).is_none());
    assert!(sep_spec.decode_and_validate(&encode_f32(90.5)).is_none());
    assert!(sep_spec
        .decode_and_validate(&encode_f32(f32::NAN))
        .is_none());

    let Some(cw_spec) = lookup_field_spec(edit_field_id::ARC_LAYOUT_CLOCKWISE) else {
        panic!("missing ARC_LAYOUT_CLOCKWISE");
    };
    assert_eq!(cw_spec.default_prop(), PropValue::Bool(true));
    assert_eq!(
        cw_spec.decode_and_validate(&alchemy_protocol::encode_bool_u8(false)),
        Some(PropValue::Bool(false))
    );
    assert!(cw_spec.decode_and_validate(&[2]).is_none());

    // Combined geometry validators reject inverted/degenerate radii, bad angles, and non-finite inputs.
    assert!(validate_outlined_arc_geometry(0.0, 90.0, 0.3, 0.9));
    assert!(!validate_outlined_arc_geometry(0.0, 90.0, 0.8, 0.4)); // inverted radii
    assert!(!validate_outlined_arc_geometry(0.0, 90.0, 0.5, 0.5)); // zero thickness
    assert!(!validate_outlined_arc_geometry(0.0, 0.0, 0.3, 0.9)); // zero sweep
    assert!(!validate_outlined_arc_geometry(0.0, 361.0, 0.3, 0.9)); // > 360 sweep
    assert!(!validate_outlined_arc_geometry(400.0, 90.0, 0.3, 0.9)); // start out of range
    assert!(!validate_outlined_arc_geometry(f32::NAN, 90.0, 0.3, 0.9));
    assert!(!validate_outlined_arc_geometry(
        0.0,
        90.0,
        f32::INFINITY,
        0.9
    ));

    assert!(validate_arc_layout_geometry(
        90.0, 360.0, 4.0, 0.35, 0.95, 0.0
    ));
    assert!(!validate_arc_layout_geometry(
        90.0, 360.0, 4.0, 0.9, 0.3, 0.0
    )); // inverted radii
    assert!(!validate_arc_layout_geometry(
        90.0, 360.0, 4.0, 0.5, 0.5, 0.0
    )); // equal radii
    assert!(!validate_arc_layout_geometry(
        90.0, 0.0, 4.0, 0.35, 0.95, 0.0
    )); // zero total arc
    assert!(!validate_arc_layout_geometry(
        90.0, 360.0, -1.0, 0.35, 0.95, 0.0
    )); // negative separation
    assert!(!validate_arc_layout_geometry(
        90.0,
        360.0,
        4.0,
        0.35,
        0.95,
        f32::NAN
    ));
}

#[test]
fn s888_context_radial_owner_queries_and_spawn_prefab_scope_fail_closed() {
    use crate::scene_store::{
        subtree_prefab_from_edit_spawn_prefab, CrdtOp, OpTimestamp, SceneStore,
    };
    use alchemy_protocol::{
        edit_field_id, prefab_spawn_prop, EditSpawnPrefab, PrefabSpawnNode, PrefabSpawnProp,
    };

    let mut store = SceneStore::new();
    let ts = |l: u64| OpTimestamp::new(l, 1);

    // Root 100 with ContextRadialRoot (later disabled) but NO EDIT_SCOPE_OWNER_SUB -> Err.
    assert!(store
        .apply_sparse(CrdtOp::SpawnNode {
            ts: ts(1),
            node: 100,
            parent: None,
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            ts: ts(2),
            component_id: 1,
            owner: 100,
            kind: ComponentKind::ContextRadialRoot,
        })
        .is_success());
    assert!(store.has_context_radial_root(100));
    assert!(store.effective_context_radial_owner(100).is_err());

    // Disabling ContextRadialRoot does NOT bypass detection.
    assert!(store
        .apply_sparse(CrdtOp::SetComponentEnabled {
            ts: ts(3),
            component_id: 1,
            enabled: false,
        })
        .is_success());
    assert!(store.has_context_radial_root(100));
    assert!(store.effective_context_radial_owner(100).is_err());

    // Invalid UTF-8 EDIT_SCOPE_OWNER_SUB -> Err.
    assert!(store
        .apply_sparse(CrdtOp::SetProperty {
            ts: ts(4),
            node: 100,
            prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
            value: PropValue::Bytes(vec![0xff, 0xfe]),
        })
        .is_success());
    assert!(store.effective_context_radial_owner(100).is_err());

    // Valid EDIT_SCOPE_OWNER_SUB resolves for both root and descendant, and is listed by owner.
    assert!(store
        .apply_sparse(CrdtOp::SetProperty {
            ts: ts(5),
            node: 100,
            prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
            value: PropValue::Bytes(b"alice".to_vec()),
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::SpawnNode {
            ts: ts(6),
            node: 101,
            parent: Some(100),
        })
        .is_success());
    assert_eq!(store.effective_context_radial_owner(100), Ok(Some("alice")));
    assert_eq!(store.effective_context_radial_owner(101), Ok(Some("alice")));
    assert_eq!(store.context_radial_roots_for_owner("alice"), vec![100]);
    assert!(store.context_radial_roots_for_owner("bob").is_empty());

    // SpawnPrefab wire validation rejects empty, padded, control-char, invalid UTF-8, and >256B owner_sub.
    let mk_prefab = |raw: Vec<u8>| EditSpawnPrefab {
        parent_entity_id: 0,
        root_local_entity_id: 1,
        offset_x: 0.0,
        offset_y: 0.0,
        offset_z: 0.0,
        nodes: vec![PrefabSpawnNode {
            local_entity_id: 1,
            parent_local_id: 0,
            blake3: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            props: vec![PrefabSpawnProp {
                prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
                value: Some(prefab_spawn_prop::Value::BytesVal(raw)),
            }],
        }],
        components: vec![],
        spawn_ticket: String::new(),
        new_root_entity_id: 0,
        entity_remap: vec![],
        component_remap: vec![],
    };
    assert!(subtree_prefab_from_edit_spawn_prefab(&mk_prefab(b"alice".to_vec())).is_some());
    assert!(subtree_prefab_from_edit_spawn_prefab(&mk_prefab(Vec::new())).is_none());
    assert!(subtree_prefab_from_edit_spawn_prefab(&mk_prefab(b" alice ".to_vec())).is_none());
    assert!(subtree_prefab_from_edit_spawn_prefab(&mk_prefab(b"ali\nce".to_vec())).is_none());
    assert!(subtree_prefab_from_edit_spawn_prefab(&mk_prefab(vec![0xff, 0xfe])).is_none());
    assert!(subtree_prefab_from_edit_spawn_prefab(&mk_prefab(vec![b'a'; 257])).is_none());
}

#[test]
fn scene_inspector_component_spec_fields_and_codec() {
    let spec = ComponentSpec::lookup(ComponentKind::SceneInspector);
    assert_eq!(spec.kind, ComponentKind::SceneInspector);
    assert_eq!(spec.title, "SceneInspector");
    assert_eq!(spec.role, ComponentRole::Ui);
    assert_eq!(spec.category, ComponentCategory::UI);
    assert_eq!(spec.category_path, &["UI"]);
    assert_eq!(spec.arena_summary_bit, None);
    assert_eq!(spec.fields.len(), 2);

    for (field_id, expected_label) in [
        (edit_field_id::SCENE_INSPECTOR_ROOT_ENTITY, "Root Entity"),
        (
            edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
            "Selected Entity",
        ),
    ] {
        let Some(field) = lookup_field_spec(field_id) else {
            panic!("missing FieldSpec for {field_id}");
        };
        assert_eq!(field.label, expected_label);
        assert_eq!(field.kind, FieldValueKind::EntityRef);
        assert_eq!((field.default_value)(), PropValue::EntityRef(0));
        assert!((field.validate)(&PropValue::EntityRef(0)));
        assert!((field.validate)(&PropValue::EntityRef(77)));
        assert!(!(field.validate)(&PropValue::U32(77)));
        let Some(encoded) = (field.wire_encode)(&PropValue::EntityRef(77)) else {
            panic!("wire_encode failed for {field_id}");
        };
        assert_eq!(encoded, 77u32.to_le_bytes());
        assert_eq!(
            (field.wire_decode)(&encoded),
            Some(PropValue::EntityRef(77))
        );
        assert_eq!((field.wire_decode)(&[0u8; 3]), None);
    }
}

#[test]
fn s909_formula_root_and_node_specs_logic_rev_and_packed_zero_projection() {
    use crate::dual_ast::{
        FormulaFieldChannel, FormulaOp, FormulaValueType, FORMULA_ROOT_SCHEMA_VERSION_V1,
    };
    use crate::scene_store::{
        entity_collider_asset_view, entity_component_grabbable, entity_projected_draw_mesh,
        entity_rigid_body_view, CrdtOp, OpTimestamp, SceneStore, SimPatch,
    };
    use alchemy_protocol::{encode_bool_u8, encode_component_ref, encode_entity_ref};

    // ComponentSpec metadata & category_path.
    let root_spec = ComponentSpec::lookup(ComponentKind::FormulaRoot);
    assert_eq!(root_spec.kind, ComponentKind::FormulaRoot);
    assert_eq!(root_spec.title, "FormulaRoot");
    assert_eq!(root_spec.role, ComponentRole::Logic);
    assert_eq!(root_spec.category, ComponentCategory::Uncategorized);
    assert_eq!(root_spec.category_path, &["Uncategorized", "Formula"]);
    assert_eq!(
        root_spec.arena_summary_bit,
        Some(crate::sim_arena::COMP_LOGIC)
    );
    assert_eq!(root_spec.fields.len(), 3);

    let node_spec = ComponentSpec::lookup(ComponentKind::FormulaNode);
    assert_eq!(node_spec.kind, ComponentKind::FormulaNode);
    assert_eq!(node_spec.title, "FormulaNode");
    assert_eq!(node_spec.role, ComponentRole::Logic);
    assert_eq!(node_spec.category, ComponentCategory::Uncategorized);
    assert_eq!(node_spec.category_path, &["Uncategorized", "Formula"]);
    assert_eq!(
        node_spec.arena_summary_bit,
        Some(crate::sim_arena::COMP_LOGIC)
    );
    assert_eq!(node_spec.fields.len(), 15);

    // category_path_children exposes FormulaRoot and FormulaNode under ["Uncategorized", "Formula"].
    let formula_cat = category_path_children(&["Uncategorized", "Formula"]);
    assert!(formula_cat.subcategories.is_empty());
    let kinds: Vec<ComponentKind> = formula_cat.components.iter().map(|s| s.kind).collect();
    assert_eq!(
        kinds,
        vec![ComponentKind::FormulaNode, ComponentKind::FormulaRoot]
    );

    // Roundtrip defaults for all 17 Formula fields.
    for field in root_spec.fields.iter().chain(node_spec.fields.iter()) {
        let Some(looked_up) = lookup_field_spec(field.field_id) else {
            panic!("missing Formula FieldSpec {}", field.field_id);
        };
        assert_eq!(looked_up.field_id, field.field_id);
        let def = looked_up.default_prop();
        assert!(
            (looked_up.validate)(&def),
            "default failed validate for {}",
            field.field_id
        );
        let Some(enc) = looked_up.encode(&def) else {
            panic!("default encode failed for {}", field.field_id);
        };
        assert_eq!(looked_up.decode_and_validate(&enc), Some(def));
    }

    // Fail-closed validation checks.
    let Some(schema_ver) = lookup_field_spec(edit_field_id::FORMULA_ROOT_SCHEMA_VERSION) else {
        panic!("missing FORMULA_ROOT_SCHEMA_VERSION");
    };
    assert_eq!(
        schema_ver.kind,
        FieldValueKind::U32Range {
            min: FORMULA_ROOT_SCHEMA_VERSION_V1,
            max: FORMULA_ROOT_SCHEMA_VERSION_V1,
        }
    );
    assert_eq!(
        schema_ver.decode_and_validate(&encode_flags(1)),
        Some(PropValue::U32(1))
    );
    assert!(schema_ver.decode_and_validate(&encode_flags(0)).is_none());
    assert!(schema_ver.decode_and_validate(&encode_flags(2)).is_none());

    let Some(op_spec) = lookup_field_spec(edit_field_id::FORMULA_NODE_OP) else {
        panic!("missing FORMULA_NODE_OP");
    };
    assert_eq!(
        op_spec.decode_and_validate(&encode_flags(FormulaOp::DriveTransformDelta as u32)),
        Some(PropValue::U32(FormulaOp::DriveTransformDelta as u32))
    );
    assert!(op_spec
        .decode_and_validate(&encode_flags(FormulaOp::LABELS.len() as u32))
        .is_none());

    let Some(vt_spec) = lookup_field_spec(edit_field_id::FORMULA_NODE_VALUE_TYPE) else {
        panic!("missing FORMULA_NODE_VALUE_TYPE");
    };
    assert_eq!(
        vt_spec.decode_and_validate(&encode_flags(FormulaValueType::ComponentRef as u32)),
        Some(PropValue::U32(FormulaValueType::ComponentRef as u32))
    );
    assert!(vt_spec
        .decode_and_validate(&encode_flags(FormulaValueType::LABELS.len() as u32))
        .is_none());

    let Some(ch_spec) = lookup_field_spec(edit_field_id::FORMULA_NODE_FIELD_CHANNEL) else {
        panic!("missing FORMULA_NODE_FIELD_CHANNEL");
    };
    assert_eq!(
        ch_spec.decode_and_validate(&encode_flags(FormulaFieldChannel::W as u32)),
        Some(PropValue::U32(FormulaFieldChannel::W as u32))
    );
    assert!(ch_spec
        .decode_and_validate(&encode_flags(FormulaFieldChannel::LABELS.len() as u32))
        .is_none());

    for fid in [
        edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing field_id spec {fid}");
        };
        assert_eq!(
            spec.decode_and_validate(&encode_flags(FORMULA_NODE_FIELD_ID_MAX)),
            Some(PropValue::U32(FORMULA_NODE_FIELD_ID_MAX))
        );
        assert!(spec
            .decode_and_validate(&encode_flags(FORMULA_NODE_FIELD_ID_MAX + 1))
            .is_none());
    }

    // s-1057: FORMULA_NODE_IMPULSE_IN_SLOT accepts 0..=1 and rejects >= 2 fail-closed.
    let Some(imp_slot) = lookup_field_spec(edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT) else {
        panic!("missing FORMULA_NODE_IMPULSE_IN_SLOT");
    };
    assert_eq!(
        imp_slot.decode_and_validate(&encode_flags(0)),
        Some(PropValue::U32(0))
    );
    assert_eq!(
        imp_slot.decode_and_validate(&encode_flags(1)),
        Some(PropValue::U32(1))
    );
    assert!(imp_slot.decode_and_validate(&encode_flags(2)).is_none());
    assert!(imp_slot
        .decode_and_validate(&encode_flags(u32::MAX))
        .is_none());

    let Some(const_f) = lookup_field_spec(edit_field_id::FORMULA_NODE_CONST_F32X4) else {
        panic!("missing FORMULA_NODE_CONST_F32X4");
    };
    assert!(const_f
        .decode_and_validate(&encode_color_rgba([1.0, -2.0, 3.0, 4.0]))
        .is_some());
    assert!(const_f
        .decode_and_validate(&encode_color_rgba([f32::NAN, 0.0, 0.0, 0.0]))
        .is_none());
    assert!(const_f
        .decode_and_validate(&encode_color_rgba([f32::INFINITY, 0.0, 0.0, 0.0]))
        .is_none());
    assert!(const_f
        .decode_and_validate(&encode_color_rgba([
            FORMULA_NODE_CONST_MAX + 1.0,
            0.0,
            0.0,
            0.0
        ]))
        .is_none());

    // Reference & bool codecs roundtrip.
    let Some(in_a) = lookup_field_spec(edit_field_id::FORMULA_NODE_IN_A) else {
        panic!("missing FORMULA_NODE_IN_A");
    };
    assert_eq!(
        in_a.decode_and_validate(&encode_component_ref(42)),
        Some(PropValue::ComponentRef(42))
    );
    let Some(src_e) = lookup_field_spec(edit_field_id::FORMULA_NODE_SOURCE_ENTITY) else {
        panic!("missing FORMULA_NODE_SOURCE_ENTITY");
    };
    assert_eq!(
        src_e.decode_and_validate(&encode_entity_ref(7)),
        Some(PropValue::EntityRef(7))
    );
    let Some(unpacked) = lookup_field_spec(edit_field_id::FORMULA_ROOT_UNPACKED) else {
        panic!("missing FORMULA_ROOT_UNPACKED");
    };
    assert_eq!(
        unpacked.decode_and_validate(&encode_bool_u8(true)),
        Some(PropValue::Bool(true))
    );
    assert!(unpacked.decode_and_validate(&[2]).is_none());

    // SceneStore::apply advances logic_mutation_rev on FormulaRoot/FormulaNode lifecycle,
    // property updates, NODE_NAME edits, and child Slot moves, while NEVER setting
    // COMP_MESH_RENDER / COMP_COLLIDER / COMP_GRABBABLE / COMP_RIGID_BODY or projection rev.
    let mut store = SceneStore::new();
    let ts = |l: u64| OpTimestamp::new(l, 1);

    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: ts(1),
            node: 10,
            parent: None,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: ts(2),
            node: 11,
            parent: Some(10),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: ts(3),
            node: 12,
            parent: None,
        })
        .is_success());

    let proj_rev_before = store.component_projection_rev();
    let rev0 = store.logic_mutation_rev();

    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(4),
            component_id: 100,
            owner: 10,
            kind: ComponentKind::FormulaRoot,
        })
        .is_success());
    let rev1 = store.logic_mutation_rev();
    assert!(
        rev1 > rev0,
        "Attach FormulaRoot must advance logic_mutation_rev"
    );

    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(5),
            component_id: 101,
            owner: 11,
            kind: ComponentKind::FormulaNode,
        })
        .is_success());
    let rev2 = store.logic_mutation_rev();
    assert!(
        rev2 > rev1,
        "Attach FormulaNode must advance logic_mutation_rev"
    );

    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(6),
            component_id: 101,
            prop_key: edit_field_id::FORMULA_NODE_OP,
            value: PropValue::U32(FormulaOp::Add as u32),
        })
        .is_success());
    let rev3 = store.logic_mutation_rev();
    assert!(
        rev3 > rev2,
        "SetComponentProperty FormulaNode must advance logic_mutation_rev"
    );

    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(7),
            component_id: 100,
            prop_key: edit_field_id::FORMULA_ROOT_UNPACKED,
            value: PropValue::Bool(false),
        })
        .is_success());
    let rev4 = store.logic_mutation_rev();
    assert!(
        rev4 > rev3,
        "SetComponentProperty FormulaRoot must advance logic_mutation_rev"
    );

    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(8),
            component_id: 101,
            enabled: false,
        })
        .is_success());
    let rev5 = store.logic_mutation_rev();
    assert!(
        rev5 > rev4,
        "SetComponentEnabled FormulaNode must advance logic_mutation_rev"
    );

    assert!(store
        .apply(CrdtOp::SetProperty {
            ts: ts(9),
            node: 11,
            prop_key: edit_field_id::NODE_NAME,
            value: PropValue::Bytes(b"adder".to_vec()),
        })
        .is_success());
    let rev6 = store.logic_mutation_rev();
    assert!(
        rev6 > rev5,
        "SetProperty NODE_NAME on FormulaNode slot must advance logic_mutation_rev"
    );

    // Check Packed zero-projection invariant: no draw mesh, collider, grabbable, or rigid body.
    assert_eq!(store.component_projection_rev(), proj_rev_before);
    for eid in [10u32, 11] {
        assert!(entity_projected_draw_mesh(&store, eid).is_none());
        assert!(entity_collider_asset_view(&store, eid).is_none());
        assert!(!entity_component_grabbable(&store, eid));
        assert!(entity_rigid_body_view(&store, eid).is_none());
    }

    // Drain SimPatches: only COMP_LOGIC summary bit is ever set; no MESH/COLLIDER/GRAB/RIGID_BODY.
    let forbidden_bits = crate::sim_arena::COMP_MESH_RENDER
        | crate::sim_arena::COMP_COLLIDER
        | crate::sim_arena::COMP_GRABBABLE
        | crate::sim_arena::COMP_RIGID_BODY;
    let mut saw_logic_bit = false;
    for patch in store.drain_patches() {
        match patch {
            SimPatch::SetAttachedBits { add, .. } | SimPatch::SetEnabledBits { add, .. } => {
                assert_eq!(
                    add & forbidden_bits,
                    0,
                    "Formula components must not raise draw/physics/grab summary bits"
                );
                if add & crate::sim_arena::COMP_LOGIC != 0 {
                    saw_logic_bit = true;
                }
            }
            _ => {}
        }
    }
    assert!(saw_logic_bit, "Formula components must project COMP_LOGIC");

    // Move child Slot and Detach FormulaNode both advance logic_mutation_rev.
    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: ts(10),
            node: 11,
            new_parent: Some(12),
        })
        .is_success());
    let rev7 = store.logic_mutation_rev();
    assert!(
        rev7 > rev6,
        "MoveNode of child Slot must advance logic_mutation_rev"
    );

    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: ts(11),
            component_id: 101,
        })
        .is_success());
    let rev8 = store.logic_mutation_rev();
    assert!(
        rev8 > rev7,
        "Detach FormulaNode must advance logic_mutation_rev"
    );
}

#[test]
fn s1119_uix_phase_b_components_validation_and_sanitize() {
    use alchemy_protocol::encode_bool_u8;

    let expected = [
        (
            ComponentKind::TextField,
            42u16,
            "TextField",
            &["UI", "Interaction"][..],
        ),
        (
            ComponentKind::ModalOverlay,
            43,
            "ModalOverlay",
            &["UI", "Interaction"],
        ),
        (
            ComponentKind::GridLayout,
            44,
            "GridLayout",
            &["UI", "Layout"],
        ),
        (
            ComponentKind::ContentSizeFitter,
            45,
            "ContentSizeFitter",
            &["UI", "Layout"],
        ),
    ];
    for (kind, disc, title, path) in expected {
        assert_eq!(kind.as_u16(), disc);
        let spec = ComponentSpec::lookup(kind);
        assert_eq!(spec.title, title);
        assert_eq!(spec.category_path, path);
        assert_eq!(spec.role, ComponentRole::Ui);
        assert_eq!(spec.category, ComponentCategory::UI);
        for field in spec.fields {
            let def = field.default_prop();
            assert!(
                (field.validate)(&def),
                "default must validate for {}",
                field.field_id
            );
            let Some(enc) = field.encode(&def) else {
                panic!("encode default failed for {}", field.field_id);
            };
            assert_eq!(field.decode_and_validate(&enc), Some(def));
        }
    }

    // TextField: control char rejection, max bytes, max chars range, sanitize helper.
    let Some(tf_text) = lookup_field_spec(edit_field_id::TEXT_FIELD_TEXT) else {
        panic!("missing TEXT_FIELD_TEXT");
    };
    assert_eq!(
        tf_text.decode_and_validate(b"hello world"),
        Some(PropValue::Bytes(b"hello world".to_vec()))
    );
    assert!(tf_text.decode_and_validate(b"bad\nline").is_none());
    assert!(tf_text.decode_and_validate(b"bad\0nul").is_none());
    assert!(tf_text.decode_and_validate(b"bad\ttab").is_none());
    assert!(tf_text.decode_and_validate(&[0xff, 0xfe]).is_none());
    assert!(tf_text
        .decode_and_validate(&vec![b'a'; TEXT_FIELD_MAX_BYTES + 1])
        .is_none());

    assert_eq!(sanitize_text_field_input("ab\r\nc\0\td\x7fef", 5), "abcde");
    assert_eq!(
        sanitize_text_field_input("日本語\nテスト\t文字列", 5),
        "日本語テス"
    );
    assert_eq!(sanitize_text_field_input("abcdef", 0), "");

    let Some(tf_max) = lookup_field_spec(edit_field_id::TEXT_FIELD_MAX_CHARS) else {
        panic!("missing TEXT_FIELD_MAX_CHARS");
    };
    assert!(tf_max.decode_and_validate(&encode_flags(0)).is_none());
    assert_eq!(
        tf_max.decode_and_validate(&encode_flags(1)),
        Some(PropValue::U32(1))
    );
    assert!(tf_max
        .decode_and_validate(&encode_flags(TEXT_FIELD_MAX_CHARS_CEILING + 1))
        .is_none());

    // ModalOverlay: active/close bools, Z-order ceiling.
    let Some(mo_z) = lookup_field_spec(edit_field_id::MODAL_OVERLAY_Z_ORDER) else {
        panic!("missing MODAL_OVERLAY_Z_ORDER");
    };
    assert_eq!(
        mo_z.decode_and_validate(&encode_flags(MODAL_OVERLAY_MAX_Z_ORDER)),
        Some(PropValue::U32(MODAL_OVERLAY_MAX_Z_ORDER))
    );
    assert!(mo_z
        .decode_and_validate(&encode_flags(MODAL_OVERLAY_MAX_Z_ORDER + 1))
        .is_none());
    let Some(mo_active) = lookup_field_spec(edit_field_id::MODAL_OVERLAY_ACTIVE) else {
        panic!("missing MODAL_OVERLAY_ACTIVE");
    };
    assert_eq!(
        mo_active.decode_and_validate(&encode_bool_u8(false)),
        Some(PropValue::Bool(false))
    );
    assert!(mo_active.decode_and_validate(&[2]).is_none());

    // GridLayout: cell size & gaps, columns ceiling, align enum.
    let Some(gl_cell) = lookup_field_spec(edit_field_id::GRID_LAYOUT_CELL_SIZE) else {
        panic!("missing GRID_LAYOUT_CELL_SIZE");
    };
    assert!(gl_cell
        .decode_and_validate(&encode_color_rgba([120.0, 80.0, 8.0, 8.0]))
        .is_some());
    assert!(gl_cell
        .decode_and_validate(&encode_color_rgba([0.0, 80.0, 8.0, 8.0]))
        .is_none());
    assert!(gl_cell
        .decode_and_validate(&encode_color_rgba([120.0, f32::NAN, 8.0, 8.0]))
        .is_none());
    assert!(gl_cell
        .decode_and_validate(&encode_color_rgba([120.0, 80.0, -1.0, 8.0]))
        .is_none());
    let Some(gl_cols) = lookup_field_spec(edit_field_id::GRID_LAYOUT_COLUMNS) else {
        panic!("missing GRID_LAYOUT_COLUMNS");
    };
    assert_eq!(
        gl_cols.decode_and_validate(&encode_flags(GRID_LAYOUT_MAX_COLUMNS)),
        Some(PropValue::U32(GRID_LAYOUT_MAX_COLUMNS))
    );
    assert!(gl_cols
        .decode_and_validate(&encode_flags(GRID_LAYOUT_MAX_COLUMNS + 1))
        .is_none());

    // ContentSizeFitter: horizontal/vertical fit modes.
    for fid in [
        edit_field_id::CONTENT_SIZE_FITTER_HORIZONTAL,
        edit_field_id::CONTENT_SIZE_FITTER_VERTICAL,
    ] {
        let Some(spec) = lookup_field_spec(fid) else {
            panic!("missing ContentSizeFitter field {fid}");
        };
        for m in 0..=2u32 {
            assert_eq!(
                spec.decode_and_validate(&encode_flags(m)),
                Some(PropValue::U32(m))
            );
        }
        assert!(spec.decode_and_validate(&encode_flags(3)).is_none());
    }
}

#[test]
fn planar_mirror_fields_validate_bounds_and_project_defaults() {
    use crate::scene_store::{
        entity_planar_mirror_view, CrdtOp, OpTimestamp, PlanarMirrorLayerMode, PlanarMirrorView,
        SceneStore, PLANAR_MIRROR_DEFAULT_MAX_DISTANCE, PLANAR_MIRROR_DEFAULT_RESOLUTION_SCALE,
    };

    let Some(max_dist) = lookup_field_spec(edit_field_id::PLANAR_MIRROR_MAX_DISTANCE) else {
        panic!("missing PLANAR_MIRROR_MAX_DISTANCE");
    };
    assert_eq!(
        max_dist.decode_and_validate(&encode_f32(10.0)),
        Some(PropValue::F32(10.0))
    );
    assert!(max_dist.decode_and_validate(&encode_f32(0.0)).is_none());
    assert!(max_dist.decode_and_validate(&encode_f32(101.0)).is_none());
    assert!(max_dist
        .decode_and_validate(&encode_f32(f32::NAN))
        .is_none());

    let Some(res_scale) = lookup_field_spec(edit_field_id::PLANAR_MIRROR_RESOLUTION_SCALE) else {
        panic!("missing PLANAR_MIRROR_RESOLUTION_SCALE");
    };
    assert_eq!(
        res_scale.decode_and_validate(&encode_f32(0.5)),
        Some(PropValue::F32(0.5))
    );
    assert!(res_scale.decode_and_validate(&encode_f32(0.05)).is_none());
    assert!(res_scale.decode_and_validate(&encode_f32(1.5)).is_none());

    let Some(layer_mode) = lookup_field_spec(edit_field_id::PLANAR_MIRROR_LAYER_MODE) else {
        panic!("missing PLANAR_MIRROR_LAYER_MODE");
    };
    assert_eq!(
        layer_mode.decode_and_validate(&encode_flags(0)),
        Some(PropValue::U32(0))
    );
    assert!(layer_mode.decode_and_validate(&encode_flags(1)).is_none());

    let mut store = SceneStore::new();
    assert!(store.seed_node(22, None));
    assert!(entity_planar_mirror_view(&store, 22).is_none());

    let _ = store.apply(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(1, 1),
        component_id: 2204,
        owner: 22,
        kind: ComponentKind::PlanarMirror,
    });
    assert_eq!(
        entity_planar_mirror_view(&store, 22),
        Some(PlanarMirrorView {
            max_distance: PLANAR_MIRROR_DEFAULT_MAX_DISTANCE,
            resolution_scale: PLANAR_MIRROR_DEFAULT_RESOLUTION_SCALE,
            layer_mode: PlanarMirrorLayerMode::AvatarsOnly,
        })
    );

    // Disabled mirror fails closed.
    let _ = store.apply(CrdtOp::SetComponentEnabled {
        ts: OpTimestamp::new(2, 1),
        component_id: 2204,
        enabled: false,
    });
    assert!(entity_planar_mirror_view(&store, 22).is_none());
}
