# Live London Tube map in GPUI — design

**Status:** approved 2026-12-01 · **Plan:** [`docs/superpowers/plans/2026-12-01-live-tube-map.md`](../plans/2026-12-01-live-tube-map.md)

## Why

This project is for learning **GPUI** (Zed's Rust UI framework) and Rust, using a **live geographic
map of London Underground trains** as the vehicle. It's the idea behind
https://traintimes.org.uk/map/tube/ (whose data looked stalled from 2026-11-23), rebuilt as a native
macOS app. **The person building it writes all the code**; Claude explains, points at sources,
unblocks and reviews.

The TfL API, OpenStreetMap's Tube routes and Zed's GPUI source were checked live on 2026-12-01.
Target machine: macOS on Apple Silicon · Rust 1.100.1 (Zed pins 1.100.0) · Xcode Command Line Tools
only.

## Decisions

| Topic | Decision | Made by |
|---|---|---|
| Purpose | Learn GPUI & Rust; the map is the vehicle | builder |
| Who codes | The builder writes all the code; Claude guides and reviews | builder |
| Backdrop | OpenStreetMap street tiles under the lines, with a toggle; built last | builder |
| GPUI source | Zed's git repo pinned to one commit (`gpui` + `gpui_platform`) | builder |
| Track shape | Real track curves from OpenStreetMap; straight lines only where matching fails | builder |
| Shared track | Lines that share track drawn side by side, like the Tube map | builder |
| Station names | Drawn on the map when zoomed in (zoom ≥ 14), never overlapping | builder |
| Code style | [Microsoft Pragmatic Rust Guidelines](https://github.com/microsoft/rust-guidelines): lints, canonical error structs, documented constants, `tracing`, `mimalloc` | builder |
| Lines | The 11 Tube lines for v1; M12a adds the Elizabeth line and the 6 Overground lines (Liberty, Lioness, Mildmay, Suffragette, Weaver, Windrush) as separate lines; M12b adds the DLR | proposal, then builder |
| Line order (M12a, M12b) | The 11 Tube lines as before, then the DLR (M12b), then the Elizabeth line, then the Overground lines alphabetically | builder |
| New colours (M12a) | TfL's official values; the Overground drawn hollow (a double line, as on the TfL map), the Elizabeth line solid | builder |
| Interchanges (M12a) | Each mode keeps its own station and capsule; stations of one complex are joined by a thin connector and share one name | builder |
| Panel (M12a, M12b) | Small mode headers: Underground, DLR (M12b), Elizabeth line, Overground | builder |
| DLR (M12b) | `dlr`, "DLR", `#00AFAD`, solid; its trains are rebuilt from arrival times along the line, per destination (see "DLR trains") | user |
| Following a train (M13) | Click a train to follow it; Esc or a click on empty map stops; dragging still pans | user |
| Layout | Geographic only | proposal |
| Repo shape | Cargo workspace: `tube_core` (no GPUI) + `tube_map` (the GPUI app) | proposal |
| Station/track data | Generated once into a committed `data/network.json` | proposal |
| HTTP | Blocking `ureq` run on GPUI's background executor (GPUI isn't tokio) | proposal |
| Train grouping | By id + destination + location, not id alone (see "Grouping") | Claude, after review |

## Goals, non-goals, anti-goals

**Goals**
- A macOS app showing the 11 Tube lines (and, from M12a, the Elizabeth line and the Overground, and
  from M12b the DLR) on
  a real map: line colours, stations, and trains that glide along the real track, refreshed from
  TfL every 30 s.
- Real track curves; shared track drawn side by side; station names when zoomed in; pan and zoom
  (drag, scroll, trackpad pinch, keys); hover tooltips; following one train (M13); a line panel with live status; an OSM
  street-map toggle.
- Every milestone runs, shows something new, and teaches one GPUI idea; pure logic is plain, tested Rust.

**Non-goals (v1)**
- Linux/Windows builds, packaging, code signing, distribution, a per-user API-key flow.
- Other modes: trams, buses, National Rail beyond the Elizabeth line and the Overground. (The
  Elizabeth line and the Overground came in M12a, the DLR in M12b.)
- A schematic view.
- A line order that never crosses at junctions (a research problem — see LOOM by Bast & Brosi).
- Map or widget crates (`gpui-maps`, `ely-maps`, `gpui-component`) — they'd do the learning for you.
- Exact positions — TfL publishes arrival predictions, not locations, so every position is an estimate.

**Anti-goals (a failure even if it works)**
- Using the TfL roundel or the official Tube map design (TfL's IP).
- Breaking OSM's tile policy: prefetching or bulk downloading, a library-default User-Agent, ignoring
  cache headers, hiding the credit.
- Calling TfL more than a few times a minute; querying Overpass from the app (it's a build-time step).
- Burning CPU when nothing moves or the window is hidden.

## Facts the design rests on (verified 2026-12-01)

**GPUI on Zed `main`**
- Dependencies: `gpui` and `gpui_platform` from `https://github.com/zed-industries/zed`, same `rev`.
  `gpui_platform` features: `font-kit` (without it macOS draws no text) and `runtime_shaders` (compiles
  the Metal shaders at launch, so no full Xcode). `inspector` adds GPUI's element inspector.
- Start-up is `gpui_platform::application().run(|cx: &mut App| …)`. The gpui.rs homepage still shows
  the older `Application::new()`; follow `crates/gpui/README.md` at the pinned commit instead.
- Zed's root `Cargo.toml` has `[patch.crates-io]` overrides that don't reach downstream projects. Copy at
  least `async-task` (an executor waker fix); `cargo tree -i <crate>` shows whether any other patched
  crate is in the build.
- Drawing: `canvas(prepaint, paint)`; `PathBuilder::stroke(px(w))` → `window.paint_path`; circles via
  `paint_quad(fill(..).corner_radii(..))`; text via `window.text_system().shape_line(..)` → `paint`.
  On main, each `paint_path` is split into tiles on the CPU every frame → few, long paths, and static
  layers kept out of the animation redraw.
- Async: `cx.spawn` for loops, `cx.background_spawn` for blocking work, `cx.background_executor().timer`
  for delays; a dropped `Task` is cancelled.
- Input: `on_scroll` (`ScrollDelta::Pixels` from trackpads, `Lines` from mouse wheels), `on_pinch`,
  `window.capture_pointer` for drags, hit-testing done by the app; overlays with `deferred(anchored()…)`.
- Images: `Image::from_bytes(ImageFormat::Png, bytes)`, decoded with `Image::to_image_data` on a
  background thread, then drawn in a canvas with `window.paint_image`. `use_render_image` goes
  through GPUI's asset cache, which never evicts, so it isn't used for tiles; an evicted tile is
  freed with `cx.drop_image`. See Rules › Street tiles.
- 47 examples live in `crates/gpui/examples`; the plan points at the relevant ones.

**TfL Unified API**
- No key needed at this app's rate (~3 requests/min; the anonymous limit is reportedly ~50/min; a free
  key from https://api-portal.tfl.gov.uk gives 500/min). Optional `TFL_APP_KEY` env var.
- Tube line ids: `bakerloo central circle district hammersmith-city jubilee metropolitan northern
  piccadilly victoria waterloo-city`.
- Network: `GET /Line/{id}/Route/Sequence/{inbound|outbound}`. Stations and coordinates come from
  `stopPointSequences` (not `stations[]`, which uses interchange "hub" ids and coordinates).
  `lineStrings` is an array of *strings*, each holding JSON to parse again, coordinates `[lon, lat]`,
  straight between stations. Northern has 8 overlapping strings and 52 stations.
- Live: `GET /Line/<all 11 ids, comma-separated>/Arrivals` → ~4,000 predictions, 3.7 MB (166 KB with
  `Accept-Encoding: gzip`). Cached for 30 s; values move in 30 s steps; data is about a minute old on
  arrival.
- Status: `GET /Line/Mode/tube/Status` → `lineStatuses[].statusSeverity` (10 = Good Service). The
  codes are not ordered by how bad they are (0 Special Service, 16 Not Running, 20 Service Closed), so
  show the worst by the badness ranking in "Line panel" below, not the lowest code.
- `currentLocation`: "Between X and Y" 34% · "At X Platform N" 32% · "Approaching X" 10% · "Left X" 8% ·
  "At X" 8% · "At Platform" 4% · sidings 2% · "Departed X" 1% · rare others or blank.
- Station names in that text match `stationName` minus " Underground Station" 92% of the time → a
  normaliser plus an alias table.
- `vehicleId` isn't unique: lines share ids, and on the sub-surface lines (Circle, District, H&C,
  Metropolitan) one id can cover several trains ("000", "010") and one train can be listed under two lines.
- **M12a (checked live 2026-12-22).** New line ids `elizabeth liberty lioness mildmay suffragette
  weaver windrush`; their modes are `elizabeth-line` and `overground`. One arrivals URL takes all 18
  ids (about 8,700 predictions with the DLR, 335 KB gzipped). Status: `GET
  /Line/Mode/tube,elizabeth-line,overground/Status`. Rail predictions have a blank
  `currentLocation`, a unique `vehicleId` per service, names ending " Rail Station", and reach 2 hours
  ahead, with a vehicle's next trip under the same id. Route sequences carry each stop's
  `topMostParentId`: a `HUB…` id names an interchange complex (Paddington's four stations are
  `HUBPAD`). A few arrivals use another id of the same complex than the route
  (`910GWCHAPEL` for the Elizabeth line's `910GWCHAPXR`, and Farringdon, Abbey Wood, New Cross).
- **M12b (checked live 2026-12-22).** The DLR: line id and mode `dlr`, name "DLR". The arrivals URL
  takes 19 ids; status comes from `/Line/Mode/tube,dlr,elizabeth-line,overground/Status`. DLR
  predictions have a blank `vehicleId`, `currentLocation` and `towards`, names ending
  " DLR Station", and times in whole minutes (to a second or two). Their `id` is not a
  train's: in four polls about a minute apart, every prediction at a station had the same id, one of
  45, unchanged from poll to poll. The route sequences run two stretches of the Delta junction one
  way only: Westferry → Canary Wharf (Bank to Lewisham, under the junction) and West India Quay →
  Westferry (the other way); every other stretch is run both ways. In OSM the DLR is
  `route=light_rail` with `network=Docklands Light Railway` (12 relations); its `ref` is a
  service code such as `B-L`, not the line. DLR stations join the hubs of their complexes (Bank,
  Canary Wharf, Canning Town, Custom House, Shadwell, Stratford, West Ham); Tower Gateway is a hub
  of its own, apart from Tower Hill.
- Credit: "Powered by TfL Open Data" plus Ordnance Survey / Geomni lines — confirm the exact wording on
  TfL's transport-data terms page.
- Colours aren't in the API. TfL line-diagram values (via TfL's forum — verify): Bakerloo `#B26313` ·
  Central `#DC241F` · Circle `#FFD329` · District `#007D32` · H&C `#F4A9BE` · Jubilee `#A1A5A7` ·
  Metropolitan `#9B0058` · Northern `#000000` · Piccadilly `#0019A8` · Victoria `#0098D8` ·
  Waterloo & City `#93CEBA`. M12a, TfL's digital colours (they match OSM's `colour` tags):
  Elizabeth `#6950A1` · Liberty `#61686B` · Lioness `#FFA600` · Mildmay `#006FE6` · Suffragette
  `#18A95D` · Weaver `#9B0058` (the Metropolitan's) · Windrush `#DC241F` (the Central's). The two
  shared colours are told apart by the hollow style.

**OpenStreetMap track (for real curves)** — OSM maps each Tube service as a `route=subway` relation
tagged `network=London Underground`: 98 relations, one per service pattern and direction (plus a
Central line "sidings" relation to skip), each with `ref` (e.g. `Victoria`, `Hammersmith & City`) and
`colour` tags. Their members are `railway=subway` ways — Victoria, Brixton → Walthamstow Central, is
32 ways. Members carry roles: track ways have an empty role, stops are nodes whose role starts with
`stop`, in running order. The public Overpass server is often at capacity and `out geom` lacks stop
names, so (as built in M6, 2026-12-12) Overpass only lists the relation ids (`out tags`, tried on
mirrors in turn) and each relation comes from the OSM API's `relation/{id}/full.json`, which has
every node's coordinates and tags. 28 of the 98 relations were edited in the month before, so the
trimmed result is committed as `data/osm/routes.json` and only refreshed on request. Licence ODbL: credit
"© OpenStreetMap contributors"; `network.json` becomes ODbL-derived data. OSM's colour tags differ
from TfL's (Central `#e42313` vs `#DC241F`) — keep TfL's. From M12a one Overpass query lists both
the Tube relations and the `route=train` relations whose `ref` is one of the new lines (Elizabeth,
Liberty, Lioness, Mildmay, Suffragette, Weaver, Windrush) inside 51.2,−1.1,51.9,0.5; a relation
belongs to a line by its `route` and `ref` tags (`osm::line_from_tags`). M12b: the DLR's relations
are found by `route=light_rail` and `network=Docklands Light Railway` (`Mode::osm_network`), as it
has no line `ref` (`Line::osm_ref` is `None`).

**OSM tiles** — `https://tile.openstreetmap.org/{z}/{x}/{y}.png`. Desktop apps are allowed with a
distinct, stable User-Agent (app name and version; a contact is optional, and as built in M11 the
app sends plain `tfl-gpui/0.1`); honour cache headers (keep at least 7 days if there are none); fetch
only visible tiles; keep "© OpenStreetMap contributors" visible, linked to osm.org/copyright. The
policy names no concurrency limit. See "Street tiles" under Rules.

**Prior art** — traintimes' source: https://github.com/dracos/underground-live-map (`bin/fetch.py`
places trains, `js/trains.js` animates them). Its client treats cumulative arrival times as leg
durations — use the differences instead.

