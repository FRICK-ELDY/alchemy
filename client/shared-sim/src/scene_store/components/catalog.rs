//! Single declarative registry table for [`ComponentKind`], [`ALL_COMPONENT_SPECS`],
//! category queries, and [`lookup_field_spec`] (s-769).
//!
//! Guarantees:
//! - Adding a new component kind requires one entry in `define_component_registry!`;
//!   `COUNT`, dense `index()`, `as_u16()`, `from_u16()`, `arena_summary_bit()`,
//!   `ComponentSpec::lookup()`, and `ALL_COMPONENT_SPECS` are generated from that single table.
//! - Unknown wire discriminants fail closed (`from_u16(_) -> None`).
//!
//! Non-guarantees:
//! - Dynamic/runtime registration of untrusted third-party component kinds.

use super::assets::{
    BOX_MESH_COMPONENT_SPEC, CONE_MESH_COMPONENT_SPEC, LILTOON_MATERIAL_COMPONENT_SPEC,
    MATERIAL_COMPONENT_SPEC, QUAD_MESH_COMPONENT_SPEC, SHADER_NODE_COMPONENT_SPEC,
    SHADER_ROOT_COMPONENT_SPEC, SPHERE_MESH_COMPONENT_SPEC, STATIC_MESH_COMPONENT_SPEC,
    TEXTURE_2D_COMPONENT_SPEC,
};
use super::avatar::{AVATAR_ROOT_COMPONENT_SPEC, AVATAR_WEARER_COMPONENT_SPEC};
use super::data::OBJECT_ROOT_COMPONENT_SPEC;
use super::interaction::{
    DEV_TOOL_COMPONENT_SPEC, FLUX_TOOL_COMPONENT_SPEC, GRABBABLE_COMPONENT_SPEC,
};
use super::node_fields::NODE_FIELD_SPECS;
use super::physics::{
    BOX_COLLIDER_COMPONENT_SPEC, CONE_COLLIDER_COMPONENT_SPEC, RIGID_BODY_COMPONENT_SPEC,
    SPHERE_COLLIDER_COMPONENT_SPEC,
};
use super::rendering::{MESH_RENDERER_COMPONENT_SPEC, PLANAR_MIRROR_COMPONENT_SPEC};
use super::roles::ComponentRole;
use super::spec::{ComponentCategory, ComponentSpec, FieldSpec};
use super::ui::{
    ARC_LAYOUT_COMPONENT_SPEC, CHECKBOX_COMPONENT_SPEC, CONTENT_SIZE_FITTER_COMPONENT_SPEC,
    CONTEXT_RADIAL_ROOT_COMPONENT_SPEC, GRID_LAYOUT_COMPONENT_SPEC,
    HORIZONTAL_LAYOUT_COMPONENT_SPEC, INTERACTION_BLOCK_COMPONENT_SPEC,
    LAYOUT_ELEMENT_COMPONENT_SPEC, MASK_COMPONENT_SPEC, MODAL_OVERLAY_COMPONENT_SPEC,
    NODE_BROWSER_COMPONENT_SPEC, OUTLINED_ARC_COMPONENT_SPEC, SCENE_INSPECTOR_COMPONENT_SPEC,
    SCROLL_RECT_COMPONENT_SPEC, SLIDER_COMPONENT_SPEC, TEXT_FIELD_COMPONENT_SPEC,
    UI_BUTTON_COMPONENT_SPEC, UI_CANVAS_COMPONENT_SPEC, UI_IMAGE_COMPONENT_SPEC,
    UI_RECT_COMPONENT_SPEC, UI_TEXT_COMPONENT_SPEC, VERTICAL_LAYOUT_COMPONENT_SPEC,
};
use super::world::{
    FORMULA_NODE_COMPONENT_SPEC, FORMULA_ROOT_COMPONENT_SPEC, LIGHT_COMPONENT_SPEC,
    LOGIC_COMPONENT_SPEC,
};

