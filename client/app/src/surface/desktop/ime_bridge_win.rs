//! Windows IMM + TSF + SendInput helpers for XR IME bridge (x0102 / P0-1).
//!
//! Guarantees: best-effort candidates via ImmGetCandidateListW then TSF
//! `ITfCandidateListUIElement`; preedit fallback filled by [`ImeSnapshot::ensure_visible_composition_candidates`];
//! key inject via SendInput **VK** (not UNICODE — UNICODE bypasses IME) **only when**
//! [`companion_is_foreground`] (GetForegroundWindow == companion HWND);
//! [`reinforce_native_if_open`] before Char injects when already open (never force-open);
//! IME open toggle / HKL cycle; composition cancel / candidate select+complete via
//! ImmNotifyIME (**HWND-targeted** — intentionally outside the SendInput FG gate; late
//! Commit into a secret field is dropped by SystemUi);
//! empty OS lists on failure (fail-open).
//! Non-guarantees: full TSF chrome parity; focus acquisition (`focus_window` best-effort —
//! leading keys after steal may fail-closed discard until FG matches);
//! logging composition text.

#![cfg(windows)]

use std::mem::size_of;

use windows::core::Interface;
use windows::Win32::Foundation::{BOOL, HWND};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Input::Ime::{
    ImmGetCandidateListW, ImmGetContext, ImmGetConversionStatus, ImmGetOpenStatus, ImmNotifyIME,
    ImmReleaseContext, ImmSetConversionStatus, ImmSetOpenStatus, CANDIDATELIST, CPS_CANCEL,
    CPS_COMPLETE, IME_CMODE_NATIVE, IME_CONVERSION_MODE, IME_SENTENCE_MODE, NI_COMPOSITIONSTR,
    NI_SELECTCANDIDATESTR,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ActivateKeyboardLayout, GetKeyboardLayout, GetKeyboardLayoutList, SendInput, HKL, INPUT,
    INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    KLF_SETFORPROCESS, VIRTUAL_KEY, VK_0, VK_A, VK_BACK, VK_RETURN, VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_ThreadMgr, ITfCandidateListUIElement, ITfThreadMgr, ITfUIElement, ITfUIElementMgr,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::surface::ime_bridge::{foreground_allows_inject, ImeFace, ImeKeyInject, ImeSnapshot};

/// Resolve companion HWND from a winit window.
pub fn hwnd_from_window(window: &Window) -> Option<HWND> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
        _ => None,
    }
}

fn hwnd_raw(hwnd: HWND) -> Option<isize> {
    let p = hwnd.0 as isize;
    (p != 0).then_some(p)
}

/// True when `hwnd` is the current OS foreground window (SendInput destination).
pub fn companion_is_foreground(hwnd: HWND) -> bool {
    // SAFETY: GetForegroundWindow is a read-only query of the active top-level HWND.
    let fg = unsafe { GetForegroundWindow() };
    foreground_allows_inject(hwnd_raw(hwnd), hwnd_raw(fg))
}

/// If IME is already open, reinforce native conversion mode (no force-open).
///
/// Used before VK injects while composing so romanji stays in the IME — does not
/// reopen after the user toggled OFF (Latin KeyEvent path). Opening is only via
/// [`toggle_ime_open`] / [`open_ime_native`].
pub fn reinforce_native_if_open(hwnd: HWND) {
    // SAFETY: live HWND; read open then optionally set conversion — no ImmSetOpenStatus(true).
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.0.is_null() {
            return;
        }
        if !ImmGetOpenStatus(himc).as_bool() {
            let _ = ImmReleaseContext(hwnd, himc);
            return;
        }
        let mut conv = IME_CONVERSION_MODE(0);
        let mut sent = IME_SENTENCE_MODE(0);
        if ImmGetConversionStatus(himc, Some(&mut conv), Some(&mut sent)).as_bool() {
            let native = IME_CONVERSION_MODE(conv.0 | IME_CMODE_NATIVE.0);
            let _ = ImmSetConversionStatus(himc, native, sent);
        }
        let _ = ImmReleaseContext(hwnd, himc);
    }
}

/// Toggle IMM open status on the current profile. Closing cancels open composition first.
///
/// Returns the **new** open status (`false` after close, `true` after open).
pub fn toggle_ime_open(hwnd: HWND) -> bool {
    // SAFETY: live HWND; open/close + optional cancel are best-effort.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.0.is_null() {
            return false;
        }
        let open = ImmGetOpenStatus(himc).as_bool();
        if open {
            let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
            let _ = ImmSetOpenStatus(himc, BOOL(0));
            let _ = ImmReleaseContext(hwnd, himc);
            false
        } else {
            let _ = ImmReleaseContext(hwnd, himc);
            open_ime_native(hwnd);
            true
        }
    }
}