## Approaches considered

- **GPUI source** — A: Zed git, pinned ✅ (current API; README, examples and source match the code;
  pinch and pointer capture). B: crates.io 0.2.2 ✗ (frozen since Oct 2025 on an API Zed has moved
  past; no pinch). C: `gpui-pre` 0.3.15 ✗ (not published by Zed; snapshot commit can't be verified;
  weekly churn; its main draw is a widget kit that isn't wanted).
- **Map rendering** — hand-built ✅ vs `gpui-maps` / `ely-maps` ✗ (they pin other GPUI snapshots and
  would skip the learning).
- **Track shape** — OSM curves ✅ vs TfL's straight segments (kept as the fallback).
- **Shared track** — side by side ✅ vs overlap ✗ (the top line hides the others along most of the
  Circle line).
- **Station/track data** — committed `network.json` built by a small CLI ✅ vs fetching at start-up ✗
  (keeps the first drawing milestone pure, makes tests deterministic, works offline, keeps Overpass out
  of the app).
- **Backdrop** — OSM tiles ✅ vs a clean background (kept as the "map off" state).

## Architecture

```
tfl-gpui/
├─ Cargo.toml                 # [workspace]; gpui + gpui_platform pinned once; [patch.crates-io]
├─ crates/
│  ├─ tube_core/              # plain Rust, no GPUI → `cargo test -p tube_core` stays fast
│  │  ├─ src/line.rs          # enum Line and Mode: TfL ids, OSM refs, colours, hollow style
│  │  ├─ src/hubs.rs          # connectors joining an interchange complex's capsules (M12a)
│  │  ├─ src/tfl.rs           # TfL serde types + ureq client
│  │  ├─ src/osm.rs           # OSM route relations: parsing + the committed snapshot
│  │  ├─ src/network.rs       # stations, station-to-station edges with paths, adjacency
│  │  ├─ src/track.rs         # chain ways, snap stations, cut curves, simplify
│  │  ├─ src/names.rs         # station-name normaliser + aliases
│  │  ├─ src/location.rs      # currentLocation text → enum Location
│  │  ├─ src/trains.rs        # predictions → trains → placement → motion
│  │  ├─ src/snapshot.rs      # live state: waiting / fresh / stale / no trains
│  │  ├─ src/geo.rs           # LatLon, Web Mercator, Viewport, tiles in view
│  │  ├─ src/paths.rs         # the one "path between two stations on screen" function
│  │  ├─ src/strands/         # corridors, slots and offsets for shared track
│  │  ├─ src/labels.rs        # station-name placement
│  │  ├─ src/hit.rs           # nearest train / station under the cursor
│  │  ├─ src/follow.rs        # the followed train across polls, and the camera after it (M13)
│  │  ├─ src/status.rs        # worst status per line
│  │  ├─ src/tiles.rs         # tile disk cache + HTTP freshness rules
│  │  ├─ src/bin/build_network.rs
│  │  └─ tests/fixtures/      # real TfL and Overpass JSON captured once
│  └─ tube_map/               # the GPUI app
│     └─ src/  main · map_view · network_layer · trains_layer · names_layer · tile_layer · overlay ·
│              panel · live
├─ data/network.json          # committed output of build_network
└─ data/osm/routes.json       # committed OSM snapshot: route track ways + stops
```

```mermaid
flowchart LR
  subgraph Build["build time, run rarely"]
    TfLS["TfL route sequences"] --> BN["build_network"]
    OSMR["OSM routes: snapshot, refreshed on request"] --> BN
  end
  BN --> Net["data/network.json"]
  TfL["TfL API"] -->|"arrivals every 30 s"| Live["live.rs poller"]
  Live -->|"predictions"| Trains["tube_core::trains"]
  Net --> Trains
  Net --> Strands["tube_core::strands"]
  Trains -->|"trains + motion"| View["MapView state"]
  Strands --> View
  View -->|"position_at(now)"| TL["trains layer, ~30 fps"]
  View --> NL["lines, stations, names: redrawn on pan/zoom"]
  OSM["OSM tiles"] --> Cache["tile cache: disk + memory"] --> TiL["tile layer"]
```

Layers, bottom to top: tiles · line strands (hollow Overground middles included) · interchange
connectors and station capsules · trains · station names (zoom ≥ 14) ·
status bar (last update, map toggle, credits) · follow card (M13) · tooltip · side panel. The
followed train is the topmost of the trains.

**Station-to-station paths.** Every piece of line between two adjacent stations is a polyline — two
points until real curves arrive. Drawing, train placement (by distance along the path), strands and
hit-testing all go through one function that returns that path on screen, so curves and strands arrive
as data changes, not rewrites.

## Rules

### Grouping predictions into trains
(Claude's call, after a reviewer checked live data.)
1. Normalise each record's `currentLocation`: "At Platform" → "At <its station>"; drop " Platform N".
2. Drop exact duplicates on (`vehicleId`, `naptanId`, `expectedArrival`), ignoring `lineId` — a train
   listed under two lines collapses to one.
3. Group by (`vehicleId`, destination, normalised location), where destination is
   `destinationNaptanId`, else `destinationName`, else `towards`. All of one train's records share its
   location; two trains sharing an id are in different places, so they separate.
4. Merge groups with the same `vehicleId` whose next stop is the same station within 60 s
   (near-duplicates from two reporting sources).
5. Within a group keep the earliest record per station. The train's line (colour, panel toggle) is the
   `lineId` on most of its records; on a tie, the line with more records at a station id of its own
   (M12a: TfL lists a Windrush train's Clapham Junction arrival under the Mildmay too, at
   `910GCLPHMJC`), then the line first in `Line` order.
6. Match trains between polls by shared prediction `id`s (stable across refreshes), not by `vehicleId`.

M12b: DLR predictions skip rules 3 to 5 (rule 6 matches them by made-up keys); see "DLR trains". In rule 2 they also need the same
destination, since every DLR `vehicleId` is blank.

### Placing a train
For each train in a snapshot (progress = fraction of the path's length):
1. Timeline = its predictions sorted by `expectedArrival`: (S1, t1), (S2, t2), … — S1 is the next stop.
2. Start point from the train's `currentLocation` (traintimes' rules; tts = seconds until S1):
   - "At Platform" / "At S1" / "At S1 Platform N" → at S1
   - "Between A and B" → on A→B at progress (T − tts) / T, where T = tts + 30 if tts > 150, else 180
   - "Left / Departed / Leaving A" → on A→S1 at progress 30 / (tts + 30)
   - "Approaching S1" → at, or just before, S1
   - a station name that can't be resolved → on the path into S1, placed by time alone (as "Between")
   - sidings, depots, unparseable → hide (or keep the last known position)
3. Between polls: glide towards S1, arriving at t1, then on through later stops only while each is
   adjacent to the previous one on the train's line and the times increase; at the first break, wait at
   that station for the next poll (a bad grouping costs a pause, not a dot leaping across London). Use
   the *differences* between successive arrival times, dwell briefly at stations, never move a matched
   train backwards, and ease to a new estimate over about a second.

### Real track curves
Built by `build_network` (`tube_core::track`). The rules below came from scouting all 379 edges
against OSM on 2026-12-11; each fixes a case that failed without it.
1. Read each line's OSM route relations from the snapshot; skip those named siding, depot or
   "between switches". Track = ways with an empty role; stops = nodes whose role starts with `stop`.
2. Chain each relation's ways into polylines by exact coordinate equality, reversing ways as needed.
3. Map each relation's stops to the nearest station of the same line within 400 m. Try relations in
   this order, using the first group that gives any valid cut:
   1. the line's relations stopping at the lower station id and then the higher;
   2. the line's relations stopping at them the other way;
   3. the same two groups from lines that share track with it (Circle, District, H&C and
      Metropolitan with each other; Piccadilly with District and Metropolitan; Metropolitan with
      Jubilee; from M12a, Lioness with Bakerloo and Mildmay with District), reported as borrowed;
   4. every relation of the line, reported as not stopping at both.

   Each direction's track can run tens of metres from the other's, so taking every edge from the
   same direction puts lines sharing track on one curve, which M7 needs. Without the stop order,
   Camden Town–Euston ran via Mornington Crescent.
3a. A relation that stops at a station must have that stop within 60 m of the track it is cut from,
   and within 250 m along it of where the station snaps; otherwise it gives no cut for the edge.
   The Circle's relations miss the ways past Praed Street, so their Edgware Road–Paddington cut ran
   along the H&C's alignment 280 m from their own Paddington stop; the Circle now borrows the
   District's curve there.
4. Snap each station to every *pass* of the track within 300 m and cut between the closest pair of
   passes along it: the Circle line passes Edgware Road and Paddington twice. Never raise 300 m —
   400 m snaps West Kensington onto Earl's Court's track.
5. A station beyond 300 m may snap to a track end if the relation's own stop for it lies within 50 m
   of that end (Heathrow Terminal 5, 328 m).
6. Among candidates no more than 0.2 longer (as a multiple of the straight distance) than the most
   direct one, and no longer than 1.6× while the most direct one isn't, pick the one whose stations
   snapped closest; then the ratio nearest 1; then the lowest relation id. "Most direct" only counts
   cuts at least as long as the straight line: a shorter cut means far snaps onto a partial piece of
   track, and must not squeeze out a real curve.
7. Over 1.6×: straight (reported) if the curve passes within 150 m of another station of the line;
   otherwise keep it — Heathrow's one-way T4 loop and the Jubilee's swing past Regent's Park are real.
8. Straight if the larger snap distance is over half the curve's length (very short edges).
9. Bend the cut's ends onto the station dots: point k at distance s of L moves by
   (1 − s/L)(A − start) + (s/L)(B − end). TfL gives one point per station complex, up to ~270 m from
   a line's platforms; report any end bent more than 90°.
10. Store curves at a quarter-pixel of detail at zoom 17; the app simplifies once per whole zoom
    level (Douglas–Peucker, 0.5 px) and draws the copy for the current level.
11. Distances are in a local flat projection (x = lon · cos 51.5°, y = lat, scaled to metres) —
    accurate enough across London. Each rebuild prints the fallbacks, edges to check by eye, and
    the curves that moved more than 20 m since the last build.

### Side-by-side strands
Built once at load by `tube_core::strands`; `Geometry` holds the result. The rules were measured on
the real data with a prototype before they were written in Rust.

0. **Units and constants.** Analysis runs in ground metres on the Web Mercator plane, scaled by
   cos 51.5°. Screen y points down. Curves are sampled every 10 m. Constants: TOL = 30 m, FRAC = 0.9,
   STATION_TOL = 60 m, MAX_HOPS = 12, TAIL_TOL = 20 m, MIN_TAIL = 100 m, END_EPS = 20 m,
   SPACING = 4 px (line width 3 + 1), MITER_MAX = 2, DP = 0.5 px per whole zoom level,
   THROUGH_DOT = −0.5. They live in `StrandParams`.
1. **May share.** Two lines may be drawn as one bundle only if they are the same line or the pair is
   in the table `Line::shares_track_with`: every pair within {Circle, District, H&C, Met}, plus
   {Picc, District}, {Picc, Met} and {Met, Jubilee}, and from M12a {Lioness, Bakerloo} (Queen's
   Park – Harrow & Wealdstone) and {Mildmay, District} (Gunnersbury – Richmond). Every merge in
   rules 3, 5 and 7 must pass this gate. Deep-tube pairs that run close together (Northern and
   Victoria at Euston, Central and District at Mile End) are never bundled, even where they draw on
   top of each other; nor are the Elizabeth line and the Overground lines with anything else.
   Where an Overground line stops at a Tube line's own platforms, the two ids are one station
   (`Network::same_station`), so the pair can share corridors.
2. **Running together.** near(E→F) is the share of E's 10 m samples that lie within TOL of polyline
   F. E and F run together if near(E→F) ≥ FRAC and near(F→E) ≥ FRAC.
3. **Pair corridors.** Group edges by unordered station pair. Inside a group, join two edges if they
   run together (rule 2) and may share (rule 1). Joining is transitive, so the gate holds for pairs,
   not whole bundles: at Gloucester Road the Piccadilly joins Circle and District through the
   District. Each cluster becomes one corridor (u, v). Its curve is the member with the least summed
   mean distance to the others; ties go by slot order. A corridor stores only that one curve,
   oriented u→v.
4. **Nodes and routes.** A corridor joins two nodes. A node is a station or a virtual junction
   (rule 7). Each edge (line, a, b) has a route: an ordered list of (corridor, forward) pieces
   leading from a to b.
5. **Express riders.** Edge E = (L, a, b) becomes a rider on host line H ≠ L if all of these hold:
   - L and H may share, and L may share with every line on the host corridors.
   - a and b are both on H.
   - H's shortest chain from a to b has 2 to MAX_HOPS hops.
   - E and the joined host curves run together (rule 2).
   - The stations in between project onto E in order, each within STATION_TOL.

   If several hosts qualify, take the one with most hops, then the first in slot order. The rider's
   route becomes the host pieces, L joins those corridors, and E's own curve is dropped. If that
   leaves E's old corridor with other members, pick its curve again.
6. **Line sets.** lines(c) is the set of lines whose routes include corridor c. Each (corridor,
   line) pair has one slot.
7. **Y-tails at virtual junctions.** Two corridors C and D that end at the same node s are split
   when all of these hold:
   - Every line of C may share with every line of D.
   - Running from s, C stays within TAIL_TOL of D for run_c, and D within TAIL_TOL of C for run_d.
   - min(run_c, run_d) ≥ MIN_TAIL.
   - Neither run covers its whole corridor to within END_EPS. If they share both end stations,
     neither may be whole.

   To split, put junction J on the corridor with more lines (ties: lower id), run_c along it. The
   shared corridor S runs from s to J and carries lines(C) ∪ lines(D). C′ and D′ run from J to
   their far ends. Every route through C or D now goes through S and then C′ or D′. If D covers all
   of C, C's far end is a junction and D runs on past it, D becomes [C, D′]. Repeat, longest run
   first, until nothing qualifies. Two branches of one line split the same way; the line then
   appears once on S.
8. **Through pairs.** For each line L and node s, take the corridors carrying L that end at s. Two
   of them form a through pair. With more than two, a pair counts only if its outgoing tangents
   (from s to the point min(60 m, length/3) along) have a dot product below THROUGH_DOT.
9. **Orientation.** Each corridor has a flip bit; it is drawn u→v if the bit is 0, else v→u. A
   through pair must keep the line on the same side. Its weight is the shorter corridor's length in
   metres if both carry at least 2 lines, else 0.001. Add the constraints heaviest first to a parity
   union-find; skip and report any that contradicts it.
10. **Slots.** Lines take the order `strands::SLOT_ORDER`, as on the Tube map: Metropolitan, H&C,
    Circle, District, (Mildmay,) Piccadilly, Jubilee, Central, Bakerloo, (Lioness,) Northern,
    Victoria, W&C, then (M12a) Elizabeth, Liberty, Suffragette, Weaver, Windrush. On a
    corridor with n visible lines, line i sits (i − (n−1)/2) × SPACING px to the left of the drawn
    direction, where left of t is (t.y, −t.x).
11. **Strands per whole zoom level z.** Project the corridor's curve to pixels at z and simplify it
    with Douglas–Peucker at DP. Each inner vertex gets a miter offset, capped at MITER_MAX × the
    offset; end vertices use their own segment's normal. Then unfold: while an offset segment runs
    against its source segment, delete its inner vertex. Store each vertex as (latitude/longitude,
    pixel offset). Build all 8 levels at load, and again only when the visible lines change.
12. **Screen path.** `Geometry::screen_path(line, a, b, viewport)` joins the line's strands along
    the edge's route, each vertex at `to_screen(point) + offset`. At a virtual junction where the
    line's slot changes, drop the junction vertex on both sides, so the change is one diagonal. The
    offset depends only on the whole zoom level, never on pan or fractional zoom: nothing jitters
    and the spacing stays the same.
13. **Trains.** A train is at `point_along(screen_path(line, from, to), progress)`, so it rides its
    own line's strand through every piece of its route, rider and tail pieces included.
    - A train whose own line is hidden is not drawn or hit-tested, wherever it is.
    - Borrowed track: if the train's own line is shown but its position's line is hidden (a
      fallback edge of another line), it rides the first visible line, in `Line` order, that joins
      the same two stations. If none does, it is not drawn.
14. **Capsules** (stations only, never junctions). The ends are the strand ends at station s of
    every line that stops at s; a line passing without stopping adds nothing. The main corridor is
    the one with most ends (ties: lower id). The capsule runs along the main corridor's normal at s,
    from the lowest end to the highest. Stroke it with round caps: dark 6.5 px, then white 4 px on
    top. A capsule with no length is a round dot of the same sizes.
15. **Visibility.** Hidden lines leave every line set before rules 8–11: slots rebalance and
    corridors with no visible line are not drawn. Rules 1–7 run once, over all lines.
16. **Drawing.** Stroke each (corridor, line) strand once, with round joins, all of one line's
    strands in one path: halos first, then colours. Hollow lines (the Overground, M12a) are
    painted before the solid ones, each as its colour at full width and then its middle at 45 %
    of the width in the hollow fill (see "Interchanges and the Overground"). Interchange
    connectors and capsules go on top.

### Station names
Placed by `tube_core::labels`, drawn by the app's names layer. The rules were measured on the real
data with a prototype before they were written in Rust. You chose one name per same-name pair, a
light hold (HOLD = 6) and the repair step.

0. **Units.** Screen px, y down. A level z is a whole zoom level, 14 to 17. Inside it the map scales
   by s = 2^(zoom − z), from 1 to S_MAX = 2^0.999.
   - A label is a box stored as an offset from its station's centre. The offset does not scale; the
     centre does. At scale s, the box is at `centre_z · s + offset`.
   - Capsule ends follow the same rule: they are pixel offsets (strands rule 14).
1. **When.** Names are drawn only at zoom ≥ 14. A zoom of 13.9 draws none. A zoom uses the placement
   of level `zoom_level(zoom)`, which is floor(zoom) clamped to 17.
2. **Text and box.**
   - The font is the system UI font (`.SystemUIFont`), regular, FONT = 11 px.
   - GPUI shapes each name once. PAD = 2 px.
   - The box is `shaped width + 2·PAD` wide and `FONT·1.25 + 2·PAD` high (17.75 px).
   - Placement uses the box, padding included.
3. **Display name.** Start from the station's TfL name.
   - Drop a trailing `-Underground`.
   - If the name ends in `)` and contains ` (`, drop the bracketed part when it only names a line.
     That means it ends in ` Line`, or is one of Bakerloo, Central, Circle, District, Jubilee,
     Northern, Piccadilly, Victoria, Metropolitan, H&C, Dist&Picc, Line.
   - Real qualifiers stay: "Kensington (Olympia)".
   - Six names change on today's data: Edgware Road ×2, Hammersmith ×2, Paddington (H&C
     Line)-Underground, Shepherd's Bush (Central).
   - M12a: the stored name has already lost " Underground Station" or " Rail Station" (M12b: or
     " DLR Station"). "(London)"
     goes too ("Stratford (London)" → "Stratford"); "London " goes only from Euston, Liverpool
     Street and Paddington (the termini that occur; "London Bridge" stays); "Shepherds Bush" is
     spelled "Shepherd's Bush" and "New Cross ELL" "New Cross". "(Olympia)", "(Berks)" and
     "(for ExCel)" stay.
4. **Importance.** Counted over the station's whole interchange complex (M12a: every station
   with the same `Station::hub`; a station with no hub counts alone), so all of a complex's
   stations score the same:
   - 10 for each line stopping anywhere in it;
   - +10 if the station has 2 or more lines (an interchange);
   - +6 for a rail hub: Paddington, Marylebone, Euston, King's Cross St. Pancras, Liverpool Street,
     London Bridge, Waterloo, Victoria, Charing Cross, Cannon Street, Stratford;
   - +4 for a junction: some line has 3 or more distinct neighbours here;
   - +3 for a terminus: some line has exactly 1 neighbour here.

   `order_key` = (−importance, display name, station id). Sort ascending; the first is placed
   first. Names compare as Rust `String`s.
