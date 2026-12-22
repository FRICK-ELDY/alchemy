//! Hover / press / focus — owned by the core, not by page views (foundation §4).
//!
//! Host contract:
//! 1. Call [`InteractionState::apply_pointer`] each frame.
//! 2. If it returns true, call
//!    [`crate::UiFrame::resolve_interactive_colors`]`(Some(&retint_keys))` using
//!    [`InteractionState::take_retint_keys`] (not event keys alone — press release
//!    with no Click still needs the old press key retinted). `None` retints all.
//!    **Do not** re-run `view` for hover/press alone.
//! 3. Drain edges with [`InteractionState::take_events`] → host `UiAction`
//!    (also clears [`InteractionState::clicked`]).

use crate::event::{UiEvent, UiEventKind};
use crate::node::NodeKey;
use crate::paint::HitList;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerButtons {
    pub primary_down: bool,
    pub primary_pressed: bool,
    pub primary_released: bool,
}

/// Pointer in panel dp. `None` position = pointer left the panel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerInput {
    pub pos_dp: Option<(f32, f32)>,
    pub buttons: PointerButtons,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InteractionState {
    pub hover: Option<NodeKey>,
    pub press: Option<NodeKey>,
    pub focus: Option<NodeKey>,
    /// Mirror of a Click event this frame.
    ///
    /// Cleared by [`InteractionState::take_events`]. Prefer that drain path —
    /// reading `clicked` after `take_events` is always `None`.
    pub clicked: Option<NodeKey>,
    /// Events produced by the last [`InteractionState::apply_pointer`] call.
    events: Vec<UiEvent>,
    /// NodeKeys whose interactive paints may be stale after the last apply.
    /// Includes hover/press before+after even when no [`UiEvent`] was emitted
    /// (e.g. press released without Click).
    retint_keys: Vec<NodeKey>,
}

impl InteractionState {
    /// Canonical way to consume pointer edges. Also clears [`Self::clicked`].
    pub fn take_events(&mut self) -> Vec<UiEvent> {
        self.clicked = None;
        std::mem::take(&mut self.events)
    }

    /// Keys to pass to [`crate::UiFrame::resolve_interactive_colors`]`(Some(..))`.
    pub fn take_retint_keys(&mut self) -> Vec<NodeKey> {
        std::mem::take(&mut self.retint_keys)
    }

    /// Peek events without draining (tests / debug). Prefer [`Self::take_events`].
    pub fn events(&self) -> &[UiEvent] {
        &self.events
    }

    fn push_retint(&mut self, key: Option<NodeKey>) {
        if let Some(k) = key {
            if !self.retint_keys.contains(&k) {
                self.retint_keys.push(k);
            }
        }
    }

    /// Update from hit list + pointer. Returns true if hover/press/focus changed
    /// or a click edge fired (host should retint via [`Self::take_retint_keys`]).
    pub fn apply_pointer(&mut self, hits: &HitList, pointer: PointerInput) -> bool {
        self.events.clear();
        self.clicked = None;
        self.retint_keys.clear();
        let before = (self.hover, self.press, self.focus);

        let under = pointer.pos_dp.and_then(|(x, y)| hits.hit_test(x, y));

        if under != self.hover {
            self.push_retint(self.hover);
            self.push_retint(under);
            if let Some(prev) = self.hover {
                self.events.push(UiEvent {
                    key: prev,
                    kind: UiEventKind::HoverLeave,
                });
            }
            if let Some(next) = under {
                self.events.push(UiEvent {
                    key: next,
                    kind: UiEventKind::HoverEnter,
                });
            }
        }
        self.hover = under;

        if pointer.buttons.primary_pressed {
            self.push_retint(self.press);
            self.push_retint(under);
            self.press = under;
            match under {
                Some(key) => {
                    self.events.push(UiEvent {
                        key,
                        kind: UiEventKind::Press,
                    });
                    if self.focus != Some(key) {
                        self.push_retint(self.focus);
                        self.push_retint(Some(key));
                        if let Some(prev) = self.focus {
                            self.events.push(UiEvent {
                                key: prev,
                                kind: UiEventKind::FocusLeave,
                            });
                        }
                        self.focus = Some(key);
                        self.events.push(UiEvent {
                            key,
                            kind: UiEventKind::Focus,
                        });
                    }
                }
                None => {
                    // Empty / background press: clear focus (outside-click blur).
                    if let Some(prev) = self.focus.take() {
                        self.push_retint(Some(prev));
                        self.events.push(UiEvent {
                            key: prev,
                            kind: UiEventKind::FocusLeave,
                        });
                    }
                }
            }
        }

        if pointer.buttons.primary_released {
            self.push_retint(self.press);
            self.push_retint(under);
            if self.press.is_some() && self.press == under {
                self.clicked = self.press;
                if let Some(key) = self.clicked {
                    self.events.push(UiEvent {
                        key,
                        kind: UiEventKind::Click,
                    });
                }
            }
            self.press = None;
        }

        if !pointer.buttons.primary_down && !pointer.buttons.primary_pressed {
            // Idle: clear stale press if host skipped release (e.g. drag out + lost focus).
            if self.press.is_some() && under.is_none() {
                self.push_retint(self.press);
                self.press = None;
            }
        }

        (self.hover, self.press, self.focus) != before || self.clicked.is_some()
    }

    pub fn is_hovered(&self, key: NodeKey) -> bool {
        self.hover == Some(key)
    }

    pub fn is_pressed(&self, key: NodeKey) -> bool {
        self.press == Some(key)
    }

