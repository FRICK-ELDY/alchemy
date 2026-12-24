//! Edit-lane reject codes (`EditCommit.reject_reason` · x00b2 / x00b3 / x00b7).

/// `EditCommit.reject_reason` codes (x00b2 / x00b3 / x00b7).
pub mod edit_reject {
    pub const NONE: u32 = 0;
    pub const AUTH: u32 = 1;
    pub const RATE: u32 = 2;
    pub const SIG: u32 = 3;
    pub const OP_UNSUPPORTED: u32 = 4;
    pub const OPS_COUNT: u32 = 5;
    pub const PAYLOAD: u32 = 6;
    pub const WORLD: u32 = 7;
    /// Optimistic lock failed (`expected_parent` / `expected_value_hash`).
    pub const STALE_PRECONDITION: u32 = 8;
    pub const NOT_FOUND: u32 = 9;
    pub const CYCLE: u32 = 10;
    /// Ready delivery / FrameBridge queue / tick-barrier apply failed
    /// (mirrors rolled back when applicable; tip unchanged).
    pub const APPLY: u32 = 11;
    /// Scene writer forbidden / active-host Save rejected by world (x00b7).
    pub const SAVE_FORBIDDEN: u32 = 12;
    /// Save packed CAS exhausted / revision conflict (x00b7).
    pub const SAVE_CONFLICT: u32 = 13;
    /// SoftLease held by another actor (x00e2 structural edit lock).
    pub const SOFT_LEASE: u32 = 14;
}
