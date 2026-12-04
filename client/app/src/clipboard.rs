//! Plain-text clipboard read for Desktop dash paste (issue #432).
//!
//! Guarantees: best-effort Unicode text for Ctrl/Cmd+V into focused Home fields.
//! Non-guarantees: rich text / images; huge payloads (capped); clipboard watchers;
//! Wayland/X11 without `wl-paste` / `xclip` / `xsel`; concurrent OpenClipboard failures;
//! unbounded hang if a clipboard helper blocks (Unix CLI path).

/// Cap clipboard bytes read into a field paste (non-guarantee beyond this).
const PASTE_BYTE_CAP: usize = 4096;

/// Read plain text from the OS clipboard, if available.
///
/// Returns `None` on empty, unsupported, or failure. Control characters (including
/// newlines) are left for [`crate::system_ui::SystemUi::on_text_input`] to filter.
pub fn read_text() -> Option<String> {
    #[cfg(windows)]
    {
        read_text_windows()
    }
    #[cfg(not(windows))]
    {
        read_text_command()
    }
}

#[cfg(windows)]
struct ClipboardGuard;

#[cfg(windows)]
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: pairs with a successful OpenClipboard in read_text_windows.
        let _ = unsafe { windows::Win32::System::DataExchange::CloseClipboard() };
    }
}

#[cfg(windows)]
fn read_text_windows() -> Option<String> {
    use windows::Win32::Foundation::{HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::{GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    // CF_UNICODETEXT — avoid pulling Win32_System_Ole solely for the named constant.
    const CF_UNICODETEXT: u32 = 13;

    // SAFETY: OpenClipboard/GetClipboardData/GlobalLock are the standard clipboard
    // read sequence; ClipboardGuard closes on all returns; GlobalUnlock before drop.
    unsafe {
        OpenClipboard(HWND::default()).ok()?;
        let _guard = ClipboardGuard;
        let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
        if handle.is_invalid() {
            return None;
        }
        let hglobal = HGLOBAL(handle.0);
        let size = GlobalSize(hglobal);
        if size == 0 {
            return None;
        }
        let ptr = GlobalLock(hglobal);
        if ptr.is_null() {
            return None;
        }
        let byte_len = size.min(PASTE_BYTE_CAP);
        // UTF-16LE; truncate to whole code units.
        let unit_count = byte_len / 2;
        let slice = std::slice::from_raw_parts(ptr as *const u16, unit_count);
        // Clipboard strings are NUL-terminated; stop at first NUL.
        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let mut units = &slice[..end];
        // Drop a trailing high surrogate if the byte cap split a pair.
        if let Some(&last) = units.last() {
            if (0xD800..=0xDBFF).contains(&last) {
                units = &units[..units.len().saturating_sub(1)];
            }
        }
        let text = String::from_utf16_lossy(units);
        let _ = GlobalUnlock(hglobal);
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }
}

#[cfg(not(windows))]
fn read_text_command() -> Option<String> {
    use std::process::Command;

    // Prefer Wayland, then X11 helpers (playtest / Xvfb typically has xclip).
    const CANDIDATES: &[&[&str]] = &[
        &["wl-paste", "--no-newline"],
        &["xclip", "-selection", "clipboard", "-o"],
        &["xsel", "--clipboard", "-o"],
        &["pbpaste"],
    ];

    for argv in CANDIDATES {
        let Some((prog, args)) = argv.split_first() else {
            continue;
        };
        let output = match Command::new(prog).args(args).output() {
            Ok(o) => o,
            Err(_) => continue,
        };
        if !output.status.success() {
            continue;
        }
        let mut bytes = output.stdout;
        if bytes.len() > PASTE_BYTE_CAP {
            bytes.truncate(PASTE_BYTE_CAP);
            // Avoid splitting a UTF-8 sequence at the cap.
            while bytes
                .last()
                .is_some_and(|b| (b & 0b1100_0000) == 0b1000_0000)
            {
                bytes.pop();
            }
        }
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let text = text.trim_end_matches('\0');
        if text.is_empty() {
            continue;
        }
        return Some(text.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn read_text_does_not_panic() {
        // Environment may have no clipboard helper; just ensure the call is safe.
        let _ = super::read_text();
    }
}
