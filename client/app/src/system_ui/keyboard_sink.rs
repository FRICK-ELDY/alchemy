//! Official KB → Active Focus / OS IME route planner (x011a / P2-2).
//!
//! Guarantees: one pure function decides Direct vs IME-queue vs Hide; secret focus
//! never plans SendInput injects (P0-1 / x010d).
//! Non-guarantees: applying the plan (SystemUi owns field mutation / rebuild).

use crate::surface::ImeKeyInject;
use crate::virtual_keyboard::KeyboardEvent;

/// Planned sink for one [`KeyboardEvent`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyboardSinkPlan {
    /// XR non-secret: queue Desktop Companion OS IME / SendInput.
    ImeInjects(Vec<ImeKeyInject>),
    /// Direct Active Focus write (Desktop or secret XR).
    DirectText(String),
    DirectBackspace,
    DirectEnter,
    /// IME chrome keys ignored (Desktop / secret).
    Ignore,
    /// Clear focus; optionally queue CancelComposition first.
    Hide {
        cancel_ime: bool,
    },
}

/// Route a keyboard producer event given XR KB arming and secret focus (P0-1).
pub fn plan_keyboard_event(
    ev: KeyboardEvent,
    vr_keyboard_enabled: bool,
    focus_is_secret: bool,
) -> KeyboardSinkPlan {
    if vr_keyboard_enabled && !focus_is_secret {
        match ev {
            KeyboardEvent::Text(text) => {
                let mut injects = Vec::with_capacity(text.chars().count());
                for ch in text.chars() {
                    if ch == ' ' {
                        injects.push(ImeKeyInject::Space);
                    } else {
                        injects.push(ImeKeyInject::Char(ch));
                    }
                }
                KeyboardSinkPlan::ImeInjects(injects)
            }
            KeyboardEvent::Backspace => KeyboardSinkPlan::ImeInjects(vec![ImeKeyInject::Backspace]),
            KeyboardEvent::Enter => KeyboardSinkPlan::ImeInjects(vec![ImeKeyInject::Enter]),
            KeyboardEvent::ImeToggle => KeyboardSinkPlan::ImeInjects(vec![ImeKeyInject::ImeToggle]),
            KeyboardEvent::ImeCycleProfile => {
                KeyboardSinkPlan::ImeInjects(vec![ImeKeyInject::ImeCycleProfile])
            }
            KeyboardEvent::Hide => KeyboardSinkPlan::Hide { cancel_ime: true },
        }
    } else {
        match ev {
            KeyboardEvent::Text(text) => KeyboardSinkPlan::DirectText(text),
            KeyboardEvent::Backspace => KeyboardSinkPlan::DirectBackspace,
            KeyboardEvent::Enter => KeyboardSinkPlan::DirectEnter,
            KeyboardEvent::ImeToggle | KeyboardEvent::ImeCycleProfile => KeyboardSinkPlan::Ignore,
            KeyboardEvent::Hide => KeyboardSinkPlan::Hide {
                // Drop leftover OS composition when leaving a prior non-secret field on XR.
                cancel_ime: vr_keyboard_enabled,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xr_non_secret_queues_ime_not_direct() {
        let plan = plan_keyboard_event(KeyboardEvent::Text("a".into()), true, false);
        assert_eq!(
            plan,
            KeyboardSinkPlan::ImeInjects(vec![ImeKeyInject::Char('a')])
        );
    }

    #[test]
    fn xr_secret_direct_writes_never_queue_send_input() {
        let plan = plan_keyboard_event(KeyboardEvent::Text("se".into()), true, true);
        assert_eq!(plan, KeyboardSinkPlan::DirectText("se".into()));
        assert_eq!(
            plan_keyboard_event(KeyboardEvent::Backspace, true, true),
            KeyboardSinkPlan::DirectBackspace
        );
        assert_eq!(
            plan_keyboard_event(KeyboardEvent::Enter, true, true),
            KeyboardSinkPlan::DirectEnter
        );
        assert_eq!(
            plan_keyboard_event(KeyboardEvent::ImeToggle, true, true),
            KeyboardSinkPlan::Ignore
        );
        assert_eq!(
            plan_keyboard_event(KeyboardEvent::Hide, true, true),
            KeyboardSinkPlan::Hide { cancel_ime: true }
        );
    }

    #[test]
    fn desktop_always_direct_even_when_not_secret() {
        assert_eq!(
            plan_keyboard_event(KeyboardEvent::Text("x".into()), false, false),
            KeyboardSinkPlan::DirectText("x".into())
        );
        assert_eq!(
            plan_keyboard_event(KeyboardEvent::Hide, false, false),
            KeyboardSinkPlan::Hide { cancel_ime: false }
        );
    }
}
