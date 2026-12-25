//! Avatar component specifications (`AvatarRoot` / `AvatarWearer` · s-1148).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Exposes `AVATAR_ROOT_COMPONENT_SPEC` (`k = 46`, band `4600..=4699`) and
//!   `AVATAR_WEARER_COMPONENT_SPEC` (`k = 47`, band `4700..=4799`).
//!
//! Non-guarantees:
//! - Ownership / wear ACL enforcement (see `host-server::edit::acl::avatar`).
//! - Humanoid bone arrays, secondary bone XPBD, or GPU skinning (kept client-local; §4.3).

mod avatar_root;
mod avatar_wearer;

pub use avatar_root::{AVATAR_ROOT_COMPONENT_SPEC, AVATAR_ROOT_FIELD_SPECS};
pub use avatar_wearer::{AVATAR_WEARER_COMPONENT_SPEC, AVATAR_WEARER_FIELD_SPECS};
