//! Age tier / Room `content_rating` ↔ world wire values, and the **UI-only** zoning predicate (x0148).
//!
//! Guarantees: closed allowlist of 3 ratings with stable wire strings; fail-closed tier
//! (`"adult"` is the only value that unlocks adult bands); the same allow table as world
//! `World.ContentRating` (minor × `adult_social` / `nsfw` is hidden / not creatable).
//! Non-guarantees: this is **not** the access gate — the SSoT is world AccessGate (x0146), which
//! still returns 403 when the UI is bypassed. `age_tier` is a self-declared bucket read from an
//! **unverified** JWT payload (same trust as `api::jwt_sub`); it is not proof of real age.
//!
//! Keep wire strings in sync with world `World.ContentRating` / `World.AgeTier`.

/// Viewer age bucket from the auth JWT `age_tier` claim (self-declared; x0145).
///
/// `Minor` is the fail-closed default: missing / unknown / anonymous all read as `Minor`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgeTier {
    #[default]
    Minor,
    Adult,
}

impl AgeTier {
    /// Only the exact wire value `"adult"` unlocks adult bands (mirror of `World.AgeTier`).
    pub fn from_claim(raw: Option<&str>) -> Self {
        match raw {
            Some("adult") => Self::Adult,
            _ => Self::Minor,
        }
    }

    pub fn is_adult(self) -> bool {
        self == Self::Adult
    }
}

/// The voice shield's tier (`alchemy-audio-core`) carries the same fail-closed bucket.
impl From<AgeTier> for alchemy_audio_core::shield::AgeTier {
    fn from(tier: AgeTier) -> Self {
        match tier {
            AgeTier::Adult => Self::Adult,
            AgeTier::Minor => Self::Minor,
        }
    }
}

/// Room `content_rating` wire value (x0146).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContentRating {
    #[default]
    AllAges,
    AdultSocial,
    Nsfw,
}

impl ContentRating {
    pub const ALL: [ContentRating; 3] = [Self::AllAges, Self::AdultSocial, Self::Nsfw];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AllAges => "all_ages",
            Self::AdultSocial => "adult_social",
            Self::Nsfw => "nsfw",
        }
    }

    /// Parse wire value (exact match, like world `ContentRating.parse/1`); unknown → `None`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "all_ages" => Some(Self::AllAges),
            "adult_social" => Some(Self::AdultSocial),
            "nsfw" => Some(Self::Nsfw),
            _ => None,
        }
    }

    /// Whether `tier` may see / create this band. Adult bands need `Adult`.
    pub fn allowed_for(self, tier: AgeTier) -> bool {
        match self {
            Self::AllAges => true,
            Self::AdultSocial | Self::Nsfw => tier.is_adult(),
        }
    }

    /// Bands a viewer may pick when creating a room (minor → `all_ages` only).
    pub fn selectable_for(tier: AgeTier) -> impl Iterator<Item = ContentRating> {
        Self::ALL.into_iter().filter(move |r| r.allowed_for(tier))
    }

    /// Clamp a stored selection to what `tier` may hold (minor never keeps an adult band).
    pub fn clamp_for(self, tier: AgeTier) -> Self {
        if self.allowed_for(tier) {
            self
        } else {
            Self::AllAges
        }
    }
}

/// UI visibility of a catalog row's wire `content_rating`.
///
/// Missing field (`None`, older world) → `all_ages` (world default). A **present but unknown**
/// value is hidden from everyone (fail-closed, same as world `authorize/2`, which rejects
/// unknown ratings for every tier): this client cannot interpret the band, and entry would 403.
pub fn catalog_row_visible(wire_rating: Option<&str>, tier: AgeTier) -> bool {
    match wire_rating {
        None => true,
        Some(raw) => ContentRating::parse(raw).is_some_and(|r| r.allowed_for(tier)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_is_fail_closed() {
        assert_eq!(AgeTier::from_claim(Some("adult")), AgeTier::Adult);
        assert_eq!(AgeTier::from_claim(Some("minor")), AgeTier::Minor);
        assert_eq!(AgeTier::from_claim(Some("ADULT")), AgeTier::Minor);
        assert_eq!(AgeTier::from_claim(Some("")), AgeTier::Minor);
        assert_eq!(AgeTier::from_claim(None), AgeTier::Minor);
        assert_eq!(AgeTier::default(), AgeTier::Minor);
    }

    #[test]
    fn wire_roundtrip_and_order() {
        let got: Vec<&str> = ContentRating::ALL.iter().map(|r| r.as_str()).collect();
        assert_eq!(got, ["all_ages", "adult_social", "nsfw"]);
        for r in ContentRating::ALL {
            assert_eq!(ContentRating::parse(r.as_str()), Some(r));
        }
        assert_eq!(ContentRating::parse("NSFW"), None);
        assert_eq!(ContentRating::parse(" nsfw"), None);
        assert_eq!(ContentRating::parse("nope"), None);
        assert_eq!(ContentRating::default(), ContentRating::AllAges);
    }

    #[test]
    fn minor_never_sees_adult_bands() {
        assert!(ContentRating::AllAges.allowed_for(AgeTier::Minor));
        assert!(!ContentRating::AdultSocial.allowed_for(AgeTier::Minor));
        assert!(!ContentRating::Nsfw.allowed_for(AgeTier::Minor));
        for r in ContentRating::ALL {
            assert!(r.allowed_for(AgeTier::Adult));
        }
    }

    #[test]
    fn selectable_for_minor_is_all_ages_only() {
        let minor: Vec<_> = ContentRating::selectable_for(AgeTier::Minor).collect();
        assert_eq!(minor, [ContentRating::AllAges]);
        let adult: Vec<_> = ContentRating::selectable_for(AgeTier::Adult).collect();
        assert_eq!(adult, ContentRating::ALL);
    }

    #[test]
    fn clamp_drops_adult_band_for_minor() {
        assert_eq!(
            ContentRating::Nsfw.clamp_for(AgeTier::Minor),
            ContentRating::AllAges
        );
        assert_eq!(
            ContentRating::AdultSocial.clamp_for(AgeTier::Adult),
            ContentRating::AdultSocial
        );
    }

    #[test]
    fn catalog_row_visibility_is_fail_closed_for_minor() {
        assert!(catalog_row_visible(None, AgeTier::Minor));
        assert!(catalog_row_visible(Some("all_ages"), AgeTier::Minor));
        assert!(!catalog_row_visible(Some("adult_social"), AgeTier::Minor));
        assert!(!catalog_row_visible(Some("nsfw"), AgeTier::Minor));
        assert!(!catalog_row_visible(Some("future_band"), AgeTier::Minor));
        assert!(catalog_row_visible(Some("nsfw"), AgeTier::Adult));
        // Unknown band: hidden for every tier (world rejects it for adults too).
        assert!(!catalog_row_visible(Some("future_band"), AgeTier::Adult));
    }
}
