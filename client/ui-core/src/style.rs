//! Layout / text / control style tokens used by [`crate::UiBuilder`].

use crate::node::NodeKey;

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
    /// High-contrast foreground on [`crate::theme::ColorRoles::accent`] fills (s-986).
    OnAccent,
    Danger,
    /// De-emphasized foreground on disabled controls (s-986).
    Disabled,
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
    pub key: NodeKey,
    pub icon: &'static str,
    pub label: &'static str,
    pub state: TabState,
}

/// Pill badge face ([`crate::UiBuilder::badge`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BadgeTone {
    #[default]
    Neutral,
    Accent,
    Success,
    Danger,
}

/// Status chip kind ([`crate::UiBuilder::status_chip`]) — leading status dot + label.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StatusChipKind {
    /// Teal/green operational dot.
    #[default]
    Operational,
    /// Danger/offline dot.
    Offline,
    /// Muted / unknown.
    Neutral,
}

/// Content for [`crate::UiBuilder::list_row_ex`] (keeps arity under clippy caps).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListRowSpec<'a> {
    pub icon: &'static str,
    pub title: &'a str,
    pub subtitle: &'a str,
    pub selected: bool,
    /// Optional status pill under the subtitle (mock: “All systems operational”).
    pub status: Option<(&'a str, StatusChipKind)>,
    /// Optional trailing meta before action buttons (mock: “1,248 online”).
    pub meta: Option<&'a str>,
}

/// One trailing control for [`FieldAction`] (left → right, e.g. Advanced then Connect).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldActionButton<'a> {
    pub key: NodeKey,
    pub label: &'a str,
    pub variant: ButtonVariant,
}

/// Field + trailing action(s) for [`crate::UiBuilder::field_with_action`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldAction<'a> {
    pub field_key: NodeKey,
    pub shown: &'a str,
    pub focused: bool,
    pub select_all: bool,
    pub leading_icon: Option<&'static str>,
    /// Right-side buttons in paint order (last is typically the primary Connect).
    pub actions: &'a [FieldActionButton<'a>],
}