5. **One name per complex, then per same name.**
   - M12a: an interchange complex (stations with the same `Station::hub`) gets one name, on the
     station that is most important on its own (rule 4 for that station alone); on a tie, the
     one whose first line comes first in `Line` order, so the Tube before the Elizabeth line and
     the Overground; then by display name and id. Tube Liverpool Street, Paddington and Canary
     Wharf name their complexes; at Stratford the rail station (a junction and a terminus on its
     own) does.
   - Among the rest, stations that share a display name and are less than DUP_M = 500 m apart get
     one name, at every level. The name goes on the most important; on a tie, on the one whose
     first line comes first in `Line` order, as in a complex; then by id. This now only matters
     where there is no hub: 940GZZLUERB (Edgware Road, Bakerloo) and 910GBTHNLGR (the Weaver's
     Bethnal Green, 463 m from the Central's, which keeps the name) go unnamed.
   - With every line shown, 31 of the 411 stations go unnamed; with only the Tube, 940GZZLUERB,
     940GZZLUHSD (Hammersmith, District/Piccadilly) and 940GZZLUPAH (Paddington, Circle/H&C), as
     before M12a. Unnamed stations' capsules still block other names.
   - Both are worked out only among stations that have a capsule at the level: when the named
     station's lines are all hidden, another station is named (Bakerloo only: "Edgware Road" on
     940GZZLUERB).
