//! Authoritative sim backend selection (x00ad / s-1122).
//!
//! Guarantees: `ALCHEMY_SIM_BACKEND` unset → [`SimBackendKind::EpochXpbd`];
//! `"epoch_xpbd"` parses; `"mvcc_xpbd"` (retired in s-1122) and unknown values
//! are **Err** (fail-closed, no silent fallback).

#![forbid(unsafe_code)]

/// Host 60Hz authority backend (s-1122: single `SimArena`-backed `EpochXpbd` path).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SimBackendKind {
    /// SimArena + XPBD（既定・唯一経路）。接触オン（`bounds: Some`）。
    #[default]
    EpochXpbd,
}

impl SimBackendKind {
    pub const ENV_KEY: &'static str = "ALCHEMY_SIM_BACKEND";

    /// Parse env. Unset / empty → [`Self::EpochXpbd`]. Unknown / retired → `Err`.
    pub fn from_env() -> Result<Self, String> {
        match std::env::var(Self::ENV_KEY) {
            Err(std::env::VarError::NotPresent) => Ok(Self::EpochXpbd),
            Err(e) => Err(format!("{} read failed: {e}", Self::ENV_KEY)),
            Ok(raw) => Self::parse(raw.trim()),
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        if s.is_empty() {
            return Ok(Self::EpochXpbd);
        }
        match s {
            "epoch_xpbd" => Ok(Self::EpochXpbd),
            "mvcc_xpbd" => Err(format!(
                "{}=mvcc_xpbd was retired in s-1122; use epoch_xpbd (SimArena)",
                Self::ENV_KEY
            )),
            other => Err(format!(
                "invalid {}={other:?}; expected epoch_xpbd",
                Self::ENV_KEY
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::EpochXpbd => "epoch_xpbd",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_known_and_default_empty() {
        assert_eq!(SimBackendKind::parse(""), Ok(SimBackendKind::EpochXpbd));
        assert_eq!(
            SimBackendKind::parse("epoch_xpbd"),
            Ok(SimBackendKind::EpochXpbd)
        );
    }

    #[test]
    fn parse_rejects_retired_mvcc_and_unknown() {
        let mvcc_err = SimBackendKind::parse("mvcc_xpbd").err().unwrap_or_default();
        assert!(mvcc_err.contains("retired"), "{mvcc_err}");
        let err = SimBackendKind::parse("rapier").err().unwrap_or_default();
        assert!(err.contains("invalid"), "{err}");
        assert!(err.contains("epoch_xpbd"), "{err}");
    }
}