/// Cycle to the next installed OS keyboard layout / input language (HKL list).
///
/// Cancels open composition on `hwnd` first. No-op when fewer than two layouts.
pub fn cycle_input_profile(hwnd: HWND) {
    cancel_composition(hwnd);
    // SAFETY: GetKeyboardLayoutList / ActivateKeyboardLayout are process-local best-effort.
    unsafe {
        let count = GetKeyboardLayoutList(None);
        if count <= 1 {
            return;
        }
        let mut list = vec![HKL::default(); count as usize];
        let got = GetKeyboardLayoutList(Some(&mut list));
        if got <= 1 {
            return;
        }
        list.truncate(got as usize);
        let cur = GetKeyboardLayout(0);
        let idx = list.iter().position(|h| h.0 == cur.0).unwrap_or(0);
        let next = list[(idx + 1) % list.len()];
        let _ = ActivateKeyboardLayout(next, KLF_SETFORPROCESS);
    }
}

fn open_ime_native(hwnd: HWND) {
    // SAFETY: live HWND; open + native mode are best-effort before SendInput.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.0.is_null() {
            return;
        }
        let _ = ImmSetOpenStatus(himc, BOOL(1));
        let mut conv = IME_CONVERSION_MODE(0);
        let mut sent = IME_SENTENCE_MODE(0);
        if ImmGetConversionStatus(himc, Some(&mut conv), Some(&mut sent)).as_bool() {
            let native = IME_CONVERSION_MODE(conv.0 | IME_CMODE_NATIVE.0);
            let _ = ImmSetConversionStatus(himc, native, sent);
        } else {
            let _ = ImmSetConversionStatus(himc, IME_CMODE_NATIVE, IME_SENTENCE_MODE(0));
        }
        let _ = ImmReleaseContext(hwnd, himc);
    }
}

fn read_ime_open(hwnd: HWND) -> bool {
    // SAFETY: live HWND; ImmGetOpenStatus is read-only.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.0.is_null() {
            return false;
        }
        let open = ImmGetOpenStatus(himc).as_bool();
        let _ = ImmReleaseContext(hwnd, himc);
        open
    }
}

fn read_ime_face() -> ImeFace {
    // SAFETY: GetKeyboardLayout(0) reads this thread's active HKL.
    let hkl = unsafe { GetKeyboardLayout(0) };
    face_from_hkl(hkl)
}

fn face_from_hkl(hkl: HKL) -> ImeFace {
    // Low word of HKL is LANGID (primary + sublanguage).
    let langid = (hkl.0 as usize) & 0xffff;
    match langid {
        0x0411 => ImeFace::Japanese,
        0x0412 => ImeFace::Korean,
        // zh-CN / zh-TW / zh-HK / zh-SG (common installed packs).
        0x0804 | 0x0404 | 0x0c04 | 0x1004 => ImeFace::Chinese,
        0x0409 | 0x0809 | 0x0c09 => ImeFace::Latin, // en-US / en-GB / en-AU
        _ if langid != 0 => ImeFace::Other,
        _ => ImeFace::Latin,
    }
}

/// Read IMM candidate list + keep caller-supplied preedit (from winit).
///
/// Uses an aligned `Vec<u32>` backing store so CANDIDATELIST / offset / UTF-16
/// reads do not form unaligned references. Falls back to TSF UI element strings
/// when IMM returns empty (typical modern MS-IME).
pub fn read_ime_snapshot(hwnd: HWND, preedit: &str) -> ImeSnapshot {
    let mut snap = ImeSnapshot {
        preedit: preedit.to_string(),
        ime_open: read_ime_open(hwnd),
        face: read_ime_face(),
        ..ImeSnapshot::default()
    };
    fill_imm_candidates(hwnd, &mut snap);
    // TSF EnumUIElements is relatively expensive (CoCreateInstance). Only probe while
    // composing — conversion candidates appear with a non-empty preedit.
    if !snap.candidates.iter().any(|s| !s.is_empty()) && !preedit.is_empty() {
        if let Some((cands, sel)) = read_tsf_candidates() {
            snap.candidates = cands;
            snap.selected = sel;
        }
    }
    snap.ensure_visible_composition_candidates();
    snap
}

fn fill_imm_candidates(hwnd: HWND, snap: &mut ImeSnapshot) {
    // SAFETY: `hwnd` is the live companion window; IMM context released before return.
    // Buffer is `Vec<u32>` (4-byte aligned). String offsets from IMM are byte offsets into
    // that buffer; we only read UTF-16 at even offsets and keep one slot per OS index.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.0.is_null() {
            return;
        }
        let size = ImmGetCandidateListW(himc, 0, None, 0);
        if size == 0 {
            let _ = ImmReleaseContext(hwnd, himc);
            return;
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
            return;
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
}

