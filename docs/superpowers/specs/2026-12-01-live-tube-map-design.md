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
| Lines | The 11 Tube lines for v1 | proposal |
| Layout | Geographic only | proposal |
| Repo shape | Cargo workspace: `tube_core` (no GPUI) + `tube_map` (the GPUI app) | proposal |
| Station/track data | Generated once into a committed `data/network.json` | proposal |
| HTTP | Blocking `ureq` run on GPUI's background executor (GPUI isn't tokio) | proposal |
| Train grouping | By id + destination + location, not id alone (see "Grouping") | Claude, after review |

## Goals, non-goals, anti-goals

**Goals**
- A macOS app showing the 11 Tube lines on a real map: line colours, stations, and trains that glide
  along the real track, refreshed from TfL every 30 s.
- Real track curves; shared track drawn side by side; station names when zoomed in; pan and zoom
  (drag, scroll, trackpad pinch, keys); hover tooltips; a line panel with live status; an OSM
  street-map toggle.
- Every milestone runs, shows something new, and teaches one GPUI idea; pure logic is plain, tested Rust.

**Non-goals (v1)**
- Linux/Windows builds, packaging, code signing, distribution, a per-user API-key flow.
- DLR, Elizabeth line, Overground (same APIs, different ids — a natural v2).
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
- Images: `Image::from_bytes(ImageFormat::Png, bytes)`; in a canvas, `use_render_image` +
  `window.paint_image`. Automatic image-memory eviction was reported landing on main around 2026-12-01
  (PR #67659); with an older pin, call `window.drop_image` when evicting a tile.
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
- Status: `GET /Line/Mode/tube/Status` → `lineStatuses[].statusSeverity` (10 = Good Service; show the
  lowest).
- `currentLocation`: "Between X and Y" 34% · "At X Platform N" 32% · "Approaching X" 10% · "Left X" 8% ·
  "At X" 8% · "At Platform" 4% · sidings 2% · "Departed X" 1% · rare others or blank.
- Station names in that text match `stationName` minus " Underground Station" 92% of the time → a
  normaliser plus an alias table.
- `vehicleId` isn't unique: lines share ids, and on the sub-surface lines (Circle, District, H&C,
  Metropolitan) one id can cover several trains ("000", "010") and one train can be listed under two lines.
- Credit: "Powered by TfL Open Data" plus Ordnance Survey / Geomni lines — confirm the exact wording on
  TfL's transport-data terms page.
- Colours aren't in the API. TfL line-diagram values (via TfL's forum — verify): Bakerloo `#B26313` ·
  Central `#DC241F` · Circle `#FFD329` · District `#007D32` · H&C `#F4A9BE` · Jubilee `#A1A5A7` ·
  Metropolitan `#9B0058` · Northern `#000000` · Piccadilly `#0019A8` · Victoria `#0098D8` ·
  Waterloo & City `#93CEBA`.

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
from TfL's (Central `#e42313` vs `#DC241F`) — keep TfL's.

**OSM tiles** — `https://tile.openstreetmap.org/{z}/{x}/{y}.png`. Desktop apps are allowed with a
distinct, stable User-Agent (app name and version, plus a contact of the builder's choosing); honour
cache headers (keep at least 7 days if there are none); fetch only visible tiles; keep
"© OpenStreetMap contributors" visible.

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
│  │  ├─ src/line.rs          # enum Line: TfL ids, OSM refs, colours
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
│  │  ├─ src/strands.rs       # side-by-side offsets for shared track
│  │  ├─ src/labels.rs        # station-name placement
│  │  ├─ src/hit.rs           # nearest train / station under the cursor
│  │  ├─ src/status.rs        # worst status per line
│  │  ├─ src/tiles.rs         # tile disk cache + HTTP freshness rules
│  │  ├─ src/bin/build_network.rs
│  │  └─ tests/fixtures/      # real TfL and Overpass JSON captured once
│  └─ tube_map/               # the GPUI app
│     └─ src/  main · map_view · network_layer · trains_layer · tile_layer · overlay · panel · live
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

Layers, bottom to top: tiles · line strands · station capsules · trains · station names (zoom ≥ 14) ·
tooltip · status bar (last update, map toggle, credits) · side panel.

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
   `lineId` on most of its records.
6. Match trains between polls by shared prediction `id`s (stable across refreshes), not by `vehicleId`.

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
3. Map each relation's stops to the nearest station of the same line within 400 m. Prefer relations
   that stop at the edge's two stations one after the other; only if none does, use every relation
   of the line and report it. (Without this, Camden Town–Euston ran via Mornington Crescent.)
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
1. Corridors: for every pair of adjacent stations, the set of *visible* lines running between them,
   drawn along one shared representative path so lines in a corridor stay parallel. Group lines into
   a corridor only where their curves really run together (within about 30 m, Hausdorff distance) —
   the same two stations can be joined by different tracks on different lines — and use the curve
   with the best match (served, closest snaps) as the representative.
2. Slots: order lines by one fixed global order; on a corridor carrying n lines, line i sits
   (i − (n−1)/2) × spacing to the left of the path's direction (spacing ≈ line width + 1 px).
3. Orientation: give each run of consecutive corridors carrying the same set of lines one direction, so
   a line keeps its side along the run. Lines may cross at junctions — accepted (non-goal).
4. Offsets are fixed pixel vectors: zoom scales the map uniformly, so where a line's two offset
   segments meet at a vertex (a miter) is the same pixel offset at every zoom. Compute once — and again
   when a line is toggled — then `screen = project(point) + offset`. Cap long miters on sharp turns.
5. Curves fold over themselves when zoomed out, so simplify each path per zoom level (Douglas–Peucker,
   ~1 px tolerance) before offsetting, and cache the result per zoom level.
6. Stations become capsules across their strands (a stroked segment with round caps); trains run on
   their own line's strand.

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
- Wording of status messages and tooltips; key bindings beyond `+` / `−` / `0`.
- `jiff` or `chrono`; the `lru` crate or a hand-rolled LRU.
- Names of types and functions — the plan suggests some so milestones can refer to each other.

Not left open: all code follows the Microsoft Pragmatic Rust Guidelines. The plan's "Rust
guidelines" section lists the ones this project leans on and the checks run before every commit.