macro_rules! define_component_registry {
    (
        $(
            $(#[$meta:meta])*
            $variant:ident = $disc:literal => $spec:path
        ),+ $(,)?
    ) => {
        /// Fixed component kind registry (Ring 1 Scene Store).
        #[repr(u16)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum ComponentKind {
            $(
                $(#[$meta])*
                $variant = $disc,
            )+
        }

        impl ComponentKind {
            /// Total number of registered component kinds (for fixed-size kind-indexed tables · S17).
            pub const COUNT: usize = 0usize $(+ { let _ = Self::$variant; 1usize })+;

            /// Dense 0-based index into kind-indexed tables (`0..Self::COUNT`).
            #[inline]
            pub const fn index(self) -> usize {
                #[repr(usize)]
                enum DenseIndex {
                    $($variant,)+
                }
                match self {
                    $(Self::$variant => DenseIndex::$variant as usize,)+
                }
            }

            /// Convert to wire/digest `u16` discriminant.
            #[inline]
            pub const fn as_u16(self) -> u16 {
                self as u16
            }

            /// Parse from wire/digest `u16` discriminant (unknown → `None` · host quarantine fail-closed).
            #[inline]
            pub const fn from_u16(v: u16) -> Option<Self> {
                match v {
                    $($disc => Some(Self::$variant),)+
                    _ => None,
                }
            }

            /// Ring 2 [`crate::sim_arena`] summary bit mapped to this component kind (S4 · §5.3 / S15).
            ///
            /// Single source of truth: delegates directly to [`ComponentSpec::arena_summary_bit`].
            #[inline]
            pub const fn arena_summary_bit(self) -> Option<u64> {
                ComponentSpec::lookup(self).arena_summary_bit
            }

            /// Functional [`ComponentRole`] of this component kind (s-770).
            ///
            /// Single source of truth: delegates directly to [`ComponentSpec::role`].
            #[inline]
            pub const fn role(self) -> ComponentRole {
                ComponentSpec::lookup(self).role
            }
        }

        impl ComponentSpec {
            /// Look up the static [`ComponentSpec`] for `kind`.
            #[inline]
            pub const fn lookup(kind: ComponentKind) -> &'static ComponentSpec {
                match kind {
                    $(ComponentKind::$variant => &$spec,)+
                }
            }
        }

        /// All registered component specifications in deterministic order.
        pub static ALL_COMPONENT_SPECS: &[&ComponentSpec] = &[$(&$spec),+];

        // Compile-time invariants:
        // - discriminant 0 is reserved / fail-closed rejected by `from_u16` and `component_field_id`.
        // - every registered `ComponentSpec::kind` matches its table entry discriminant.
        const _: () = {
            $(
                assert!($disc >= 1, "ComponentKind wire discriminant must be >= 1");
                assert!(
                    $spec.kind as u16 == $disc,
                    "ComponentSpec::kind must match registered discriminant"
                );
            )+
        };
    };
}