/// Best-effort TSF candidate strings from the current thread's UI element manager.
fn read_tsf_candidates() -> Option<(Vec<String>, Option<u32>)> {
    // SAFETY: CoCreateInstance of CLSID_TF_ThreadMgr returns this thread's manager when
    // already activated; EnumUIElements / GetString are read-only best-effort.
    unsafe {
        let thread_mgr: ITfThreadMgr =
            CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER).ok()?;
        let ui_mgr: ITfUIElementMgr = thread_mgr.cast().ok()?;
        let enumerator = ui_mgr.EnumUIElements().ok()?;
        let mut slot: [Option<ITfUIElement>; 1] = [None];
        loop {
            let mut fetched = 0u32;
            if enumerator.Next(&mut slot, &mut fetched).is_err() || fetched == 0 {
                break;
            }
            let Some(element) = slot[0].take() else {
                continue;
            };
            let Ok(cand) = element.cast::<ITfCandidateListUIElement>() else {
                continue;
            };
            let count = cand.GetCount().ok()?.min(32);
            if count == 0 {
                continue;
            }
            let selected = cand.GetSelection().ok();
            let mut out = Vec::with_capacity(count as usize);
            for i in 0..count {
                match cand.GetString(i) {
                    Ok(bstr) => {
                        let s = bstr.to_string();
                        out.push(if s.is_empty() { String::new() } else { s });
                    }
                    Err(_) => out.push(String::new()),
                }
            }
            if out.iter().any(|s| !s.is_empty()) {
                let sel = selected.filter(|&s| (s as usize) < out.len());
                return Some((out, sel));
            }
        }
    }
    None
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

/// Inject a logical key via SendInput **only if** `hwnd` is the OS foreground.
///
/// Returns `false` when the companion is not foreground — caller must discard the
/// key and notify the user (P0-1). ASCII letters/digits use **VK** so Japanese IME
/// can compose. `KEYEVENTF_UNICODE` bypasses IME and would insert literal `nihon`.
///
/// HWND-bound injects (`ImeToggle` / `ImeCycleProfile` / `CancelComposition`) are
/// handled by the Desktop poll loop — not here.
pub fn inject_key(hwnd: HWND, key: &ImeKeyInject) -> bool {
    if !companion_is_foreground(hwnd) {
        return false;
    }
    match key {
        ImeKeyInject::Char(c) => inject_char_for_ime(*c),
        ImeKeyInject::Space => inject_vk(VK_SPACE, false),
        ImeKeyInject::Backspace => inject_vk(VK_BACK, false),
        ImeKeyInject::Enter => inject_vk(VK_RETURN, false),
        ImeKeyInject::ImeToggle
        | ImeKeyInject::ImeCycleProfile
        | ImeKeyInject::CancelComposition => {
            debug_assert!(
                false,
                "ImeKeyInject profile/toggle/cancel require HWND — Desktop poll only"
            );
        }
    }
    true
}

fn inject_char_for_ime(c: char) {
    if let Some((vk, shift)) = vk_for_romanji_char(c) {
        inject_vk(vk, shift);
        return;
    }
    // Non-romanji fallback (rare on official KB).
    inject_unicode(c);
}

fn vk_for_romanji_char(c: char) -> Option<(VIRTUAL_KEY, bool)> {
    match c {
        'a'..='z' => Some((VIRTUAL_KEY(VK_A.0 + (c as u16 - b'a' as u16)), false)),
        'A'..='Z' => Some((VIRTUAL_KEY(VK_A.0 + (c as u16 - b'A' as u16)), true)),
        '0'..='9' => Some((VIRTUAL_KEY(VK_0.0 + (c as u16 - b'0' as u16)), false)),
        _ if c == ' ' => Some((VK_SPACE, false)),
        _ => None,
    }
}

fn inject_vk(vk: VIRTUAL_KEY, shift: bool) {
    // SAFETY: KEYBDINPUT down/up pairs; optional Shift for uppercase romanji.
    unsafe {
        let mut inputs = Vec::with_capacity(4);
        if shift {
            inputs.push(key_input(VK_SHIFT, false));
        }
        inputs.push(key_input(vk, false));
        inputs.push(key_input(vk, true));
        if shift {
            inputs.push(key_input(VK_SHIFT, true));
        }
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn inject_unicode(c: char) {
    let mut buf = [0u16; 2];
    let encoded = c.encode_utf16(&mut buf);
    // SAFETY: unicode key down/up for each UTF-16 unit (non-IME fallback only).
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
