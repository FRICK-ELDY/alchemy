//! Data contracts, budgets, and diagnostics for Unity lilToon / VRM MToon import mapping (s-1053).
//!
//! # Guarantees
//! - Pure Rust (`#![forbid(unsafe_code)]`), `wasm32-unknown-unknown` compatible, zero external JSON deps.
//! - [`LilToonImportResult::material`] always satisfies [`LilToonMaterialView::is_valid`].
//! - Diagnostic vectors are hard-capped by [`ImportBudget::max_diagnostics`] so adversarial inputs
//!   cannot exhaust memory via warning amplification.
//!
//! # Non-guarantees
//! - Texture asset fetching, decoding, or `Texture2D` `ComponentId` allocation.

use std::collections::BTreeMap;
use std::fmt;

use alchemy_shared_sim::{LilToonCullMode, LilToonMaterialView};

/// Default maximum JSON payload size accepted by the Pure Rust parser (2 MiB).
pub const MAX_IMPORT_JSON_BYTES: usize = 2 * 1024 * 1024;

/// Default maximum JSON nesting depth accepted by the Pure Rust parser.
pub const MAX_IMPORT_JSON_DEPTH: usize = 32;

/// Default maximum number of properties inspected per material map/object.
pub const MAX_IMPORT_PROPERTIES: usize = 512;

/// Default maximum number of materials extracted from a single glTF/GLB JSON document.
pub const MAX_IMPORT_MATERIALS: usize = 256;

/// Default maximum number of warnings or clamp records stored per material import.
pub const MAX_IMPORT_DIAGNOSTICS: usize = 256;

/// Unity lilToon `_OutlineWidth` scale factor converting Unity cm-based values to meters.
///
/// Unity lilToon's default `_OutlineWidth = 0.05` maps to `0.0005` m; `1.0` maps to `0.01` m (1 cm).
/// Clamped fail-closed to `0.0..=MAX_OUTLINE_WIDTH` (`0.25` m).
pub const UNITY_LILTOON_OUTLINE_WIDTH_TO_METERS: f32 = 0.01;

/// Resource limits for bounded, fail-closed material metadata parsing and mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportBudget {
    pub max_json_bytes: usize,
    pub max_json_depth: usize,
    pub max_properties: usize,
    pub max_materials: usize,
    pub max_diagnostics: usize,
}

impl Default for ImportBudget {
    fn default() -> Self {
        Self {
            max_json_bytes: MAX_IMPORT_JSON_BYTES,
            max_json_depth: MAX_IMPORT_JSON_DEPTH,
            max_properties: MAX_IMPORT_PROPERTIES,
            max_materials: MAX_IMPORT_MATERIALS,
            max_diagnostics: MAX_IMPORT_DIAGNOSTICS,
        }
    }
}

/// Typed property value accepted by [`crate::liltoon_import::map_liltoon_properties`].
#[derive(Clone, Debug, PartialEq)]
pub enum LilToonImportValue {
    Bool(bool),
    Int(i64),
    Float(f32),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Text(String),
    TextureIndex(usize),
    Null,
}

/// Deterministic ordered property map for Unity / VRChat lilToon materials.
pub type LilToonPropertyMap = BTreeMap<String, LilToonImportValue>;

/// Reference to an imported texture slot before `Texture2D` component resolution.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TextureImportRef {
    /// Asset name, relative path, or `alch://` URI from a Unity material export.
    Name(String),
    /// 0-based index into a glTF/GLB document's `textures` array.
    GltfTextureIndex(usize),
}

/// Texture references resolved for the 7 Alchemy `LilToonMaterial` texture slots.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LilToonTextureRefs {
    pub base_color: Option<TextureImportRef>,
    pub normal: Option<TextureImportRef>,
    pub shadow_mask: Option<TextureImportRef>,
    pub emission: Option<TextureImportRef>,
    pub alpha_mask: Option<TextureImportRef>,
    pub matcap: Option<TextureImportRef>,
    pub outline_width_mask: Option<TextureImportRef>,
}

/// Source format detected during material import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportSourceKind {
    UnityLilToon,
    VrmMToon10,
    GltfPbrFallback,
}

/// Category of non-fatal warning recorded during fail-closed material mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportWarningKind {
    UnknownProperty,
    UnsupportedFeature,
    MissingTexture,
    TypeMismatch,
    UnknownEnumValue,
    UnsupportedSpecVersion,
    PropertyBudgetExceeded,
}

