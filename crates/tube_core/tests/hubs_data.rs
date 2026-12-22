//! Interchange connectors (M12a, M12b) on the committed `data/network.json`: thin lines joining the
//! capsules of stations in one complex.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use tube_core::{Geometry, LatLon, Line, Mode, Network, ScreenPx, StationId, Viewport};

static GEOMETRY: LazyLock<Geometry> = LazyLock::new(|| {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/network.json");
    Geometry::new(Network::load(&path).expect("data/network.json loads"))
});

/// An 800 × 600 view at `zoom` centred on Paddington.
fn view(zoom: f64) -> Viewport {
    Viewport {
        center: LatLon {
            lat: 51.5154,
            lon: -0.1755,
        },
        zoom,
        width: 800.0,
        height: 600.0,
    }
}

/// The middle of `id`'s capsule.
fn centre(geometry: &Geometry, id: &str, viewport: &Viewport) -> ScreenPx {
    let (a, b) = geometry
        .capsule(&StationId::new(id), viewport)
        .expect("a capsule");
    ScreenPx {
        x: f64::midpoint(a.x, b.x),
        y: f64::midpoint(a.y, b.y),
    }
}

fn same(a: ScreenPx, b: ScreenPx) -> bool {
    (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9
}

/// The connectors whose two ends are both among `ids`' capsule centres.
fn connectors_among(geometry: &Geometry, ids: &[&str], viewport: &Viewport) -> usize {
    let centres: Vec<ScreenPx> = ids
        .iter()
        .filter_map(|id| {
            geometry
                .capsule(&StationId::new(*id), viewport)
                .map(|_| centre(geometry, id, viewport))
        })
        .collect();
    let at_centre = |p: ScreenPx| centres.iter().any(|&c| same(c, p));
    geometry
        .hub_connectors(viewport)
        .into_iter()
        .filter(|&(a, b)| at_centre(a) && at_centre(b))
        .count()
}

#[test]
fn every_complex_is_joined_once() {
    // 30 complexes with two or more stations: a station fewer links than stations each.
    // Paddington's four take 3; Liverpool Street's, Whitechapel's, Canary Wharf's and
    // Stratford's three take 2: 36 in all. M12a had 25 and 29; the DLR (M12b) joins Bank,
    // Canning Town, Custom House, Shadwell and West Ham, and is a third station at Canary Wharf
    // and Stratford.
    let geometry = &*GEOMETRY;
    for zoom in [11.0, 14.0, 16.5] {
        assert_eq!(geometry.hub_connectors(&view(zoom)).len(), 36, "z{zoom}");
    }
    let paddington = ["940GZZLUPAC", "940GZZLUPAH", "910GPADTLL", "910GPADTON"];
    assert_eq!(connectors_among(geometry, &paddington, &view(14.0)), 3);
    let canary_wharf = ["940GZZLUCYF", "940GZZDLCAN", "910GCANWHRF"];
    assert_eq!(connectors_among(geometry, &canary_wharf, &view(14.0)), 2);
    let bank = ["940GZZLUBNK", "940GZZDLBNK"];
    assert_eq!(connectors_among(geometry, &bank, &view(14.0)), 1);
    // Every end is the centre of a capsule in the complex.
    let viewport = view(14.0);
    let centres: Vec<ScreenPx> = geometry
        .network()
        .stations()
        .iter()
        .filter(|s| s.hub.is_some())
        .map(|s| centre(geometry, s.id.as_str(), &viewport))
        .collect();
    for (a, b) in geometry.hub_connectors(&viewport) {
        assert!(centres.iter().any(|&c| same(c, a)), "{a:?}");
        assert!(centres.iter().any(|&c| same(c, b)), "{b:?}");
    }
}

#[test]
fn connectors_are_short() {
    // The farthest-apart complex, Canary Wharf, is about 300 m across: 52 px at z14 (5.95 m a
    // pixel at 51.5° N). A long connector would mean a wrong link.
    let viewport = view(14.0);
    let longest = GEOMETRY
        .hub_connectors(&viewport)
        .into_iter()
        .map(|(a, b)| (a.x - b.x).hypot(a.y - b.y))
        .fold(0.0, f64::max);
    assert!(longest > 30.0 && longest < 60.0, "{longest}");
}

#[test]
fn hidden_lines_drop_their_stations() {
    let mut geometry = GEOMETRY.clone();
    // The Tube alone: only Hammersmith's two stations and Paddington's two Tube stations.
    let tube: BTreeSet<Line> = Mode::Tube.lines().collect();
    geometry.set_visible(&tube);
    assert_eq!(geometry.hub_connectors(&view(14.0)).len(), 2);
    // Without the Elizabeth line, Paddington keeps its two Tube stations, and Liverpool
    // Street its Tube station and the Weaver's.
    let no_elizabeth: BTreeSet<Line> = Line::ALL
        .into_iter()
        .filter(|&l| l != Line::Elizabeth)
        .collect();
    geometry.set_visible(&no_elizabeth);
    let viewport = view(14.0);
    let paddington = ["940GZZLUPAC", "940GZZLUPAH", "910GPADTLL", "910GPADTON"];
    assert_eq!(connectors_among(&geometry, &paddington, &viewport), 1);
    let liverpool_street = ["940GZZLULVT", "910GLIVSTLL", "910GLIVST"];
    assert_eq!(connectors_among(&geometry, &liverpool_street, &viewport), 1);
    // Nothing shown, nothing joined.
    geometry.set_visible(&BTreeSet::new());
    assert_eq!(geometry.hub_connectors(&viewport).len(), 0);
}