6. **Capsule axis.** Each station has a unit axis n: the main corridor's normal from strands rule 14,
   the same one its capsule runs along. A dot has an axis too.
   - Sector k in 0..7 means the angle 45k° counter-clockwise from east, with y up: 0 E, 1 NE, 2 N,
     3 NW, 4 W, 5 SW, 6 S, 7 SE.
   - kn = sector(n), rounded to the nearest 45°. The sign of n does not matter (rule 9).
7. **Candidates.** Constants: R = 3.25 (capsule outer radius), GAP = 1.5, q = (R + GAP)/√2. d0 and d1
   are the capsule ends as offsets; they are equal for a dot. w × h is the box. For each sector k:
   - **E:** x0 = max(d.x) + R + GAP. Centre the box vertically on the end with the larger x. If the
     two ends' x differ by less than 1 px, use their midpoint. **W** is the mirror: x1 = min(d.x) − R
     − GAP, on the end with the smaller x.
   - **N:** y1 = min(d.y) − R − GAP. Centre the box horizontally on the end with the smaller y. If
     the ends' y differ by less than 1 px, use the midpoint. **S** is the mirror.
   - **Corners:** take the end P that maximises dot(P, dir_k). On a tie, take d0. The box's inner
     corner is at P + (±q, ±q), and the box extends away from P.
   - **Push.** Try each sector with push 0, 2 and 4 px, in that order: along the axis for E, W, N
     and S, and by push/√2 on both axes for corners. Stop at the first push that passes rule 8 and
     has zero ink.
