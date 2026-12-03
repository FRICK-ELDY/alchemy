//! Local IME paint / snapshot apply helpers (x011a / P2-2).
//!
//! Guarantees: secret focus never adopts OS composition; generation gate skips no-ops.
//! Non-guarantees: underline / caret polish; macOS/Linux TSF parity.

use crate::surface::{ImeFace, ImeSnapshot};

/// Outcome of applying a Desktop-published IME snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImeSnapshotApply {
    /// Same generation — no work.
    Unchanged,
    /// Secret focus: drop any local composition paint / IME chrome.
    ClearedForSecret { had_paint: bool },
    /// Non-secret: adopt preedit / candidates / IME chrome.
    Applied { preedit_changed: bool },
}

/// Generation-gated snapshot decision (testable without full SystemUi).
pub fn plan_ime_snapshot_apply(
    snap: &ImeSnapshot,
    last_generation: u64,
    focus_is_secret: bool,
    local_preedit: &str,
    local_preedit_paint_empty: bool,
    candidates_visible: bool,
    keyboard_ime_on: bool,
) -> ImeSnapshotApply {
    if snap.generation == last_generation {
        return ImeSnapshotApply::Unchanged;
    }
    if focus_is_secret {
        let had_paint = !local_preedit.is_empty()
            || !local_preedit_paint_empty
            || candidates_visible
            || keyboard_ime_on;
        return ImeSnapshotApply::ClearedForSecret { had_paint };
    }
    ImeSnapshotApply::Applied {
        preedit_changed: local_preedit != snap.preedit.as_str(),
    }
}

/// Face label for IME-off chrome after secret clear.
pub fn ime_off_face_label() -> &'static str {
    ImeFace::off_label()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_snapshot_clears_without_adopting_preedit() {
        let snap = ImeSnapshot {
            generation: 2,
            preedit: "にほん".into(),
            candidates: vec!["日本".into()],
            selected: Some(0),
            ime_open: true,
            face: ImeFace::Japanese,
        };
        let plan = plan_ime_snapshot_apply(&snap, 1, true, "stale", true, false, true);
        assert_eq!(plan, ImeSnapshotApply::ClearedForSecret { had_paint: true });
    }

    #[test]
    fn same_generation_is_noop() {
        let snap = ImeSnapshot {
            generation: 1,
            ..Default::default()
        };
        assert_eq!(
            plan_ime_snapshot_apply(&snap, 1, false, "", true, false, false),
            ImeSnapshotApply::Unchanged
        );
    }
}
