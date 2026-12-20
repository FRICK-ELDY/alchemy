//! Click ownership: every `WidgetId` is handled by a `click/` handler, the click preamble, or the
//! stub fallback. Replaces the compiler's exhaustiveness check that the old single `match hit` gave.
//!
//! Guarantees: adding a `WidgetId` variant without wiring it into `click/` fails this test.
//! Non-guarantees: it scans source text (`WidgetId::Name` mentions), so it proves the id is wired
//! somewhere in `click/`, not that the arm does the right thing.

use super::*;

const LAYOUT_SRC: &str = include_str!("../layout/widget_id.rs");
const CLICK_SRC: [&str; 7] = [
    include_str!("../click/mod.rs"),
    include_str!("../click/nav.rs"),
    include_str!("../click/voice_report.rs"),
    include_str!("../click/worlds.rs"),
    include_str!("../click/step1.rs"),
    include_str!("../click/settings.rs"),
    include_str!("../click/home.rs"),
];

/// Variant names of `WidgetId`, parsed from its declaration.
fn widget_id_variants() -> Vec<&'static str> {
    let body = LAYOUT_SRC
        .split("pub enum WidgetId {")
        .nth(1)
        .and_then(|rest| rest.split("\n}").next())
        .expect("WidgetId declaration in layout/widget_id.rs");
    body.lines()
        .filter_map(|line| line.strip_prefix("    "))
        .filter_map(|line| line.strip_suffix(','))
        .filter(|name| name.chars().next().is_some_and(char::is_uppercase))
        .filter(|name| name.chars().all(|c| c.is_ascii_alphanumeric()))
        .collect()
}

#[test]
fn every_widget_id_has_a_click_owner() {
    // Consumed by the click preamble; the helpers are asserted to really claim them.
    let preamble = [
        WidgetId::HomeAccessPrivate,
        WidgetId::HomeAccessLan,
        WidgetId::HomeAccessFriends,
        WidgetId::HomeAccessFriendsPlus,
        WidgetId::HomeAccessFollowers,
        WidgetId::HomeAccessFollowersPlus,
        WidgetId::HomeAccessPublic,
        WidgetId::HomeRatingAllAges,
        WidgetId::HomeRatingAdultSocial,
        WidgetId::HomeRatingNsfw,
    ];
    for id in preamble {
        assert!(
            access_level_from_widget(id).is_some() || rating_from_widget(id).is_some(),
            "{id:?} is not claimed by the click preamble"
        );
    }
    let preamble_names: Vec<String> = preamble.iter().map(|id| format!("{id:?}")).collect();

    let variants = widget_id_variants();
    assert!(
        variants.len() > 150,
        "WidgetId parse looks broken: {} variants",
        variants.len()
    );
    let unowned: Vec<&str> = variants
        .into_iter()
        .filter(|name| !preamble_names.iter().any(|p| p == name))
        .filter(|name| {
            let needle = format!("WidgetId::{name}");
            // `Mic` must not match `MicOff`: require a non-identifier char after the name.
            !CLICK_SRC.iter().any(|src| {
                src.match_indices(&needle).any(|(at, _)| {
                    !src[at + needle.len()..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
                })
            })
        })
        .collect();
    assert!(
        unowned.is_empty(),
        "WidgetId variants with no click owner (add an arm in click/ or the stub list): {unowned:?}"
    );
}
