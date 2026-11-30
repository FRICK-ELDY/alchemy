//! XR ↔ Desktop OS IME bridge (x0102).
//!
//! Guarantees: generation-tagged snapshot (preedit + candidates); XR key inject
//! queue; one-shot candidate select. Desktop owns OS IME / IMM; XR never calls
//! Win32. Non-guarantees: TSF-only IME parity; macOS/Linux XR IME; logging of
//! composition secrets (do not log snapshot text).

use std::sync::Mutex;

/// Snapshot of OS composition state for XR paint (x0102).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImeSnapshot {
    pub generation: u64,
    pub preedit: String,
    pub candidates: Vec<String>,
    /// OS-highlighted candidate index when known.
    pub selected: Option<u32>,
}

/// Keys XR official KB asks Desktop to inject into the companion HWND / OS IME.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeKeyInject {
    Char(char),
    Space,
    Backspace,
    Enter,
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
        let Ok(mut slot) = self.snapshot.lock() else {
            return;
        };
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
    fn snapshot_generation_monotonic() {
        let b = ImeBridge::default();
        b.publish_snapshot(ImeSnapshot {
            preedit: "あ".into(),
            ..Default::default()
        });
        let a = b.snapshot();
        b.publish_snapshot(ImeSnapshot {
            preedit: "亜".into(),
            candidates: vec!["亜".into()],
            selected: Some(0),
            ..Default::default()
        });
        let c = b.snapshot();
        assert!(c.generation > a.generation);
        assert_eq!(c.preedit, "亜");
        assert_eq!(c.candidates, vec!["亜".to_string()]);
    }

    #[test]
    fn inject_queue_fifo() {
        let b = ImeBridge::default();
        b.push_inject(ImeKeyInject::Char('k'));
        b.push_inject(ImeKeyInject::Space);
        assert_eq!(
            b.drain_injects(),
            vec![ImeKeyInject::Char('k'), ImeKeyInject::Space]
        );
        assert!(b.drain_injects().is_empty());
    }
}
