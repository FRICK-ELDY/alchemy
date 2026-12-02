//! XR ↔ Desktop OS IME bridge (x0102 / P0-1).
//!
//! Guarantees: generation-tagged snapshot (preedit + candidates + IME open + face);
//! XR key inject queue; one-shot candidate select; [`foreground_allows_inject`] denies
//! SendInput when companion HWND ≠ OS foreground (opaque handle compare). Desktop owns
//! OS IME / IMM/TSF / input-language (HKL) cycle; XR never calls Win32.
//! Non-guarantees: full TSF chrome parity; macOS/Linux XR IME; logging composition text;
//! focus acquisition itself (`focus_window` remains best-effort).
//!
//! Language model: [`ImeKeyInject::ImeToggle`] = open/close **current** profile;
//! [`ImeKeyInject::ImeCycleProfile`] = next installed OS input language. Face labels
//! come from the Desktop snapshot so chrome stays script-agnostic.

use std::sync::Mutex;

/// Script face for XR chrome (derived from OS input language / HKL).
///
/// Not a full locale database — only what the official KB needs to label keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ImeFace {
    /// Latin / unknown — toggle shows a generic mark when open.
    #[default]
    Latin,
    Japanese,
    Korean,
    Chinese,
    Other,
}

impl ImeFace {
    /// Label on the IME toggle while the profile is open.
    pub fn on_label(self) -> &'static str {
        match self {
            Self::Latin => "IME",
            Self::Japanese => "あ",
            Self::Korean => "한",
            Self::Chinese => "中",
            Self::Other => "IME",
        }
    }

    /// Label while IME is closed (direct Latin input).
    pub const fn off_label() -> &'static str {
        "A"
    }
}

/// Snapshot of OS composition state for XR paint (x0102).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImeSnapshot {
    pub generation: u64,
    pub preedit: String,
    pub candidates: Vec<String>,
    /// OS-highlighted candidate index when known.
    pub selected: Option<u32>,
    /// IMM / IME open status for the **current** input profile.
    pub ime_open: bool,
    /// Active input-language face (Ja / Ko / Zh / …).
    pub face: ImeFace,
}

impl ImeSnapshot {
    /// When OS returns no candidate list (common under modern MS-IME/TSF), mirror
    /// the current preedit as a single selectable cell so the XR strip stays visible.
    pub fn ensure_visible_composition_candidates(&mut self) {
        if self.candidates.iter().any(|s| !s.is_empty()) {
            return;
        }
        if self.preedit.is_empty() {
            return;
        }
        self.candidates = vec![self.preedit.clone()];
        self.selected = Some(0);
    }
}

/// Whether SendInput may target the companion window given opaque HWND values.
///
/// `our` / `foreground` are platform handles (Win32 `HWND` as `isize`). Missing or
/// zero ⇒ deny. Equality is the only accept path — no focus steal is implied.
///
/// Used by the Windows IME bridge; kept unconditional so Linux CI can unit-test the
/// pure gate without compiling `ime_bridge_win`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn foreground_allows_inject(our: Option<isize>, foreground: Option<isize>) -> bool {
    match (our, foreground) {
        (Some(o), Some(f)) if o != 0 && f != 0 => o == f,
        _ => false,
    }
}

/// Keys XR official KB asks Desktop to inject into the companion HWND / OS IME.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeKeyInject {
    Char(char),
    Space,
    Backspace,
    Enter,
    /// Toggle open/close on the **current** OS input profile (language-agnostic).
    ImeToggle,
    /// Activate the next installed OS input language / keyboard layout (HKL cycle).
    ImeCycleProfile,
    /// Cancel open composition via IMM `CPS_CANCEL` — **never** `VK_ESCAPE` (Dash toggle).
    CancelComposition,
}

/// Shared XR → Desktop IME control + Desktop → XR composition mirror.
#[derive(Debug, Default)]
pub struct ImeBridge {
    snapshot: Mutex<ImeSnapshot>,
    inject_queue: Mutex<Vec<ImeKeyInject>>,
    candidate_select: Mutex<Option<u32>>,
}

impl ImeBridge {
    pub fn publish_snapshot(&self, mut snap: ImeSnapshot) {
        snap.ensure_visible_composition_candidates();
        let Ok(mut slot) = self.snapshot.lock() else {
            return;
        };
        // Skip no-op publishes so XR does not rebuild every poll frame.
        if slot.preedit == snap.preedit
            && slot.candidates == snap.candidates
            && slot.selected == snap.selected
            && slot.ime_open == snap.ime_open
            && slot.face == snap.face
        {
            return;
        }
        snap.generation = slot.generation.saturating_add(1);
        *slot = snap;
    }

    /// Clear composition mirror (focus lost / Disabled / Hide).
    pub fn clear_snapshot(&self) {
        let Ok(mut slot) = self.snapshot.lock() else {
            return;
        };
        let gen = slot.generation.saturating_add(1);
        *slot = ImeSnapshot {
            generation: gen,
            ..ImeSnapshot::default()
        };
    }

    pub fn snapshot(&self) -> ImeSnapshot {
        self.snapshot.lock().map(|g| g.clone()).unwrap_or_default()
    }