define_component_registry! {
    Material = 1 => MATERIAL_COMPONENT_SPEC,
    Light = 2 => LIGHT_COMPONENT_SPEC,
    /// Sandboxed Dual-AST reactive logic node (S15).
    Logic = 3 => LOGIC_COMPONENT_SPEC,
    /// Object boundary marker (Resonite ObjectRoot · s-714). Fields: none (Enabled via SetComponentEnabled).
    ObjectRoot = 4 => OBJECT_ROOT_COMPONENT_SPEC,
    /// Grab capability marker (execution projection · s-715).
    Grabbable = 5 => GRABBABLE_COMPONENT_SPEC,
    /// Procedural box mesh params (shape SSoT · s-714 / s-715).
    BoxMesh = 6 => BOX_MESH_COMPONENT_SPEC,
    /// Draw binding Mesh Ref + Material Ref (summary ownership moves here in s-715).
    MeshRenderer = 7 => MESH_RENDERER_COMPONENT_SPEC,
    /// Box collider half-extent (execution projection · s-715).
    BoxCollider = 8 => BOX_COLLIDER_COMPONENT_SPEC,
    /// Procedural UV sphere mesh params (radius + segments preset · s-772).
    SphereMesh = 9 => SPHERE_MESH_COMPONENT_SPEC,
    /// Sphere collider radius (Ring 2 `ColliderShape::SPHERE` · s-772).
    SphereCollider = 10 => SPHERE_COLLIDER_COMPONENT_SPEC,
    /// World-space UIX 2D UI canvas board (1 canvas = 1 OBB panel).
    Canvas = 11 => UI_CANVAS_COMPONENT_SPEC,
    /// Anchored / offset 2D rectangle under a `Canvas`.
    RectTransform = 12 => UI_RECT_COMPONENT_SPEC,
    /// Vertical stack layout container under a `Canvas`.
    VerticalLayout = 13 => VERTICAL_LAYOUT_COMPONENT_SPEC,
    /// Rounded SDF box fill and border under a `Canvas`.
    Image = 14 => UI_IMAGE_COMPONENT_SPEC,
    /// UTF-8 text label under a `Canvas`.
    Text = 15 => UI_TEXT_COMPONENT_SPEC,
    /// Interactive hover/press button emitting `UI_BUTTON_PULSE` under a `Canvas`.
    Button = 16 => UI_BUTTON_COMPONENT_SPEC,
    /// Physics dynamics body (`MotionType` + `Mass`; Ring 2 `COMP_RIGID_BODY` · s-787).
    RigidBody = 17 => RIGID_BODY_COMPONENT_SPEC,
    /// Procedural XZ quad mesh params (`Width` + `Depth` · s-812).
    QuadMesh = 18 => QUAD_MESH_COMPONENT_SPEC,
    /// Static content-addressed mesh via federated `alch://` Asset URI (s-814).
    StaticMesh = 19 => STATIC_MESH_COMPONENT_SPEC,
    /// Horizontal stack layout container under a `Canvas` (s-866).
    HorizontalLayout = 20 => HORIZONTAL_LAYOUT_COMPONENT_SPEC,
    /// Intrinsic sizing constraints and layout exclusion under a `Canvas` (s-866).
    LayoutElement = 21 => LAYOUT_ELEMENT_COMPONENT_SPEC,
    /// 0-DrawCall rectangular `clip_rect` mask under a `Canvas` (s-866).
    Mask = 22 => MASK_COMPONENT_SPEC,
    /// Interactive boolean toggle checkbox (`Checked` · Dual-AST source · s-868).
    Checkbox = 23 => CHECKBOX_COMPONENT_SPEC,
    /// Interactive `f32` slider (`Value` · local volatile drag + release Commit · Dual-AST source · s-868).
    Slider = 24 => SLIDER_COMPONENT_SPEC,
    /// 2D scrollable viewport container (local volatile scroll offset · s-868).
    ScrollRect = 25 => SCROLL_RECT_COMPONENT_SPEC,
    /// Ray-blocking interaction sink and laser cursor affordance hint under a `Canvas` (s-868).
    InteractionBlock = 26 => INTERACTION_BLOCK_COMPONENT_SPEC,
    /// SDF annular sector (outlined arc ring · 1 sector = 1 quad · s-869).
    OutlinedArc = 27 => OUTLINED_ARC_COMPONENT_SPEC,
    /// Polar annular sector layout container under a `Canvas` (s-869).
    ArcLayout = 28 => ARC_LAYOUT_COMPONENT_SPEC,
    /// Shared room SceneStore spatial inspector panel component (s-886; band `2900..=2999`).
    SceneInspector = 29 => SCENE_INSPECTOR_COMPONENT_SPEC,
    /// Shared Context Radial menu root marker (s-888; band `3000..=3099` reserved).
    ContextRadialRoot = 30 => CONTEXT_RADIAL_ROOT_COMPONENT_SPEC,
    /// Formula graph boundary root component (1 graph = 1 FormulaRoot parent Slot · s-909; band `3100..=3199`).
    FormulaRoot = 31 => FORMULA_ROOT_COMPONENT_SPEC,
    /// Typed multi-port Formula AST node component (1 node = 1 child Slot · s-909; band `3200..=3299`).
    FormulaNode = 32 => FORMULA_NODE_COMPONENT_SPEC,
    /// Procedural cone mesh params (radius + height + sides preset · s-926; band `3300..=3399`).
    ConeMesh = 33 => CONE_MESH_COMPONENT_SPEC,
    /// Cone collider params (radius + height + offset; Ring 2 `ColliderShape::CONE` · s-926; band `3400..=3499`).
    ConeCollider = 34 => CONE_COLLIDER_COMPONENT_SPEC,
    /// Common Tool (`DevTool`) marker component (s-936; band `3500..=3599` reserved).
    DevTool = 35 => DEV_TOOL_COMPONENT_SPEC,
    /// Shader asset root component (`Mode` / `Unpacked` / `SchemaVer` · s-1041; band `3600..=3699`).
    ShaderRoot = 36 => SHADER_ROOT_COMPONENT_SPEC,
    /// Typed multi-port Shader AST node component (1 node = 1 child Slot · s-1047; band `3700..=3799`).
    ShaderNode = 37 => SHADER_NODE_COMPONENT_SPEC,
    /// Content-addressed 2D texture asset component via `alch://` URI (s-1042; band `3800..=3899`).
    Texture2D = 38 => TEXTURE_2D_COMPONENT_SPEC,
    /// Standard Toon (lilToon core) material component (s-1043; band `3900..=3999`).
    LilToonMaterial = 39 => LILTOON_MATERIAL_COMPONENT_SPEC,
    /// Common Tool (`FluxTool`) marker component (s-1058; band `4000..=4099` reserved).
    FluxTool = 40 => FLUX_TOOL_COMPONENT_SPEC,
    /// Shared room SceneStore spatial node browser panel component (s-1059; band `4100..=4199`).
    NodeBrowser = 41 => NODE_BROWSER_COMPONENT_SPEC,
    /// Single-line interactive UTF-8 text input field under a `Canvas` (s-1119; band `4200..=4299`).
    TextField = 42 => TEXT_FIELD_COMPONENT_SPEC,
    /// Top-most modal overlay blocking background pointer/ray penetration (s-1119; band `4300..=4399`).
    ModalOverlay = 43 => MODAL_OVERLAY_COMPONENT_SPEC,
    /// Uniform 2D grid layout container under a `Canvas` (s-1119; band `4400..=4499`).
    GridLayout = 44 => GRID_LAYOUT_COMPONENT_SPEC,
    /// Content-driven size fitter for UI containers under a `Canvas` (s-1119; band `4500..=4599`).
    ContentSizeFitter = 45 => CONTENT_SIZE_FITTER_COMPONENT_SPEC,
    /// Summoned / saved avatar prefab root marker and ownership metadata (s-1148; band `4600..=4699`).
    AvatarRoot = 46 => AVATAR_ROOT_COMPONENT_SPEC,
    /// Volatile equipped-avatar reference attached to a participant `user_root` (s-1148; band `4700..=4799`).
    AvatarWearer = 47 => AVATAR_WEARER_COMPONENT_SPEC,
    /// Planar reflection surface marker attached alongside `QuadMesh` + `MeshRenderer` (band `4800..=4899`).
    PlanarMirror = 48 => PLANAR_MIRROR_COMPONENT_SPEC,
}

