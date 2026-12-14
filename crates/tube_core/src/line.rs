//! The 11 London Underground lines, with their TfL ids and colours.

use std::fmt;

use serde::{Deserialize, Serialize};

/// One London Underground line.
///
/// Serializes as TfL's line id, for example `"hammersmith-city"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Line {
    /// The Bakerloo line.
    Bakerloo,
    /// The Central line.
    Central,
    /// The Circle line.
    Circle,
    /// The District line.
    District,
    /// The Hammersmith & City line.
    HammersmithCity,
    /// The Jubilee line.
    Jubilee,
    /// The Metropolitan line.
    Metropolitan,
    /// The Northern line.
    Northern,
    /// The Piccadilly line.
    Piccadilly,
    /// The Victoria line.
    Victoria,
    /// The Waterloo & City line.
    WaterlooCity,
}

impl Line {
    /// Every Tube line, in alphabetical order.
    pub const ALL: [Self; 11] = [
        Self::Bakerloo,
        Self::Central,
        Self::Circle,
        Self::District,
        Self::HammersmithCity,
        Self::Jubilee,
        Self::Metropolitan,
        Self::Northern,
        Self::Piccadilly,
        Self::Victoria,
        Self::WaterlooCity,
    ];

    /// Returns the line's id in the TfL Unified API, such as `"hammersmith-city"`.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Bakerloo => "bakerloo",
            Self::Central => "central",
            Self::Circle => "circle",
            Self::District => "district",
            Self::HammersmithCity => "hammersmith-city",
            Self::Jubilee => "jubilee",
            Self::Metropolitan => "metropolitan",
            Self::Northern => "northern",
            Self::Piccadilly => "piccadilly",
            Self::Victoria => "victoria",
            Self::WaterlooCity => "waterloo-city",
        }
    }

    /// Finds the line with the given TfL id, or `None` if it isn't a Tube line.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|line| line.id() == id)
    }

    /// Returns the line's display name, such as `"Hammersmith & City"`.
    ///
    /// This is also the line's `ref` tag in OpenStreetMap.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bakerloo => "Bakerloo",
            Self::Central => "Central",
            Self::Circle => "Circle",
            Self::District => "District",
            Self::HammersmithCity => "Hammersmith & City",
            Self::Jubilee => "Jubilee",
            Self::Metropolitan => "Metropolitan",
            Self::Northern => "Northern",
            Self::Piccadilly => "Piccadilly",
            Self::Victoria => "Victoria",
            Self::WaterlooCity => "Waterloo & City",
        }
    }

    /// Returns `true` if trains of the two lines run on the same tracks somewhere: the
    /// sub-surface lines (Circle, District, Hammersmith & City, Metropolitan) with each other,
    /// and the Piccadilly with the District and the Metropolitan, and the Metropolitan with the
    /// Jubilee. Every line shares track with itself.
    ///
    /// Deep-tube lines that only meet at interchanges never share: their tunnels are separate,
    /// however close they run.
    #[must_use]
    pub fn shares_track_with(self, other: Self) -> bool {
        use Line::{Circle, District, HammersmithCity, Jubilee, Metropolitan, Piccadilly};
        let sub_surface = |l: Self| matches!(l, Circle | District | HammersmithCity | Metropolitan);
        self == other
            || (sub_surface(self) && sub_surface(other))
            || matches!(
                (self, other),
                (Piccadilly, District | Metropolitan)
                    | (District | Metropolitan, Piccadilly)
                    | (Metropolitan, Jubilee)
                    | (Jubilee, Metropolitan)
            )
    }

    /// Returns the line's colour as `0xRRGGBB`.
    ///
    /// Values are TfL's line-diagram colours. The API doesn't expose colours, so they're fixed here;
    /// OpenStreetMap's `colour` tags differ slightly and aren't used.
    #[must_use]
    pub const fn colour(self) -> u32 {
        match self {
            Self::Bakerloo => 0x00B2_6313,
            Self::Central => 0x00DC_241F,
            Self::Circle => 0x00FF_D329,
            Self::District => 0x0000_7D32,
            Self::HammersmithCity => 0x00F4_A9BE,
            Self::Jubilee => 0x00A1_A5A7,
            Self::Metropolitan => 0x009B_0058,
            Self::Northern => 0x0000_0000,
            Self::Piccadilly => 0x0000_19A8,
            Self::Victoria => 0x0000_98D8,
            Self::WaterlooCity => 0x0093_CEBA,
        }
    }
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `pad` (not `write_str`) so width and alignment like `{line:<20}` work.
        f.pad(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::Line;

    #[test]
    fn ids_round_trip() {
        for line in Line::ALL {
            assert_eq!(Line::from_id(line.id()), Some(line));
        }
        assert_eq!(Line::from_id("dlr"), None);
    }

    #[test]
    fn shared_track_is_symmetric_and_reflexive() {
        for a in Line::ALL {
            assert!(a.shares_track_with(a));
            for b in Line::ALL {
                assert_eq!(a.shares_track_with(b), b.shares_track_with(a), "{a} / {b}");
            }
        }
        assert!(Line::Circle.shares_track_with(Line::District));
        assert!(Line::Metropolitan.shares_track_with(Line::Jubilee));
        assert!(Line::Piccadilly.shares_track_with(Line::District));
        assert!(!Line::Victoria.shares_track_with(Line::Northern));
        assert!(!Line::Circle.shares_track_with(Line::Piccadilly));
        assert!(!Line::Central.shares_track_with(Line::District));
    }

    #[test]
    fn serde_uses_tfl_ids() {
        let json = serde_json::to_string(&Line::HammersmithCity).expect("serializes");
        assert_eq!(json, "\"hammersmith-city\"");
    }
}