8. **Hard test: other capsules** (exact over [1, S_MAX]).
   - Put an oriented box round each other capsule. Its centre is the midpoint of the ends. Its axis
     is u = unit(d1 − d0), or (1, 0) for a dot. Half-sizes: |d1 − d0|/2 + R + CLEAR and R + CLEAR,
     with CLEAR = 0.5.
   - Test the axes x, y, u and v = (−u.y, u.x). On axis m, the gap is a + b·s, where
     b = m·(c_station − c_other) and a = m·(box centre offset − capsule box centre offset).
   - They overlap on m when |a + b·s| < m-half(label) + m-half(capsule box) − 1e-6. Intersect the
     four s-intervals with [1, S_MAX]. If the result is not empty, reject the candidate.
   - The test is conservative at the capsule box's corners, by at most 1.55 px.
9. **Cost of a candidate.** Add:
   - **Direction:** DIR_PEN[steps] with DIR_PEN = [0, 8, 30]. steps is the sector distance from k
     to the nearer of kn and kn + 4, so it is 0, 1 or 2.
   - **Ink:** strand centreline length inside the box grown by 2.5 px, averaged over
     s ∈ {1, √2, S_MAX}. Strands of lines that do not serve the station count ×1.5.
   - **Near capsules (s = 1):** for each other capsule at distance d from the box (segment distance
     − R): + 3·(8 − d) if d < 8, and + 25 more if d < GAP + push + 0.5.
   - **Ambiguity:** + 100 if, at s = 1 or s = S_MAX, the box centre is nearer another capsule's
     segment than its own.
   - **Push:** + 1·push.
   - **Hold:** + HOLD = 6 if the station was named at z + 1 in a different (sector, push).

   Round each cost to 6 decimals. Sort the candidates by (cost, k, push).
