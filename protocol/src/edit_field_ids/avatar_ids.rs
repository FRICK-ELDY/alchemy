//! Avatar component field IDs (`AvatarRoot` / `AvatarWearer` · s-1148).
//!
//! Guarantees:
//! - Reserves disjoint `100`-slot bands for ComponentKind `46..=47` (`4600..=4799`).
//! - Does not bump `PROTOCOL_PIN` or modify frozen legacy fields (`1..=99`).
//!
//! Non-guarantees:
//! - Wire encoding/decoding or validation (see [`crate::edit_field`]).

// --- AvatarRoot (ComponentKind = 46 → band 4600..=4699; s-1148) ---
/// AvatarRoot federated Asset URI (`alch://[<authority>]/blob/<64-hex>` or `""` unset; UTF-8 ≤ `MAX_ASSET_URI_BYTES`).
pub const AVATAR_ASSET_URI: u32 = 4600;
/// AvatarRoot summoner/owner subject identifier (`bytes`, UTF-8 ≤ `MAX_AVATAR_OWNER_SUB_BYTES`, trimmed, no control chars).
pub const AVATAR_OWNER_SUB: u32 = 4601;
/// AvatarRoot standing eye height in meters (`f32` LE, finite in `AVATAR_EYE_HEIGHT_MIN_M..=AVATAR_EYE_HEIGHT_MAX_M`; default `1.6`).
pub const AVATAR_EYE_HEIGHT_M: u32 = 4602;
/// AvatarRoot schema version (`u32` LE, `1..=1`; default `1`; unknown versions fail closed).
pub const AVATAR_SCHEMA_VERSION: u32 = 4603;

// --- AvatarWearer (ComponentKind = 47 → band 4700..=4799; s-1148) ---
/// AvatarWearer currently equipped avatar federated Asset URI (`alch://[<authority>]/blob/<64-hex>` or `""` unequipped).
pub const AVATAR_WEARER_ASSET_URI: u32 = 4700;
/// AvatarWearer source `AvatarRoot` entity reference (`u32` LE `EntityRef`; `0` = unset / direct Drive equip).
pub const AVATAR_WEARER_SOURCE_NODE: u32 = 4701;
