//! Layout / text / control style tokens used by [`crate::UiBuilder`].

/// Cross-axis alignment inside a stack (and text-in-box).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
    /// Stretch cross size to the parent's cross extent when known.
    Stretch,
}

/// Main-axis distribution inside a stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    Between,
}

/// Theme text size token ([`crate::theme::TextScale`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextSize {
    Xs,
    Sm,
    #[default]
    Base,
    Lg,
    Xl,
    Xxl,
}

/// Theme text color role ([`crate::theme::ColorRoles`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextColor {
    #[default]
    Content,
    Muted,
    Accent,
    Danger,
}

/// Button face variant (daisyUI-ish).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ButtonVariant {
    /// Accent fill (primary CTA).
    Primary,
    /// Neutral control idle.
    #[default]
    Neutral,
    /// Danger-tinted control.
    Danger,
    /// No fill; text/icon only (still hittable).
    Ghost,
}

/// Tab chip visual / hit state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TabState {
    #[default]
    Idle,
    Active,
    /// Pointer hover (host may promote Idle→Hot before rebuild).
    Hot,
    /// Locked: muted look, no hit.
    Locked,
}

/// One tab in [`crate::UiBuilder::tab_strip`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabItem {
    pub key: crate::node::NodeKey,
    pub icon: &'static str,
    pub label: &'static str,
    pub state: TabState,
}
