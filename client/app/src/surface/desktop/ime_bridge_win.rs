//! Windows IMM + SendInput helpers for XR IME bridge (x0102).
//!
//! Guarantees: best-effort candidate list via ImmGetCandidateListW; key inject via
//! SendInput; composition cancel / candidate select+complete via ImmNotifyIME;
//! empty candidates on failure (fail-open). Non-guarantees: TSF-only IMEs;
//! focus steals from other apps; logging composition text.

#![cfg(windows)]

use std::mem::size_of;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::Ime::{
    ImmGetCandidateListW, ImmGetContext, ImmNotifyIME, ImmReleaseContext, CANDIDATELIST,
    CPS_CANCEL, CPS_COMPLETE, NI_COMPOSITIONSTR, NI_SELECTCANDIDATESTR,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_BACK, VK_RETURN, VK_SPACE,
};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::surface::ime_bridge::{ImeKeyInject, ImeSnapshot};

/// Resolve companion HWND from a winit window.
pub fn hwnd_from_window(window: &Window) -> Option<HWND> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
        _ => None,
    }
}

/// Read IMM candidate list + keep caller-supplied preedit (from winit).
///
/// Uses an aligned `Vec<u32>` backing store so CANDIDATELIST / offset / UTF-16
/// reads do not form unaligned references.
pub fn read_ime_snapshot(hwnd: HWND, preedit: &str) -> ImeSnapshot {
    let mut snap = ImeSnapshot {
        preedit: preedit.to_string(),
        ..ImeSnapshot::default()
    };
    // SAFETY: `hwnd` is the live companion window; IMM context released before return.
    // Buffer is `Vec<u32>` (4-byte aligned). String offsets from IMM are byte offsets into
    // that buffer; we only read UTF-16 at even offsets and keep one slot per OS index.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.0.is_null() {
            return snap;
        }
        let size = ImmGetCandidateListW(himc, 0, None, 0);
        if size == 0 {
            let _ = ImmReleaseContext(hwnd, himc);
            return snap;
        }
        let words_len = (size as usize).div_ceil(size_of::<u32>());
        let mut words = vec![0u32; words_len];
        let written = ImmGetCandidateListW(
            himc,
            0,
            Some(words.as_mut_ptr().cast::<CANDIDATELIST>()),
            size,
        );
        let byte_len = size as usize;
        if written == 0 || byte_len < size_of::<CANDIDATELIST>() || words.len() < 6 {
            let _ = ImmReleaseContext(hwnd, himc);
            return snap;
        }
        // CANDIDATELIST: Size, Count, Selection, PageStart, PageSize, Offset[Count]…
        let count = (words[1] as usize).min(32);
        let selection = words[2];
        if (selection as usize) < count {
            snap.selected = Some(selection);
        }
        let offset_end = words.len().min(5 + count);
        let offsets = &words[5..offset_end];
        let base = words.as_ptr() as *const u8;
        for &off_u32 in offsets {
            let off = off_u32 as usize;
            // Preserve OS index alignment even on decode failure (empty placeholder).
            if off >= byte_len || !off.is_multiple_of(2) || off + 2 > byte_len {
                snap.candidates.push(String::new());
                continue;
            }
            let max_units = (byte_len - off) / 2;
            let mut units = Vec::with_capacity(max_units.min(64));
            for i in 0..max_units.min(64) {
                let p = base.add(off + i * 2) as *const u16;
                let u = p.read_unaligned();
                if u == 0 {
                    break;
                }
                units.push(u);
            }
            match String::from_utf16(&units) {
                Ok(s) if !s.is_empty() => snap.candidates.push(s),
                _ => snap.candidates.push(String::new()),
            }
        }
        let _ = ImmReleaseContext(hwnd, himc);
    }
    snap
}

/// Select candidate `index` then complete composition (Commit path · x0102 DoD).
pub fn select_candidate(hwnd: HWND, index: u32) {
    // SAFETY: live HWND; ImmNotifyIME select then CPS_COMPLETE is best-effort.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.0.is_null() {
            return;
        }
        // NI_SELECTCANDIDATESTR: dwIndex unused; dwValue = candidate index.
        let _ = ImmNotifyIME(himc, NI_SELECTCANDIDATESTR, Default::default(), index);
        // Finish composition so winit receives Ime::Commit (select-only is insufficient).
        let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_COMPLETE, 0);
        let _ = ImmReleaseContext(hwnd, himc);
    }
}

/// Cancel open composition without committing (Hide · never VK_ESCAPE / Dash toggle).
pub fn cancel_composition(hwnd: HWND) {
    // SAFETY: live HWND; CPS_CANCEL drops composition without Commit.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.0.is_null() {
            return;
        }
        let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
        let _ = ImmReleaseContext(hwnd, himc);
    }
}

/// Inject a logical key into the focused companion window via SendInput.
///
/// `CancelComposition` is handled by [`cancel_composition`] (needs HWND) — not here.
pub fn inject_key(key: &ImeKeyInject) {
    match key {
        ImeKeyInject::Char(c) => inject_unicode(*c),
        ImeKeyInject::Space => inject_vk(VK_SPACE),
        ImeKeyInject::Backspace => inject_vk(VK_BACK),
        ImeKeyInject::Enter => inject_vk(VK_RETURN),
        ImeKeyInject::CancelComposition => {
            // Must go through [`cancel_composition`] (needs HWND) — never VK_ESCAPE.
            debug_assert!(
                false,
                "ImeKeyInject::CancelComposition must use cancel_composition(hwnd), not inject_key"
            );
        }
    }
}

fn inject_vk(vk: VIRTUAL_KEY) {
    // SAFETY: KEYBDINPUT down/up pair; no pointer payloads.
    unsafe {
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: KEYBD_EVENT_FLAGS(0),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
        ];
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

fn inject_unicode(c: char) {
    let mut buf = [0u16; 2];
    let encoded = c.encode_utf16(&mut buf);
    // SAFETY: unicode key down/up for each UTF-16 unit.
    unsafe {
        for &unit in encoded.iter() {
            let inputs = [
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(0),
                            wScan: unit,
                            dwFlags: KEYEVENTF_UNICODE,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(0),
                            wScan: unit,
                            dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
            ];
            let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
        }
    }
}