    /// Hot-path read for KeyEvent gating (avoids cloning the full snapshot).
    pub fn ime_open(&self) -> bool {
        self.snapshot.lock().map(|g| g.ime_open).unwrap_or(false)
    }

    pub fn push_inject(&self, key: ImeKeyInject) {
        if let Ok(mut q) = self.inject_queue.lock() {
            q.push(key);
        }
    }

    pub fn drain_injects(&self) -> Vec<ImeKeyInject> {
        self.inject_queue
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    pub fn request_candidate_select(&self, index: u32) {
        if let Ok(mut slot) = self.candidate_select.lock() {
            *slot = Some(index);
        }
    }

    pub fn take_candidate_select(&self) -> Option<u32> {
        self.candidate_select
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_allows_inject_only_when_handles_match() {
        assert!(foreground_allows_inject(Some(0x1000), Some(0x1000)));
        assert!(!foreground_allows_inject(Some(0x1000), Some(0x2000)));
        assert!(
            !foreground_allows_inject(Some(0x1000), None),
            "missing foreground must deny inject"
        );
        assert!(
            !foreground_allows_inject(None, Some(0x1000)),
            "missing companion hwnd must deny inject"
        );
        assert!(
            !foreground_allows_inject(Some(0), Some(0)),
            "zero handles must deny inject"
        );
        assert!(!foreground_allows_inject(None, None));
    }

    #[test]
    fn snapshot_generation_monotonic() {
        let b = ImeBridge::default();
        b.publish_snapshot(ImeSnapshot {
            preedit: "あ".into(),
            face: ImeFace::Japanese,
            ..Default::default()
        });
        let a = b.snapshot();
        b.publish_snapshot(ImeSnapshot {
            preedit: "亜".into(),
            candidates: vec!["亜".into()],
            selected: Some(0),
            face: ImeFace::Japanese,
            ..Default::default()
        });
        let c = b.snapshot();
        assert!(c.generation > a.generation);
        assert_eq!(c.preedit, "亜");
        assert_eq!(c.candidates, vec!["亜".to_string()]);
    }

    #[test]
    fn publish_skips_identical_payload() {
        let b = ImeBridge::default();
        b.publish_snapshot(ImeSnapshot {
            preedit: "にほん".into(),
            ime_open: true,
            face: ImeFace::Japanese,
            ..Default::default()
        });
        let g = b.snapshot().generation;
        b.publish_snapshot(ImeSnapshot {
            preedit: "にほん".into(),
            ime_open: true,
            face: ImeFace::Japanese,
            ..Default::default()
        });
        assert_eq!(b.snapshot().generation, g);
    }

    #[test]
    fn publish_bumps_when_face_changes() {
        let b = ImeBridge::default();
        b.publish_snapshot(ImeSnapshot {
            ime_open: true,
            face: ImeFace::Japanese,
            ..Default::default()
        });
        let g = b.snapshot().generation;
        b.publish_snapshot(ImeSnapshot {
            ime_open: true,
            face: ImeFace::Korean,
            ..Default::default()
        });
        assert!(b.snapshot().generation > g);
        assert_eq!(b.snapshot().face, ImeFace::Korean);
    }

    #[test]
    fn ensure_visible_fills_preedit_when_os_list_empty() {
        let mut snap = ImeSnapshot {
            preedit: "日本".into(),
            ..Default::default()
        };
        snap.ensure_visible_composition_candidates();
        assert_eq!(snap.candidates, vec!["日本".to_string()]);
        assert_eq!(snap.selected, Some(0));
    }

    #[test]
    fn ensure_visible_preserves_os_candidates() {
        let mut snap = ImeSnapshot {
            preedit: "にほん".into(),
            candidates: vec!["日本".into(), "二本".into()],
            selected: Some(1),
            ..Default::default()
        };
        snap.ensure_visible_composition_candidates();
        assert_eq!(snap.candidates.len(), 2);
        assert_eq!(snap.selected, Some(1));
    }

    #[test]
    fn face_labels_cover_scripts() {
        assert_eq!(ImeFace::Japanese.on_label(), "あ");
        assert_eq!(ImeFace::Korean.on_label(), "한");
        assert_eq!(ImeFace::Chinese.on_label(), "中");
        assert_eq!(ImeFace::off_label(), "A");
    }

    #[test]
    fn inject_queue_fifo() {
        let b = ImeBridge::default();
        b.push_inject(ImeKeyInject::Char('k'));
        b.push_inject(ImeKeyInject::ImeToggle);
        b.push_inject(ImeKeyInject::ImeCycleProfile);
        assert_eq!(
            b.drain_injects(),
            vec![
                ImeKeyInject::Char('k'),
                ImeKeyInject::ImeToggle,
                ImeKeyInject::ImeCycleProfile
            ]
        );
        assert!(b.drain_injects().is_empty());
    }

    #[test]
    fn ime_open_tracks_publish_without_full_clone_contract() {
        let b = ImeBridge::default();
        assert!(!b.ime_open());
        b.publish_snapshot(ImeSnapshot {
            ime_open: true,
            face: ImeFace::Japanese,
            ..Default::default()
        });
        assert!(b.ime_open());
        b.publish_snapshot(ImeSnapshot {
            ime_open: false,
            face: ImeFace::Japanese,
            ..Default::default()
        });
        assert!(!b.ime_open());
    }
}