/// Maximum number of direct child categories per level in the Spatial Lens Attach browser
/// (matches the 4-bit `sub_slot` capacity of `ACTION_ATTACH_SELECT_CATEGORY` · s-771).
pub const MAX_CATEGORY_PATH_SUBCATEGORIES: usize = 16;

/// Deterministic listing of direct child categories and direct components under a
/// [`ComponentSpec::category_path`] prefix (s-771).
///
/// Guarantees:
/// - `subcategories` contains unique non-empty child segment names directly below `prefix`,
///   sorted lexicographically ascending.
/// - `components` contains unique specs (deduplicated by `ComponentKind`) whose `category_path`
///   equals `prefix`, sorted by `(spec.title, spec.kind.as_u16())`.
/// - Empty categories (no registered component under that subtree) never appear.
/// - Display ordering for mixed levels is `subcategories` first, then `components`.
#[derive(Clone, Default)]
pub struct CategoryPathChildren {
    pub subcategories: Vec<&'static str>,
    pub components: Vec<&'static ComponentSpec>,
}

impl std::fmt::Debug for CategoryPathChildren {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CategoryPathChildren")
            .field("subcategories", &self.subcategories)
            .field(
                "components",
                &self
                    .components
                    .iter()
                    .map(|s| (s.kind, s.title))
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl CategoryPathChildren {
    /// True when neither direct subcategories nor direct components exist under this prefix.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.subcategories.is_empty() && self.components.is_empty()
    }
}

/// Derive direct child categories and direct [`ComponentSpec`] entries under `prefix` from an
/// arbitrary spec slice (s-771).
///
/// Fail-closed: specs with empty `category_path` or any empty segment are ignored, and a `prefix`
/// containing an empty segment yields an empty listing.
pub fn category_path_children_from(
    specs: &[&'static ComponentSpec],
    prefix: &[&str],
) -> CategoryPathChildren {
    if prefix.iter().any(|seg| seg.is_empty()) {
        return CategoryPathChildren::default();
    }
    let mut subcategories = Vec::new();
    let mut components = Vec::new();
    for &spec in specs {
        let path = spec.category_path;
        if path.is_empty() || path.iter().any(|seg| seg.is_empty()) {
            continue;
        }
        if path.len() < prefix.len() || &path[..prefix.len()] != prefix {
            continue;
        }
        if path.len() == prefix.len() {
            components.push(spec);
        } else {
            subcategories.push(path[prefix.len()]);
        }
    }
    subcategories.sort_unstable();
    subcategories.dedup();
    // Deduplicate by ComponentKind using a deterministic `(kind, title)` order before sorting
    // by display `(title, kind.as_u16())`, preventing duplicate UI rows on redundant spec input.
    components.sort_unstable_by(|a, b| {
        a.kind
            .as_u16()
            .cmp(&b.kind.as_u16())
            .then_with(|| a.title.cmp(b.title))
    });
    components.dedup_by_key(|s| s.kind.as_u16());
    components.sort_unstable_by(|a, b| {
        a.title
            .cmp(b.title)
            .then_with(|| a.kind.as_u16().cmp(&b.kind.as_u16()))
    });
    CategoryPathChildren {
        subcategories,
        components,
    }
}

/// Derive direct child categories and direct [`ComponentSpec`] entries under `prefix` from
/// [`ALL_COMPONENT_SPECS`] (s-771).
#[inline]
pub fn category_path_children(prefix: &[&str]) -> CategoryPathChildren {
    category_path_children_from(ALL_COMPONENT_SPECS, prefix)
}

/// Specs in `category` (deterministic [`ALL_COMPONENT_SPECS`] order). Empty categories yield empty.
#[inline]
pub fn component_specs_in_category(category: ComponentCategory) -> Vec<&'static ComponentSpec> {
    ALL_COMPONENT_SPECS
        .iter()
        .copied()
        .filter(|spec| spec.category == category)
        .collect()
}

/// Specs matching `role` (deterministic [`ALL_COMPONENT_SPECS`] order · s-770).
#[inline]
pub fn component_specs_with_role(role: ComponentRole) -> Vec<&'static ComponentSpec> {
    ALL_COMPONENT_SPECS
        .iter()
        .copied()
        .filter(|spec| spec.role == role)
        .collect()
}

/// Non-empty categories with their kinds (for component browser · s-716).
#[inline]
pub fn categories_with_component_specs() -> Vec<(ComponentCategory, Vec<&'static ComponentSpec>)> {
    ComponentCategory::ALL
        .iter()
        .copied()
        .filter_map(|category| {
            let specs = component_specs_in_category(category);
            (!specs.is_empty()).then_some((category, specs))
        })
        .collect()
}

/// Look up any sparse [`FieldSpec`] (node-level or component-level) by wire `field_id`.
pub fn lookup_field_spec(field_id: u32) -> Option<&'static FieldSpec> {
    if let Some(spec) = NODE_FIELD_SPECS.iter().find(|f| f.field_id == field_id) {
        return Some(spec);
    }
    for comp in ALL_COMPONENT_SPECS {
        if let Some(spec) = comp.field(field_id) {
            return Some(spec);
        }
    }
    None
}