    pub fn is_focused(&self, key: NodeKey) -> bool {
        self.focus == Some(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::HitRect;

    fn hits_one(key: NodeKey) -> HitList {
        HitList {
            rects: vec![HitRect {
                key,
                rect: [0.0, 0.0, 40.0, 24.0],
            }],
        }
    }

    #[test]
    fn click_requires_press_and_release_on_same_key() {
        let hits = hits_one(NodeKey(3));
        let mut s = InteractionState::default();

        assert!(s.apply_pointer(
            &hits,
            PointerInput {
                pos_dp: Some((10.0, 10.0)),
                buttons: PointerButtons {
                    primary_down: true,
                    primary_pressed: true,
                    primary_released: false,
                },
            },
        ));
        assert_eq!(s.press, Some(NodeKey(3)));
        assert!(s.clicked.is_none());

        assert!(s.apply_pointer(
            &hits,
            PointerInput {
                pos_dp: Some((10.0, 10.0)),
                buttons: PointerButtons {
                    primary_down: false,
                    primary_pressed: false,
                    primary_released: true,
                },
            },
        ));
        assert_eq!(s.clicked, Some(NodeKey(3)));
        assert!(s
            .events()
            .iter()
            .any(|e| e.kind == UiEventKind::Click && e.key == NodeKey(3)));
        let events = s.take_events();
        assert!(events.iter().any(|e| e.kind == UiEventKind::Click));
        assert!(s.clicked.is_none(), "take_events clears clicked");
    }

    #[test]
    fn drag_out_before_release_does_not_click() {
        let hits = hits_one(NodeKey(3));
        let mut s = InteractionState::default();
        s.apply_pointer(
            &hits,
            PointerInput {
                pos_dp: Some((10.0, 10.0)),
                buttons: PointerButtons {
                    primary_down: true,
                    primary_pressed: true,
                    primary_released: false,
                },
            },
        );
        s.apply_pointer(
            &hits,
            PointerInput {
                pos_dp: None,
                buttons: PointerButtons {
                    primary_down: false,
                    primary_pressed: false,
                    primary_released: true,
                },
            },
        );
        assert!(s.clicked.is_none());
        assert!(s.press.is_none());
    }

    #[test]
    fn same_frame_pressed_and_released_clicks() {
        let hits = hits_one(NodeKey(7));
        let mut s = InteractionState::default();
        s.apply_pointer(
            &hits,
            PointerInput {
                pos_dp: Some((5.0, 5.0)),
                buttons: PointerButtons {
                    primary_down: false,
                    primary_pressed: true,
                    primary_released: true,
                },
            },
        );
        assert_eq!(s.clicked, Some(NodeKey(7)));
        assert!(s.press.is_none());
    }

    #[test]
    fn focus_move_emits_focus_leave_on_old_key() {
        let hits = HitList {
            rects: vec![
                HitRect {
                    key: NodeKey(1),
                    rect: [0.0, 0.0, 20.0, 20.0],
                },
                HitRect {
                    key: NodeKey(2),
                    rect: [30.0, 0.0, 20.0, 20.0],
                },
            ],
        };
        let mut s = InteractionState::default();
        s.apply_pointer(
            &hits,
            PointerInput {
                pos_dp: Some((5.0, 5.0)),
                buttons: PointerButtons {
                    primary_down: true,
                    primary_pressed: true,
                    primary_released: false,
                },
            },
        );
        assert_eq!(s.focus, Some(NodeKey(1)));

        s.apply_pointer(
            &hits,
            PointerInput {
                pos_dp: Some((35.0, 5.0)),
                buttons: PointerButtons {
                    primary_down: true,
                    primary_pressed: true,
                    primary_released: false,
                },
            },
        );
        assert_eq!(s.focus, Some(NodeKey(2)));
        assert!(s
            .events()
            .iter()
            .any(|e| e.kind == UiEventKind::FocusLeave && e.key == NodeKey(1)));
        assert!(s
            .events()
            .iter()
            .any(|e| e.kind == UiEventKind::Focus && e.key == NodeKey(2)));
    }

    #[test]
    fn empty_press_clears_focus() {
        let hits = hits_one(NodeKey(3));
        let mut s = InteractionState::default();
        s.apply_pointer(
            &hits,
            PointerInput {
                pos_dp: Some((10.0, 10.0)),
                buttons: PointerButtons {
                    primary_down: true,
                    primary_pressed: true,
                    primary_released: false,
                },
            },
        );
        assert_eq!(s.focus, Some(NodeKey(3)));

        s.apply_pointer(
            &hits,
            PointerInput {
                pos_dp: Some((100.0, 100.0)),
                buttons: PointerButtons {
                    primary_down: true,
                    primary_pressed: true,
                    primary_released: false,
                },
            },
        );
        assert!(s.focus.is_none());
        assert!(s
            .events()
            .iter()
            .any(|e| e.kind == UiEventKind::FocusLeave && e.key == NodeKey(3)));
    }

    #[test]
    fn press_release_without_click_still_lists_retint_key() {
        let hits = hits_one(NodeKey(3));
        let mut s = InteractionState::default();
        s.apply_pointer(
            &hits,
            PointerInput {
                pos_dp: Some((10.0, 10.0)),
                buttons: PointerButtons {
                    primary_down: true,
                    primary_pressed: true,
                    primary_released: false,
                },
            },
        );
        let _ = s.take_retint_keys();

        // Release off-widget: no Click, but press color must clear.
        assert!(s.apply_pointer(
            &hits,
            PointerInput {
                pos_dp: None,
                buttons: PointerButtons {
                    primary_down: false,
                    primary_pressed: false,
                    primary_released: true,
                },
            },
        ));
        assert!(s.events().is_empty() || !s.events().iter().any(|e| e.kind == UiEventKind::Click));
        let keys = s.take_retint_keys();
        assert!(
            keys.contains(&NodeKey(3)),
            "old press key must be in retint_keys; got {keys:?}"
        );
    }
}