/// Single diagnostic warning produced during material import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportWarning {
    pub key: String,
    pub kind: ImportWarningKind,
    pub detail: String,
}

/// Record of a non-finite or out-of-range numeric value clamped fail-closed.
#[derive(Clone, Debug, PartialEq)]
pub struct ClampRecord {
    pub key: String,
    pub field: &'static str,
    pub original: f32,
    pub clamped: f32,
}

/// Bounded diagnostics collected during a single material conversion.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportDiagnostics {
    pub warnings: Vec<ImportWarning>,
    pub clamps: Vec<ClampRecord>,
    pub unsupported_keys: Vec<String>,
    pub truncated: bool,
}

impl ImportDiagnostics {
    /// Push a warning up to `max_diagnostics`, setting [`Self::truncated`] on overflow.
    pub(crate) fn push_warning(
        &mut self,
        max_diagnostics: usize,
        key: impl Into<String>,
        kind: ImportWarningKind,
        detail: impl Into<String>,
    ) {
        if self.warnings.len() >= max_diagnostics {
            self.truncated = true;
            return;
        }
        self.warnings.push(ImportWarning {
            key: key.into(),
            kind,
            detail: detail.into(),
        });
    }

    /// Record an unsupported/unknown key and a matching warning, bounded by `max_diagnostics`.
    pub(crate) fn push_unsupported_key(
        &mut self,
        max_diagnostics: usize,
        key: impl Into<String>,
        kind: ImportWarningKind,
        detail: impl Into<String>,
    ) {
        let key_str = key.into();
        if self.unsupported_keys.len() < max_diagnostics {
            self.unsupported_keys.push(key_str.clone());
        } else {
            self.truncated = true;
        }
        self.push_warning(max_diagnostics, key_str, kind, detail);
    }

    /// Record a numeric clamp up to `max_diagnostics`, setting [`Self::truncated`] on overflow.
    pub(crate) fn push_clamp(
        &mut self,
        max_diagnostics: usize,
        key: impl Into<String>,
        field: &'static str,
        original: f32,
        clamped: f32,
    ) {
        if self.clamps.len() >= max_diagnostics {
            self.truncated = true;
            return;
        }
        self.clamps.push(ClampRecord {
            key: key.into(),
            field,
            original,
            clamped,
        });
    }
}

/// Fatal parse/budget errors returned before mapping can proceed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LilToonImportError {
    InputTooLarge { bytes: usize, max_bytes: usize },
    NestingTooDeep { max_depth: usize },
    TooManyMaterials { count: usize, max_materials: usize },
    InvalidJson { offset: usize, message: String },
    RootNotObject,
}

impl fmt::Display for LilToonImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge { bytes, max_bytes } => {
                write!(f, "import JSON {bytes} bytes exceeds budget {max_bytes}")
            }
            Self::NestingTooDeep { max_depth } => {
                write!(f, "import JSON exceeds max nesting depth {max_depth}")
            }
            Self::TooManyMaterials {
                count,
                max_materials,
            } => {
                write!(
                    f,
                    "glTF document material count {count} exceeds budget {max_materials}"
                )
            }
            Self::InvalidJson { offset, message } => {
                write!(f, "invalid import JSON at byte {offset}: {message}")
            }
            Self::RootNotObject => write!(f, "import JSON root must be an object"),
        }
    }
}

impl std::error::Error for LilToonImportError {}

/// Deterministic output of importing a Unity lilToon or VRM MToon material.
#[derive(Clone, Debug, PartialEq)]
pub struct LilToonImportResult {
    pub material_name: Option<String>,
    pub source_kind: ImportSourceKind,
    pub material: LilToonMaterialView,
    pub textures: LilToonTextureRefs,
    pub diagnostics: ImportDiagnostics,
}

/// Helper for mapping Unity `CullMode` integer values (`0=Off, 1=Front, 2=Back`) to Alchemy.
#[inline]
pub(crate) fn map_unity_cull_int(raw: i64) -> Option<LilToonCullMode> {
    match raw {
        0 => Some(LilToonCullMode::Off),
        1 => Some(LilToonCullMode::Front),
        2 => Some(LilToonCullMode::Back),
        _ => None,
    }
}