10. **Consistency** (3 sweeps over stations in `order_key`).
    - Each station has a preferred candidate, at first the cheapest.
    - Among candidates with cost ≤ cheapest + 4, pick the one that maximises agree. agree is the
      sum, over neighbours b along visible lines sorted by id, of side(a→b, this box) × side(a→b, b's preferred
      box).
    - side is the sign of cross(b − a, box centre − that box's station). It is 0 when the cross
      product is tiny.
    - Ties go to lower cost, then lower index.
11. **Hard test: labels** (exact over [1, S_MAX]).
    - Per axis, the two conditions start₁(s) < end₂(s) − 1e-6 and start₂(s) < end₁(s) − 1e-6 are
      each linear in s.
    - Their intersection with [1, S_MAX] is one interval. If it is not empty, the labels collide.
    - Labels that only touch do not collide.
    - Checking only s = 1, or both ends of the level, is not enough: two labels in the opposite
      order to their stations can be clear at both ends and meet in between.
12. **Greedy.** Go through stations in `order_key`. Try the preferred candidate, then the rest in
    sorted order. Take the first that collides with no placed label. If none fits, the station has
    no name at this level.
13. **Repair.**
    - For each station that got no name, in `order_key`, walk its candidates in order.
    - When exactly one placed label blocks a candidate, try moving that label to one of its own
      other candidates, in order. The new spot must be free of the new box and of every other label.
    - If a move works, place both and stop. Today this keeps Warren Street named at zoom 14.
14. **Levels and monotonicity.**
    - Place level 17 first over every station, then 16, 15 and 14.
    - Level z may only name stations that z + 1 named. So a name never disappears when you zoom in.
    - Each level is placed once, at s = 1, with the hard tests exact over the whole level (rules 8
      and 11).
    - Placement never reads the viewport, so panning cannot change it. Fractional zoom only moves
      the station centres.
    - Place again only when label sizes or visible lines change.
15. **Pruning.** Centres only move apart as s grows.
    - Let E be the largest distance from a station centre to any edge of its candidate boxes.
    - Two stations whose centres at s = 1 differ by more than E_a + E_b on x or on y can never
      collide.
    - Work E out from the widest shaped label, not as a constant, so larger fonts stay safe.
16. **Drawing.**
    - Names go above trains, in a cached view of their own, so animation frames do not repaint
      them.
    - Shape each name once, with the text colour baked in. Shape again only on a light or dark
      change.
    - Placing takes about 200 ms in a debug build and 20 ms in release. It runs on a background
      thread, and no names are drawn until it is done.
    - For each placed label: screen box = `viewport.to_screen(station) + offset`.
    - Fill the box with the map background at 85 % opacity, corner radius 2. Then paint the text at
      (x0 + PAD, y0 + PAD), with line height FONT·1.25.
    - Skip labels whose box lies outside the canvas. A label at the edge is clipped, not moved.

### Hover details
Hit-tested by `tube_core::hit`, shown by the app's hover module and overlay (M9).

1. **What shows.**
   - A train: its line (name and colour swatch), its destination, and its next stop with the time
     to it: "Next: Oxford Circus · 2 min".
   - A station: its display name (station names rule 3) and the visible lines that stop anywhere
     in its interchange complex (M12a: the Tube's Paddington lists the Elizabeth line too), each
     with a swatch, in line order. An Overground swatch is hollow.
   - A train's line reads as a title: "Victoria line", "Elizabeth line" (not "Elizabeth line
     line").
   - The destination is a display name too: "Hammersmith (H&C Line)" shows as "Hammersmith".
     TfL's placeholders ("Check Front of Train", "Out Of Service", "Circle Line") are not
     destinations: that row is left out.
2. **Hit rule.** Screen px, the cursor in map pixels.
   - A train hits within TRAIN_HIT_PX = 8 px of its centre.
   - A station hits within STATION_HIT_PX = 6 px of its capsule's centre segment, the segment
     between the two ends `Geometry::capsule` gives. A dot has equal ends, so it is a point.
   - Distance to a segment is to its nearest point: an end when the cursor lies beyond it.
   - A hitting train wins over any station. Otherwise the hitting station wins. Nothing farther
     counts.
   - Among several trains, or several stations, the nearest wins. Equal distances go to the first
     in input order, so the result is the same every time.
   - A distance on the limit counts as a hit.
3. **Next stop.** The first stop in the train's timeline whose arrival is not before now. A stop
   due exactly now is still next. If every stop has passed (stale data), it is the last stop.
4. **Time to it.** Worked out from the predicted arrival and the current time, so it stays right
   between polls.
   - Under 30 s, or negative (late or stale data): "due".
   - Otherwise whole minutes, rounded to nearest, halves up, at least 1: 30–89 s is "1 min",
     90–149 s is "2 min".
   - Rounding, not flooring: the shown time is then within 30 s of the prediction either way, the
     step TfL's data moves in. "1 min" follows "due" with no gap.
5. **When it checks.**
   - On every mouse move.
   - On every frame the map renders (trains moved, or a pan or zoom). Trains move under a still
     cursor, so the hit can change without a mouse move.
   - On animation ticks that render nothing, so a countdown under a still cursor still changes.
   - The view redraws only when the tooltip's content changes, or when a shown tooltip has to
     follow the cursor.
6. **Cost per frame.**
   - Train positions are worked out once per frame, in `render`. The same points are painted and
     hit-tested.
   - Station capsules on screen are cached until the viewport changes.
   - A check is one pass over the trains and one over the stations. It allocates only the
     tooltip's text, and only when something is hit.
7. **When it hides.**
   - Over the followed train and over the follow card (M13).
   - While the left button is down on the map (a drag may pan). It comes back on button up.
     A double-click's second press, and a scroll or pinch with the button held, count too.
   - When the pointer leaves the window, or a drag is released outside it.
   - Over the status bar, which covers the map beneath it.
   - Over the line panel (M10). A drag that crosses it pans again from where it comes back onto
     the map, so the map doesn't jump. A press made on the panel never pans the map, even when it
     is dragged onto it, and no tooltip shows until its button is up.
8. **Placement.**
   - `deferred(anchored().attach(cursor box, BottomRight).anchor(TopLeft))`, built in window
     coordinates. The cursor box covers the macOS arrow, so the tooltip never hides what it
     describes.
   - It sits below and right of the pointer. Near a window edge it moves to the other side of the
     box, and then snaps inside the window. It never clips.
9. **Style.** Theme colours for background, border and text (light and dark). Extra-small text,
   padding, rounded corners, a 1 px border and a medium shadow. The first line is semibold.

### Line panel
Lists the lines, their live status and a show/hide toggle (M10).

1. **Layout.** A fixed-width column (240 px) on the right of the map. `l` shows or hides it. The map
   is the window less the panel: the first fit, a reset and hover all use the map's bounds.
2. **Rows.** One per line, in `Line` order: colour swatch, name, worst status, and a box that is
   filled when the line is shown. A hidden line's row is dimmed. Clicking a row toggles its line.
   Hovering a row shows TfL's reasons, if any, in a tooltip. M12a: a small muted header starts
   each mode's rows (Underground, DLR, Elizabeth line, Overground); an Overground swatch is a square
   ring of its colour (3 px of a 10 px square) instead of a filled square. The 19 rows and 4
   headers scroll in a short window.
3. **Status.** Polled every 120 s (with arrivals every 30 s, 2.5 requests a minute). Every entry
   counts, whatever `isNow` says: TfL can mark a closure in force as not now. A line takes its worst
   entry by badness, highest first; ties keep the first. Its reasons are all its entries' reasons,
   trimmed, blanks and repeats dropped. A line TfL leaves out shows "Unknown"; ids of lines not on
   the map (such as the tram) are ignored. M12b asks for the four modes on the map in one request:
   `/Line/Mode/tube,dlr,elizabeth-line,overground/Status`.

   | Badness | Codes |
   |---|---|
   | 100 | 1 Closed, 16 Not Running, 20 Service Closed |
   | 90 | 2 Suspended |
   | 80 | 4 Planned Closure |
   | 75 | 3 Part Suspended |
   | 70 | 5 Part Closure, 11 Part Closed |
   | 60 | 6 Severe Delays |
   | 50 | 8 Bus Service, 15 Diverted |
   | 40 | 7 Reduced Service |
   | 30 | 9 Minor Delays, 17 Issues Reported |
   | 25 | any other code |
   | 20 | 0 Special Service, 12 Exit Only, 14 Change of frequency |
   | 10 | 13 No Step Free Access, 19 Information |
   | 0 | 10 Good Service, 18 No Issues |
4. **Freshness.** The header says when the statuses arrived ("Status 14:05"). A failed poll keeps
   the last good statuses; after 240 s with no good poll it says "Stale · 14:05". Before the first
   good poll it says "Status unavailable" if a poll failed.
5. **Toggling.** The row changes at once. The strands are rebuilt for the new set of lines off the
   UI thread, then the map, names and hover all switch to the result. Only the newest rebuild is
   used. Trains and the status bar's train count follow the lines actually drawn.

### Interchanges and the Overground
Added in M12a with the Elizabeth line and the 6 Overground lines.

1. **Stations.** One network station per NaPTAN id, so each mode keeps its own capsule (Paddington is
   four: two Tube, the Elizabeth line's and the main line's). Exceptions, where two ids name the
   same platforms: the Lioness's stations from Queen's Park to Harrow & Wealdstone are the
   Bakerloo's, the Mildmay's Gunnersbury, Kew Gardens and Richmond are the District's, and Clapham
   Junction's two Mildmay ids are one (`Network::same_station`). Each station keeps TfL's
   `topMostParentId` as `hub` when it starts with `HUB`; 25 complexes join two or more stations
   (30 with the DLR, M12b).
2. **Arrival ids.** `Network::resolve(line, id)` finds the station a prediction means: the id if the
   line stops there, else the station it was merged into, else its alias (`910GWCHAPEL` →
   `910GWCHAPXR` for the Elizabeth line only; the Windrush does stop at `910GWCHAPEL`). TfL also
   lists each Elizabeth line core train at Paddington and Liverpool Street a second time under the
   main-line id (`910GPADTON`, `910GLIVST`), platform A or B, same ETA; those records count at the
   core station (`910GPADTLL`, `910GLIVSTLL`, `Network::core_platform`). When placing by time and
   the next stop after S1 isn't adjacent to it (a train running fast past stations), the train
   comes into S1 from the neighbour farthest from that stop.
3. **Rail horizon.** For the DLR (M12b), the Elizabeth line and the Overground only: drop predictions more than
   RAIL_HORIZON_S = 1800 s ahead before grouping, then end each train's timeline at the first gap
   longer than TRIP_GAP_S = 900 s between consecutive stops (a gap of exactly 900 s is kept). Rail
   predictions reach 2 hours ahead and list a vehicle's next trip under the same id; the Tube's
   never go past 30 minutes. They have no location, so placing uses arrival times alone (Placing
   a train, rule 2). The Tube's rules don't change.
4. **Hollow lines.** An Overground line is stroked at full width (3 px) in its colour, then at 45 %
   of that width down the middle in the hollow fill, leaving two rails of about 0.8 px. The fill
   is the window background without street tiles, and over the tiles near-white (`#FCFCFC`) in
   light mode or near-black (`#141517`) in dark mode, so it doesn't read as a street. Hollow lines
   are painted before the solid ones: a solid line crossing an Overground line stays whole. Side
   by side strands work unchanged: each strand gets its own middle.
5. **Connectors.** Stations of one complex that have a capsule are joined by the shortest set of
   straight links between their capsule centres (a minimum spanning tree, `hubs::hub_links`; ties
   to the lower index). They're stroked like a thin capsule, dark 4 px then white 1.5 px, with the
   capsules' strokes: all dark outlines first, then all white fills, so a connector's white runs
   into the capsules it joins. A complex with one visible station draws none. Connectors are not
   hit-tested.
6. **Names and hover.** One name per complex (station names rule 5), importance over the whole
   complex (rule 4), and a station's tooltip lists the complex's visible lines (hover rule 1).

### DLR trains
Added in M12b. DLR predictions name no train and no place, and their ids name stations, so the
trains are rebuilt from the arrival times (`trains::dlr`), one destination at a time:

1. **Route.** Predictions beyond RAIL_HORIZON_S are dropped first. The way trains run towards the
   destination is found by searching back from it along the stretches trains run
   (`DLR_ONE_WAY`: Westferry → Canary Wharf and West India Quay → Westferry only) and the ways
   through junctions they take (`DLR_NO_THROUGH`: the 25 turns no TfL route sequence makes either
   way round, such as Poplar → Westferry → Canary Wharf). Each station goes on to one next station
   on its shortest way there; no DLR station has two shortest ways to any destination. So the route
   branches out from the destination like a tree, and where branches meet (Canning Town towards
   Woolwich Arsenal, Canary Wharf towards Lewisham, Westferry towards Bank) a station has two
   stations before it. Predictions at stations with no service to the destination are left out.
2. **Predictions.** A station's predictions are kept soonest first. TfL lists some trains once per
   platform a second or two apart (Canary Wharf towards Lewisham), so a prediction less than
   MIN_LEG_S = 30 s after the one before it at that station, for that destination, is dropped.
3. **Timelines.** Stations are taken furthest from the destination first, and each one's
   predictions are joined to the trains coming in from the stations before it. Trains don't
   overtake, so on one stretch the order of arrival times is the order of the trains.
   - With one station before it (or none), each train coming in, soonest first, takes the soonest
     prediction left that is due at least MIN_LEG_S after its last stop, and at most MAX_LEG_S =
     300 s after it (a longer gap is another train). The soonest prediction is a train of its own
     when it is due less than MIN_LEG_S after the soonest prediction at the station before: a
     train due there needs longer to get here. (The user's rule was "sooner than"; the 30 s allows
     for times that come in whole minutes.) A station with no prediction before it starts a train
     too.
   - Where two branches meet, times alone can't say which branch a prediction's train comes
     from. Each train coming in takes the prediction nearest TYPICAL_LEG_S = 120 s after its last
     stop (still 30 s to 300 s after it), best fits first, keeping each branch's trains in order.
     A prediction left over is a train of its own between the junction and a station before it
     when it is due less than TYPICAL_LEG_S after the soonest prediction at that station, one per
     branch; a station before with no prediction gives one only if the junction's soonest
     prediction is left over.
4. **Ids.** A train is `dlr:<destination id>:<first stop id>`, with `:2` after it for a second train
   starting at the same station (where branches meet), unique within a poll only. Its
   `prediction_ids` are made-up keys `dlr:<destination>:<station>:<n>`, two per stop, where `n` is
   the arrival time in 60 s windows and the next window. The same train in the next poll, due at
   a station less than 60 s earlier or later, shares a key, so it glides on (Grouping rule 6);
   trains to one destination are minutes apart, so another train never does.
5. **Placing.** As for the rail lines: by arrival times alone, on the stretch into the first stop.
6. **Unknown destinations.** Predictions whose destination isn't a DLR station make one train per
   destination, as before M12b.

On the 09:57 capture of 2026-12-22 this gives 44 trains. (The design's prototype found 33: it took a
station's neighbours on both sides as the stations before it, which hides trains.) Between two
polls 30 s apart, 40 of 44 trains were found again, all to the same destination and further on.

### Following a train
Added in M13. The logic is `tube_core::follow`; clicks and drawing are in the app.

1. **Click.** A left press and release on the map with the pointer never more than
   CLICK_SLOP_PX = 4 px from the press. It acts on release. Until the slop is passed the press
   doesn't pan; the move that passes it pans by the whole way from the press, so the map is under
   the pointer again and no distance is lost or counted twice. A press that starts on the panel, a
   status bar control or the follow card is never a map click, nor is one released off the map.
2. **What it does.** What was clicked comes from the hover hit rule, at the point of release.
   - A train: follow it, in place of any other. The train already followed stays followed.
   - A station: nothing yet (M14), and following goes on. The status bar: nothing.
   - Empty map: stop following.
   - Only the first press of a quick run at one spot counts as a click. A double-click zooms on its
     second press; by then a train clicked first is already on its way to the middle, so the
     second release must not ask what is under the pointer again. Double-clicking a train
     therefore follows it and zooms; double-clicking empty map stops following and zooms. A run that
     starts on the follow card never zooms the map. One that starts on the map and goes on over the
     card, because its first click showed the card there, still zooms, and doesn't press the
     card's button.
   - A press that brings the window to the front can drag the map but is no click. If it starts a
     double-click, the second press does the click and zooms.
3. **Camera.** On each animation step (33 ms) the map moves so the train is in the middle; zoom
   doesn't change.
   - At the start, and after a jump (over CHASE_JUMP_PX = 16 px in one step), the distance left
     shrinks to nothing over CHASE_EASE_S = 0.4 s, cubic ease-out. After that it's locked.
   - The map moves only once it's at least 1 px off on either axis, and then by whole pixels on
     both. The train may sit up to 1 px off the middle; the cached layers redraw only on real moves.
   - One step counts for at most 0.1 s, so a stall can't finish the ease in one leap.
   - Moves happen in the animation tick, never in `render`: GPUI doesn't schedule a redraw for a
     notify made while drawing.
4. **What keeps it, what stops it.**
   - Wheel, pinch, `+`/`-` and double-click zoom around the train (the middle of the map if its
     place isn't known) and keep following. Resizing, `l` and `m` keep it too.
   - A drag past the slop, a trackpad scroll, `0`, Esc, the card's button and hiding the train's
     line stop it. A trackpad scroll by nothing doesn't: macOS sends those when fingers touch the
     trackpad.
5. **Polls.** After each successful poll the train is carried to the new list by the pairs
   `match_trains` made. Without a pair, it's looked for among the new trains that continue no other.
   Missing, it keeps its last known details, the map stays where it is, and the next polls look
   again; after FOLLOW_MAX_MISSES = 3 polls in a row without it, following stops. Found again, the
   map eases to it. Failed polls change nothing. A train that can't be placed holds the map too.
6. **Look.** The followed dot is painted after the other trains, with a ring around it: dark with
   light edges in light mode, light with dark edges in dark mode, so it reads on any line or tile.
   A card at the top left of the map (260 × 72 px) has the line and its swatch, "To …",
   "Next: … · 2 min" and a "×" button; while the train is missing its last row says "Waiting for
   an update". The pointer is a pointing hand over any train, the followed one too.
7. **Idle and hidden.** The card's countdown is checked on ticks that draw nothing else, like the
   tooltip's. With the window hidden nothing moves; on return the map eases to the train.

### Street tiles
OpenStreetMap's standard tiles under the lines (M11), within OSM's tile usage policy.

1. **Source.** `https://tile.openstreetmap.org/{z}/{x}/{y}.png`, kept in one constant
   (`tiles::TILE_URL`). The User-Agent is exactly `tfl-gpui/0.1`: a distinct, stable app name and
   version, with no contact address (the policy makes one optional). No Referer and no
   `Cache-Control` or `Pragma` request headers. One long-lived HTTP agent with a 10 s timeout.
2. **Which tiles.** Tile zoom is the whole part of the map zoom; tiles are drawn at
   `2^(zoom − tile zoom)`, so about 20 cover a 1200 × 800 map. Only the tiles that cover the map
   (the window less the panel) are wanted, nearest the centre first. Tiles under the status bar
   count as in view. No look-ahead, no other zoom levels. Each tile edge is rounded to a whole
   pixel on its own, so no seams show.
3. **Fetching.** At most 4 tile jobs at once. When the view moves, wanted tiles not yet started are
   dropped; a started job always finishes, so 4 is the true limit. A failed tile waits 30 s before
   it's tried again, doubling to 10 minutes; a success resets it. A 429, a 5xx or no answer at
   all also pauses every request to the server: 30 s, doubling with each pause in a row up to
   10 minutes, or the `Retry-After` if longer (up to 1 hour). Busy answers during one pause count
   once; tiles still come from disk meanwhile. A 403 or 418 means OSM has blocked the app: no
   more requests that session (tiles still come from disk), and an error is logged. A failed
   tile is retried only when the view next changes or another job ends. A view panned wholly off
   the world (past ±180°) wants no tiles.
4. **Freshness.** On each response, `expires_at` is worked out once: `max-age` less `Age` (never
   below 0; `no-cache`/`no-store` count as 0); else `Expires` moved onto the local clock as
   `now + (Expires − Date)` (or `Expires` as is with no `Date`; unreadable means expired); else 7
   days. A short expiry is never raised (OSM sends about 27 hours). A stale tile is drawn at once,
   then checked with `If-None-Match` (and `If-Modified-Since` if a `Last-Modified` was stored; OSM
   sends none). A 304 keeps the PNG and refreshes the metadata, keeping the old ETag if the 304
   leaves it out.
5. **Disk cache.** `~/Library/Caches/tfl-gpui/tiles/{z}/{x}/{y}.tile`: one file per tile, a short
   header, the metadata as JSON, then the PNG. Written to a unique temporary name and renamed, so
   no half-written entry is ever read. An entry that can't be read or decoded is deleted and
   fetched again. Once at start-up, off the UI thread, entries expired more than 30 days ago are
   deleted, then the least recently fetched until the cache is under 200 MB. Without `HOME`, tiles
   are kept in memory only.
6. **Memory.** Decoding (`Image::from_bytes(…).to_image_data(…)`) runs on a background thread, never
   through GPUI's asset cache, which doesn't evict. Up to 128 decoded tiles in an LRU; the tiles in
   view and the ancestors drawn for them are never evicted. An evicted tile is freed with
   `drop_image`.
7. **Placeholders.** A tile not yet in memory is drawn as the matching part of the nearest
   ancestor that is, blown up, up to 7 levels up. Ancestors are never fetched for this. With none,
   the background shows. Offline, cached tiles (stale or not) and ancestors are drawn, with no
   message.
8. **Drawing.** A cached view of its own, below the network, redrawn only on a view change, a tile
   arriving, the map toggle, light or dark mode, or a resize. Clipped to the map. In dark mode a
   layer of the dark background at 55% opacity goes over the tiles so the light halos, train
   outlines and labels keep their contrast; light mode shows the tiles as they are.
9. **Toggle and credit.** The map is on at start and the choice isn't remembered. `m` or the
   status bar's "Map: on / off" switch toggles it. Turning it off stops new loads, lets running jobs
   finish and discards what they bring, and draws no tiles. The OSM credit reads
   "© OpenStreetMap contributors" with the map on and "Track © OpenStreetMap contributors" with it
   off. It never truncates, and clicking it opens https://www.openstreetmap.org/copyright. A press
   on the switch or the credit doesn't reach the map, so it never starts a drag or a double-click
   zoom.

## Milestones

Each milestone runs, shows something new and teaches one GPUI idea. Steps, tests and reading lists are
in the plan.

| # | Milestone | You'll see | GPUI idea |
|---|---|---|---|
| M0 | Toolchain and a first window | a window titled "Tube" | app, window, entity, `Render` |
| M1 | The network as data | `data/network.json` from TfL | — (serde, errors, fixtures) |
| M2 | Draw the network | the 11 lines and stations, fitted to the window | `canvas`, paths, quads |
| M3 | Pan and zoom | drag, scroll, pinch, keys | input events, pointer capture, actions |
| M4 | Live data and first trains | a dot per train, updated every 30 s | `spawn`, background work, timers |
| M5 | Smooth motion | trains glide; idle CPU when hidden | animation, cached views, profiling |
| M6 | Real track curves | lines and trains following the real track | path cost, per-zoom simplification |
| M7 | Side-by-side lines | shared track drawn as parallel strands | stroke joins and caps |
| M8 | Station names | names from zoom 14, never overlapping | the text system |
| M9 | Hover details | tooltips for trains and stations | hit-testing, `deferred` + `anchored` |
| M10 | Line panel and status | show/hide lines, live status | layout, stateful elements, lists |
| M11 | Street-map tiles | OSM tiles under the lines | images, caching, fetch queues |
| M12a | More lines | the Elizabeth line and the Overground, hollow; joined interchanges | extending a model; drawing styles |
| M12b | The DLR | the DLR, its trains rebuilt from arrival times | — (a model without train ids) |
| M13 | Follow a train | click a train and the map stays with it | clicks vs drags, moving a view from a timer |

## What success looks like

Run the app for ~10 minutes at a busy time and compare a few trains with TfL's own station arrival
boards — a dot reaches a station about when the board says "due". Zoomed into Embankment, Circle and
District run side by side along the real curve of the track, each train on its own strand. CPU stays
low while animating and near zero when minimised; at most 3 TfL requests a minute and no tile requests
outside the viewport.

## Left to the builder

- Visual details: line widths, dot and capsule sizes, fonts, label offsets, tooltip layout, colours of
  the status bar and panel.
- Tunable constants: the "Approaching" progress, station dwell time, easing duration, frame rate
  (~30 fps), strand spacing, the global line order.
- Wording of status messages and tooltips; key bindings beyond `+` / `−` / `0` (M10 adds `l`,
  M11 adds `m`, M13 adds Esc).
- `jiff` or `chrono`; the `lru` crate or a hand-rolled LRU.
- Names of types and functions — the plan suggests some so milestones can refer to each other.

Not left open: all code follows the Microsoft Pragmatic Rust Guidelines. The plan's "Rust
guidelines" section lists the ones this project leans on and the checks run before every commit.
