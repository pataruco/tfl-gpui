//! The lines on the map: the 11 London Underground lines, the DLR, the Elizabeth line and the 6
//! London Overground lines, with their TfL ids, modes and colours.

use std::fmt;

use serde::{Deserialize, Serialize};

/// One line on the map.
///
/// Serializes as TfL's line id, for example `"hammersmith-city"`. The declaration order is the
/// map's line order (panel rows, tie-breaks, draw order): the Tube lines, then the DLR, then the
/// Elizabeth line, then the Overground lines, each group alphabetical.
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
    /// The Docklands Light Railway: Bank and Tower Gateway – Lewisham, Beckton, Woolwich Arsenal
    /// and Stratford.
    Dlr,
    /// The Elizabeth line.
    Elizabeth,
    /// The Liberty line (London Overground): Romford – Upminster.
    Liberty,
    /// The Lioness line (London Overground): Euston – Watford Junction.
    Lioness,
    /// The Mildmay line (London Overground): Stratford – Richmond and Clapham Junction.
    Mildmay,
    /// The Suffragette line (London Overground): Gospel Oak – Barking Riverside.
    Suffragette,
    /// The Weaver line (London Overground): Liverpool Street – Enfield Town, Cheshunt and
    /// Chingford.
    Weaver,
    /// The Windrush line (London Overground): Highbury & Islington – Clapham Junction, Crystal
    /// Palace, West Croydon and New Cross.
    Windrush,
}

/// The kind of service a line belongs to, as TfL groups them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Mode {
    /// The London Underground.
    Tube,
    /// The Docklands Light Railway, one line that is a mode of its own at TfL.
    Dlr,
    /// The Elizabeth line, a mode of its own at TfL.
    ElizabethLine,
    /// The London Overground.
    Overground,
}

impl Mode {
    /// Every mode, in line order.
    pub const ALL: [Self; 4] = [Self::Tube, Self::Dlr, Self::ElizabethLine, Self::Overground];

    /// Returns the mode's id in the TfL Unified API, as in `/Line/Mode/{ids}/Status`.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Tube => "tube",
            Self::Dlr => "dlr",
            Self::ElizabethLine => "elizabeth-line",
            Self::Overground => "overground",
        }
    }

    /// Returns the mode's display name, such as `"Underground"`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Tube => "Underground",
            Self::Dlr => "DLR",
            Self::ElizabethLine => "Elizabeth line",
            Self::Overground => "Overground",
        }
    }

    /// Returns the mode's lines, in line order: the line panel lists them under the mode's name.
    pub fn lines(self) -> impl Iterator<Item = Line> {
        Line::ALL
            .into_iter()
            .filter(move |line| line.mode() == self)
    }

    /// Returns the `route` tag of this mode's route relations in OpenStreetMap.
    #[must_use]
    pub const fn osm_route(self) -> &'static str {
        match self {
            Self::Tube => "subway",
            Self::Dlr => "light_rail",
            Self::ElizabethLine | Self::Overground => "train",
        }
    }

    /// Returns the `network` tag that marks this mode's route relations in OpenStreetMap, or
    /// `None` where it doesn't: the Elizabeth line's and the Overground's relations mostly say
    /// `National Rail`, so they're found by [`Line::osm_ref`] instead.
    #[must_use]
    pub const fn osm_network(self) -> Option<&'static str> {
        match self {
            Self::Tube => Some("London Underground"),
            Self::Dlr => Some("Docklands Light Railway"),
            Self::ElizabethLine | Self::Overground => None,
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.name())
    }
}

impl Line {
    /// Every line, in line order: the Tube lines, the DLR, the Elizabeth line, then the
    /// Overground lines.
    pub const ALL: [Self; 19] = [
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
        Self::Dlr,
        Self::Elizabeth,
        Self::Liberty,
        Self::Lioness,
        Self::Mildmay,
        Self::Suffragette,
        Self::Weaver,
        Self::Windrush,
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
            Self::Dlr => "dlr",
            Self::Elizabeth => "elizabeth",
            Self::Liberty => "liberty",
            Self::Lioness => "lioness",
            Self::Mildmay => "mildmay",
            Self::Suffragette => "suffragette",
            Self::Weaver => "weaver",
            Self::Windrush => "windrush",
        }
    }

    /// Finds the line with the given TfL id, or `None` if it isn't one of [`Line::ALL`].
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|line| line.id() == id)
    }

    /// Returns the line's display name, such as `"Hammersmith & City"` or `"Elizabeth line"`.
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
            Self::Dlr => "DLR",
            Self::Elizabeth => "Elizabeth line",
            Self::Liberty => "Liberty",
            Self::Lioness => "Lioness",
            Self::Mildmay => "Mildmay",
            Self::Suffragette => "Suffragette",
            Self::Weaver => "Weaver",
            Self::Windrush => "Windrush",
        }
    }

    /// Returns the name with "line" after it, as a title: `"Victoria line"`,
    /// `"Hammersmith & City line"`, `"Elizabeth line"` once, not twice, and `"DLR"`, whose name
    /// is already a railway's.
    #[must_use]
    pub const fn full_name(self) -> &'static str {
        match self {
            Self::Bakerloo => "Bakerloo line",
            Self::Central => "Central line",
            Self::Circle => "Circle line",
            Self::District => "District line",
            Self::HammersmithCity => "Hammersmith & City line",
            Self::Jubilee => "Jubilee line",
            Self::Metropolitan => "Metropolitan line",
            Self::Northern => "Northern line",
            Self::Piccadilly => "Piccadilly line",
            Self::Victoria => "Victoria line",
            Self::WaterlooCity => "Waterloo & City line",
            Self::Dlr => "DLR",
            Self::Elizabeth => "Elizabeth line",
            Self::Liberty => "Liberty line",
            Self::Lioness => "Lioness line",
            Self::Mildmay => "Mildmay line",
            Self::Suffragette => "Suffragette line",
            Self::Weaver => "Weaver line",
            Self::Windrush => "Windrush line",
        }
    }

    /// Returns the kind of service the line belongs to.
    #[must_use]
    pub const fn mode(self) -> Mode {
        match self {
            Self::Bakerloo
            | Self::Central
            | Self::Circle
            | Self::District
            | Self::HammersmithCity
            | Self::Jubilee
            | Self::Metropolitan
            | Self::Northern
            | Self::Piccadilly
            | Self::Victoria
            | Self::WaterlooCity => Mode::Tube,
            Self::Dlr => Mode::Dlr,
            Self::Elizabeth => Mode::ElizabethLine,
            Self::Liberty
            | Self::Lioness
            | Self::Mildmay
            | Self::Suffragette
            | Self::Weaver
            | Self::Windrush => Mode::Overground,
        }
    }

    /// Returns the `ref` tag of the line's route relations in OpenStreetMap, such as
    /// `"Hammersmith & City"` or `"Elizabeth"`. The relations' `route` tag is
    /// [`Mode::osm_route`] of the line's [`Line::mode`].
    ///
    /// `None` for the DLR: its relations' `ref` is a service code such as `"B-L"` (Bank –
    /// Lewisham), and the line is the whole of its mode's [`Mode::osm_network`].
    #[must_use]
    pub const fn osm_ref(self) -> Option<&'static str> {
        match self {
            Self::Dlr => None,
            Self::Elizabeth => Some("Elizabeth"),
            other => Some(other.name()),
        }
    }

    /// Returns `true` if the line is drawn hollow: a coloured outline with the background down
    /// the middle, as the TfL map draws the London Overground.
    #[must_use]
    pub const fn is_hollow(self) -> bool {
        matches!(self.mode(), Mode::Overground)
    }

    /// Returns `true` if trains of the two lines run on the same tracks somewhere: the
    /// sub-surface lines (Circle, District, Hammersmith & City, Metropolitan) with each other,
    /// the Piccadilly with the District and the Metropolitan, the Metropolitan with the Jubilee,
    /// the Lioness with the Bakerloo (Queen's Park – Harrow & Wealdstone) and the Mildmay with
    /// the District (Gunnersbury – Richmond). Every line shares track with itself.
    ///
    /// Deep-tube lines that only meet at interchanges never share: their tunnels are separate,
    /// however close they run. The same goes for the DLR, the Elizabeth line and the Overground
    /// lines outside those two stretches: they run on tracks of their own beside the Tube and
    /// beside each other (OpenStreetMap shares no track between them).
    #[must_use]
    pub fn shares_track_with(self, other: Self) -> bool {
        use Line::{
            Bakerloo, Circle, District, HammersmithCity, Jubilee, Lioness, Metropolitan, Mildmay,
            Piccadilly,
        };
        let sub_surface = |l: Self| matches!(l, Circle | District | HammersmithCity | Metropolitan);
        self == other
            || (sub_surface(self) && sub_surface(other))
            || matches!(
                (self, other),
                (Piccadilly, District | Metropolitan)
                    | (District | Metropolitan, Piccadilly)
                    | (Metropolitan, Jubilee)
                    | (Jubilee, Metropolitan)
                    | (Lioness, Bakerloo)
                    | (Bakerloo, Lioness)
                    | (Mildmay, District)
                    | (District, Mildmay)
            )
    }

    /// Returns the line's colour as `0xRRGGBB`.
    ///
    /// Tube values are TfL's line-diagram colours; the DLR, Elizabeth line and Overground values
    /// are TfL's digital colours. Two Overground lines reuse a Tube colour (Windrush is the Central's
    /// red, Weaver the Metropolitan's maroon), as at TfL; [`Line::is_hollow`] tells them apart.
    /// The API doesn't expose colours, so they're fixed here; OpenStreetMap's `colour` tags differ
    /// slightly and aren't used.
    #[must_use]
    pub const fn colour(self) -> u32 {
        match self {
            Self::Bakerloo => 0x00B2_6313,
            Self::Central | Self::Windrush => 0x00DC_241F,
            Self::Circle => 0x00FF_D329,
            Self::District => 0x0000_7D32,
            Self::HammersmithCity => 0x00F4_A9BE,
            Self::Jubilee => 0x00A1_A5A7,
            Self::Metropolitan | Self::Weaver => 0x009B_0058,
            Self::Northern => 0x0000_0000,
            Self::Piccadilly => 0x0000_19A8,
            Self::Victoria => 0x0000_98D8,
            Self::WaterlooCity => 0x0093_CEBA,
            Self::Dlr => 0x0000_AFAD,
            Self::Elizabeth => 0x0069_50A1,
            Self::Liberty => 0x0061_686B,
            Self::Lioness => 0x00FF_A600,
            Self::Mildmay => 0x0000_6FE6,
            Self::Suffragette => 0x0018_A95D,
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
    use std::collections::HashSet;

    use super::{Line, Mode};

    #[test]
    fn ids_round_trip() {
        for line in Line::ALL {
            assert_eq!(Line::from_id(line.id()), Some(line));
        }
        assert_eq!(Line::from_id("dlr"), Some(Line::Dlr));
        assert_eq!(Line::from_id("tram"), None);
        assert_eq!(Line::from_id("elizabeth"), Some(Line::Elizabeth));
        assert_eq!(Line::from_id("windrush"), Some(Line::Windrush));
    }

    #[test]
    fn all_is_in_declaration_order_and_grouped_by_mode() {
        assert!(Line::ALL.is_sorted());
        let modes: Vec<Mode> = Line::ALL.iter().map(|l| l.mode()).collect();
        assert!(modes.is_sorted(), "{modes:?}");
        let count = |m: Mode| modes.iter().filter(|&&x| x == m).count();
        assert_eq!(
            (
                count(Mode::Tube),
                count(Mode::Dlr),
                count(Mode::ElizabethLine),
                count(Mode::Overground)
            ),
            (11, 1, 1, 6)
        );
        assert_eq!(Line::ALL[11], Line::Dlr);
        assert_eq!(Line::ALL[12], Line::Elizabeth);
    }

    #[test]
    fn modes_list_every_line_once_in_order() {
        let listed: Vec<Line> = Mode::ALL.into_iter().flat_map(Mode::lines).collect();
        assert_eq!(listed, Line::ALL);
        assert_eq!(Mode::Dlr.lines().collect::<Vec<_>>(), [Line::Dlr]);
        assert_eq!(
            Mode::ElizabethLine.lines().collect::<Vec<_>>(),
            [Line::Elizabeth]
        );
        assert_eq!(Mode::Overground.lines().next(), Some(Line::Liberty));
    }

    #[test]
    fn modes_osm_refs_and_hollowness() {
        assert_eq!(Line::Victoria.mode(), Mode::Tube);
        assert_eq!(Line::Elizabeth.mode(), Mode::ElizabethLine);
        assert_eq!(Line::Mildmay.mode(), Mode::Overground);
        assert_eq!(Line::Dlr.mode(), Mode::Dlr);
        assert_eq!(
            Mode::ALL.map(Mode::id),
            ["tube", "dlr", "elizabeth-line", "overground"]
        );
        assert_eq!(Line::HammersmithCity.osm_ref(), Some("Hammersmith & City"));
        assert_eq!(Line::Elizabeth.osm_ref(), Some("Elizabeth"));
        assert_eq!(Line::Elizabeth.name(), "Elizabeth line");
        assert_eq!(Line::Weaver.osm_ref(), Some("Weaver"));
        assert_eq!(Line::Dlr.osm_ref(), None);
        assert_eq!(Mode::Tube.osm_route(), "subway");
        assert_eq!(Mode::Dlr.osm_route(), "light_rail");
        assert_eq!(Mode::Overground.osm_route(), "train");
        assert_eq!(
            Mode::ALL.map(Mode::osm_network),
            [
                Some("London Underground"),
                Some("Docklands Light Railway"),
                None,
                None
            ]
        );
        // Every line is found by its ref, or is the only line of a mode found by its network.
        for line in Line::ALL {
            assert!(
                line.osm_ref().is_some()
                    || (line.mode().osm_network().is_some() && line.mode().lines().count() == 1),
                "{line}"
            );
        }
        assert!(!Line::Dlr.is_hollow());
        let hollow: Vec<Line> = Line::ALL.into_iter().filter(|l| l.is_hollow()).collect();
        assert_eq!(
            hollow,
            [
                Line::Liberty,
                Line::Lioness,
                Line::Mildmay,
                Line::Suffragette,
                Line::Weaver,
                Line::Windrush
            ]
        );
    }

    #[test]
    fn full_names_say_line_once() {
        for line in Line::ALL.into_iter().filter(|&l| l != Line::Dlr) {
            let full = line.full_name();
            assert!(full.starts_with(line.name()), "{full}");
            assert!(
                full.ends_with(" line") && !full.ends_with("line line"),
                "{full}"
            );
        }
        assert_eq!(Line::WaterlooCity.full_name(), "Waterloo & City line");
        assert_eq!(Line::Elizabeth.full_name(), "Elizabeth line");
        assert_eq!(Line::Windrush.full_name(), "Windrush line");
        assert_eq!(Line::Dlr.full_name(), "DLR");
    }

    #[test]
    fn colours() {
        assert_eq!(Line::Elizabeth.colour(), 0x0069_50A1);
        assert_eq!(Line::Lioness.colour(), 0x00FF_A600);
        // TfL reuses two Tube colours for the Overground; only solid lines must all differ.
        assert_eq!(Line::Windrush.colour(), Line::Central.colour());
        assert_eq!(Line::Weaver.colour(), Line::Metropolitan.colour());
        let solid: HashSet<u32> = Line::ALL
            .into_iter()
            .filter(|l| !l.is_hollow())
            .map(Line::colour)
            .collect();
        assert_eq!(solid.len(), 13);
        assert_eq!(Line::Dlr.colour(), 0x0000_AFAD);
        let hollow: HashSet<u32> = Line::ALL
            .into_iter()
            .filter(|l| l.is_hollow())
            .map(Line::colour)
            .collect();
        assert_eq!(hollow.len(), 6);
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
        assert!(Line::Lioness.shares_track_with(Line::Bakerloo));
        assert!(Line::Mildmay.shares_track_with(Line::District));
        assert!(!Line::Elizabeth.shares_track_with(Line::Central));
        assert!(!Line::Suffragette.shares_track_with(Line::District));
        assert!(!Line::Mildmay.shares_track_with(Line::Windrush));
        assert!(!Line::Lioness.shares_track_with(Line::Mildmay));
        for other in Line::ALL.into_iter().filter(|&l| l != Line::Dlr) {
            assert!(!Line::Dlr.shares_track_with(other), "DLR / {other}");
        }
    }

    #[test]
    fn serde_uses_tfl_ids() {
        let json = serde_json::to_string(&Line::HammersmithCity).expect("serializes");
        assert_eq!(json, "\"hammersmith-city\"");
    }
}
