# Live London Tube Map Implementation Plan (learner edition)

> **For agentic workers:** do **not** implement this plan. The human builder writes all the code to
> learn GPUI and Rust. Your job is to explain, point at sources, unblock and review when asked.
> Steps use checkbox (`- [ ]`) syntax so the builder can track progress.

**Goal:** A macOS app, written in Rust with GPUI, that shows London Underground trains moving live
along the real track on a pannable, zoomable map.

**Architecture:** A Cargo workspace with two crates. `tube_core` is plain Rust (TfL and OSM data,
train placement, geometry, caches) with fast tests and no GPUI. `tube_map` is the GPUI app (views,
input, drawing, polling). Station and track data are built once by a CLI into a committed
`data/network.json`; the app polls TfL every 30 s and animates trains between polls.

**Tech Stack:** Rust ≥ 1.100 (edition 2024) · `gpui` + `gpui_platform` from Zed's git repo, pinned ·
`serde` / `serde_json` · `ureq` (blocking HTTP, gzip) · `jiff` (or `chrono`) — written `Timestamp`
below · `anyhow` (binaries only) · `tracing` · `mimalloc` (the app) · `lru` (optional) ·
`cargo-audit`.

**Code style:** [Microsoft Pragmatic Rust Guidelines](https://microsoft.github.io/rust-guidelines)
([source](https://github.com/microsoft/rust-guidelines)) — see "Rust guidelines" below.

**Spec:** [`docs/superpowers/specs/2026-12-01-live-tube-map-design.md`](../specs/2026-12-01-live-tube-map-design.md).
The rules this plan cites by name — "Grouping", "Placing a train", "Real track curves",
"Side-by-side strands" — are defined there.

## How to use this plan

Each task is one milestone: it runs, shows something new, and teaches one GPUI idea. Inside a task:
write the listed tests first (the tables give names and exact values), watch them fail, make them pass,
then check the app by eye and commit. **Interfaces** are suggested names that later tasks refer to —
rename freely, but keep them consistent. **Hints** say what to reach for, never the code. Paths under
**Read** are in Zed's repo at your pinned commit (`crates/gpui/…`). Before every commit, run the
"Definition of done" below. Ask Claude for a review at the end of each task; reviews check the code
against the Rust guidelines checklist too.

## Rust guidelines

All code follows Microsoft's
[Pragmatic Rust Guidelines](https://microsoft.github.io/rust-guidelines) (the
[checklist](https://microsoft.github.io/rust-guidelines/guidelines/checklist/) is the quick
reference). The ones this project leans on most:

| Guideline | What it means here |
|---|---|
| M-STATIC-VERIFICATION | the guideline's `[lints.rust]` and `[lints.clippy]` sets live in `[workspace.lints]` (M0); every crate has `lints.workspace = true`; `cargo-audit` checks dependencies |
| M-LINT-OVERRIDE-EXPECT | silence a lint with `#[expect(lint, reason = "…")]`, never a bare `#[allow]` |
| M-ERRORS-CANONICAL-STRUCTS | `tube_core` errors are situation-specific structs (`TflError`, `OsmError`, `ParseError`, `TileError`) holding a `Backtrace` and the upstream cause, with `is_…()` helpers — not one big enum |
| M-APP-ERROR | `anyhow` only in binaries (`build_network`, `tube_map`) |
| M-PUBLIC-DEBUG / M-PUBLIC-DISPLAY | every public type is `Debug`; types people read (`Line`, `StationId`, `LiveStatus`) are also `Display` |
| M-STRONG-TYPES | newtypes for ids and units (`StationId`, `LatLon`, `WorldPx`, `ScreenPx`) instead of bare `String`s and `f64` pairs |
| M-DOCUMENTED-MAGIC | every tuning number is a named, documented `const` — why this value, what changing it does, which outside system it relates to (list below) |
| M-PANIC-ON-BUG / M-PANIC-MESSAGE | bad input from TfL, OSM or the disk is an error; a broken invariant in your own code is a panic with a helpful message |
| M-LOG-STRUCTURED / M-LOG-NOT-PRINT | library code never prints; diagnostics go through `tracing` with message templates |
| M-CANONICAL-DOCS / M-MODULE-DOCS / M-FIRST-DOC-SENTENCE | every public item has a doc comment whose first sentence stands alone; every module has `//!` docs |
| M-REGULAR-FN | prefer free functions (`project`, `group_trains`) over associated functions, except constructors |
| M-MIMALLOC-APPS | `tube_map` sets `mimalloc` as its global allocator |
| M-LATEST-EDITION / M-MSRV | edition 2024; `rust-version = "1.100"` in `[workspace.package]` |
| M-INTEGRATION-TESTS | fixture-driven tests live under `crates/tube_core/tests/` |

**Named constants (M-DOCUMENTED-MAGIC):** arrivals poll interval (30 s, TfL's cache time) · status poll
interval (120 s) · stale threshold (90 s) · "Between" long-leg threshold and default (150 s / 180 s,
from traintimes) · "Left" assumed time since departure (30 s) · near-duplicate window (60 s) · snap
distance (300 m) · curve sanity ratio (1.6×) · zoom limits (10 / 17) · label zoom (14) · hit radii
(8 px train / 6 px station) · default tile freshness (7 days, OSM policy) · tile concurrency (4, OSM
policy) · tile memory LRU size (256) · metres per degree (111,320).

**Definition of done (every task):**
- [ ] `cargo fmt --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test -p tube_core`
- [ ] `cargo audit` (after any dependency change)
- [ ] new public items are `Debug` and documented; new numbers are named constants

## Global Constraints

- macOS on Apple Silicon only; Rust ≥ 1.100 stable; no full Xcode needed.
- `gpui` and `gpui_platform` from `https://github.com/zed-industries/zed`, both at the same pinned
  `rev`; `gpui_platform` features `font-kit` and `runtime_shaders` (`inspector` optional).
- Copy Zed's `async-task` entry from its root `[patch.crates-io]` (same commit) into the workspace root.
- `tube_core` never depends on GPUI.
- TfL: at most 3 requests a minute — arrivals every 30 s, status every 120 s; send
  `Accept-Encoding: gzip`; optional `TFL_APP_KEY` env var sent as `app_key`.
- Overpass is used only by `build_network`, never by the app.
- OSM tiles: `https://tile.openstreetmap.org/{z}/{x}/{y}.png`; a distinct, stable User-Agent (app name,
  version, your contact); honour cache headers (7 days when absent); visible tiles only; at most 4
  requests at once; no prefetching.
- Credits always visible: "Powered by TfL Open Data" plus TfL's Ordnance Survey / Geomni lines from M4;
  "© OpenStreetMap contributors" from M6 (track data) and with tiles (M11).
- Line colours: Bakerloo `#B26313` · Central `#DC241F` · Circle `#FFD329` · District `#007D32` ·
  Hammersmith & City `#F4A9BE` · Jubilee `#A1A5A7` · Metropolitan `#9B0058` · Northern `#000000` ·
  Piccadilly `#0019A8` · Victoria `#0098D8` · Waterloo & City `#93CEBA`.
- Never use the TfL roundel or the official Tube map design.
- Zoom range 10–17; station names only at zoom ≥ 14; "stale" after 90 s without fresh data.
- All code follows the Microsoft Pragmatic Rust Guidelines (see "Rust guidelines").

## Review Focus

Situations the spec implies but milestone tests wouldn't otherwise catch, most likely first. Each has
a test in the task that owns it.

1. **Predictions already expired on arrival** — TfL data is about a minute old when it lands, so some
   next-stop times are already past: the train should sit at that station, not vanish or jump back.
   → M4 `expired_prediction_sits_at_station`.
2. **No trains running** — night hours, a closed line: an empty response is a valid snapshot that
   shows "No trains running", not an error or "stale". → M4 `empty_snapshot_means_no_trains`.
3. **Fetch failures and first launch** — timeout, 429, 5xx, malformed JSON: keep the last snapshot;
   say "Waiting for data…" before the first one and "stale" after 90 s.
   → M4 `waiting_before_first_data`, `failure_keeps_last_snapshot`.
4. **Station names the alias table doesn't know** — the train still appears on the path into its next
   stop, placed by time alone. → M4 `unknown_name_falls_back_to_time`.
5. **Sleep and wake** — after an hour with the lid shut, no frantic catch-up: trains wait at the last
   station their old data reaches until fresh data arrives. → M5 `sleep_wake_waits_at_last_station`.

---

### Task M0: Toolchain and a first window

**You'll see:** a window titled "Tube" filled with one colour.
**Learn:** GPUI `Application`, `App`, `Window`, `Entity`, `Render`, `div()` styling · Rust workspaces,
git dependencies pinned by `rev`, features, `[patch]`.
**Read:** `crates/gpui/README.md` and its "Ownership and data flow" guide; `examples/hello_world.rs`,
`examples/window.rs`, `examples/ownership_post.rs`.

**Files:**
- Create: `Cargo.toml`, `crates/tube_map/Cargo.toml`, `crates/tube_map/src/main.rs`
- Modify: `.gitignore` (add `/target`)

**Interfaces:**
- Produces: `MapView` — the root view (`impl Render`), grown by every later task.

- [ ] **Step 1: Pin GPUI.** Find today's Zed commit with
  `git ls-remote https://github.com/zed-industries/zed refs/heads/main` (it was `9393b686a183…` on
  2026-12-01). In the root `Cargo.toml`: `[workspace]` with `members = ["crates/*"]` and
  `resolver = "3"`; `[workspace.dependencies]` with `gpui` and `gpui_platform` as git dependencies on
  that `rev` and the features from Global Constraints; `[patch.crates-io]` with the `async-task` line.
- [ ] **Step 2: Write `crates/tube_map/src/main.rs`.** Hint: start with
  `gpui_platform::application().run(…)`; give the window a titlebar title of "Tube" through
  `WindowOptions`; the root view `MapView` renders a full-size `div()` with a background colour.
- [ ] **Step 3: Run it.** Run: `CARGO_NET_GIT_FETCH_WITH_CLI=true cargo run -p tube_map`
  Expected: the first build downloads Zed's repo (slow, once), then a window titled "Tube" opens. An
  error mentioning `xcrun … metal` means `runtime_shaders` isn't enabled; invisible text later means
  `font-kit` isn't.
- [ ] **Step 4: Local API docs.** Run: `cargo doc -p gpui --no-deps --open` — Expected: GPUI's docs
  open in your browser. Keep them handy for every task.
- [ ] **Step 4b: Turn on the guidelines' checks.** In the root `Cargo.toml` add `[workspace.package]`
  with `edition = "2024"` and `rust-version = "1.100"`, and `[workspace.lints.rust]` /
  `[workspace.lints.clippy]` copied from the guideline
  [M-STATIC-VERIFICATION](https://microsoft.github.io/rust-guidelines/guidelines/universal/#M-STATIC-VERIFICATION);
  give each crate `lints.workspace = true` (clippy's `cargo` group also wants `description`, `license`
  and `repository` in each crate's `[package]`). Make `mimalloc` the app's global allocator
  (M-MIMALLOC-APPS). Install `cargo install cargo-audit`.
  Run: `cargo clippy --workspace --all-targets -- -D warnings` and `cargo audit` — Expected: both clean.
  Lints only apply to your crates, not to GPUI.
- [ ] **Step 5: Check the patch applies.** Run: `cargo tree -i async-task` — Expected: the
  `async-task` shown comes from `github.com/smol-rs/async-task`.
- [ ] **Step 6: Commit.** `git add .gitignore Cargo.toml Cargo.lock crates/tube_map` ·
  `git commit -m "chore: workspace with pinned GPUI and a first window"`

---

### Task M1: The network as data

**You'll see:** `cargo run -p tube_core --bin build_network` writes `data/network.json`.
**Learn:** serde (`#[serde(rename_all = "camelCase")]`), JSON inside a JSON string, errors
as canonical structs (M-ERRORS-CANONICAL-STRUCTS: a `Backtrace`, the upstream cause, `is_…()`
helpers; `anyhow` only in the binary), doc comments and `//!` module docs, maps, modules, integration
tests with fixtures.

**Files:**
- Create: `crates/tube_core/{Cargo.toml, src/lib.rs, src/line.rs, src/geo.rs, src/tfl.rs, src/network.rs, src/bin/build_network.rs}`
- Create: `crates/tube_core/tests/network.rs`, `crates/tube_core/tests/fixtures/route_{victoria,northern}_{inbound,outbound}.json`
- Create: `data/network.json` (generated)

**Interfaces (suggested):**
- Produces: `enum Line` — 11 variants, `Line::ALL`, `fn id(self) -> &'static str` (`"hammersmith-city"`),
  `fn from_id(&str) -> Option<Line>`, `fn osm_ref(self) -> &'static str` (`"Hammersmith & City"`),
  `fn colour(self) -> u32` (`0xDC241F` …).
- Produces: `geo::LatLon { lat: f64, lon: f64 }`.
- Produces: `network::StationId(String)` (NaPTAN id such as `940GZZLUOXC`);
  `Station { id, name, pos: LatLon, lines: Vec<Line> }`;
  `Edge { line: Line, a: StationId, b: StationId, path: Vec<LatLon> }` (path runs a → b; two points for now);
  `Network { stations: Vec<Station>, edges: Vec<Edge> }` with `load(&Path)`, `save(&self, &Path)`,
  `station(&self, &StationId) -> Option<&Station>`, `neighbours(&self, Line, &StationId) -> Vec<StationId>`,
  `path(&self, Line, &StationId, &StationId) -> Option<Vec<LatLon>>` (reversed when stored b → a).
- Produces: `network::parse_line_strings(&str) -> Result<Vec<Vec<LatLon>>, …>`.
- Produces: `tfl::Client { app_key: Option<String>, user_agent: String }`,
  `tfl::Direction { Inbound, Outbound }`, `Client::route_sequence(&self, Line, Direction) -> Result<RouteSequence, TflError>`.

- [ ] **Step 1: Capture fixtures.** For victoria and northern, inbound and outbound:
  `curl -sS --compressed "https://api.tfl.gov.uk/Line/victoria/Route/Sequence/outbound" -o crates/tube_core/tests/fixtures/route_victoria_outbound.json`
  (and the other three).
- [ ] **Step 2: Write the failing tests** in `crates/tube_core/tests/network.rs`:

  | Test | Input | Assert |
  |---|---|---|
  | `parses_line_strings` | `"[[[-0.114888,51.462618],[-0.122644,51.472184]]]"` | 1 polyline of 2 points; first is `LatLon { lat: 51.462618, lon: -0.114888 }` |
  | `victoria_route_has_16_stations` | `route_victoria_outbound.json` | 16 stations; the two ends are Brixton and Walthamstow Central |
  | `northern_route_has_52_stations` | both Northern fixtures | 52 distinct station ids |
  | `no_hub_ids` | all four fixtures | no station id starts with `HUB` |
  | `kennington_branches` | both Northern fixtures | Kennington's Northern neighbours are exactly Oval, Elephant & Castle, Waterloo and Nine Elms |

- [ ] **Step 3: Run them.** Run: `cargo test -p tube_core --test network` — Expected: FAIL (doesn't
  compile yet).
- [ ] **Step 4: Implement.** Hints: deserialize only the fields you use; stations and coordinates come
  from `stopPointSequences`; one `Edge` per pair of consecutive stops, deduplicated per line; also join
  the last stop of each sequence to the first stop of every sequence in its `nextBranchIds` (that's
  what `kennington_branches` checks). JSON object keys must be strings, so store `Vec`s in the file and
  build lookup maps after loading.
- [ ] **Step 5: Run them.** Run: `cargo test -p tube_core --test network` — Expected: PASS.
- [ ] **Step 6: Write `build_network`.** The `Client` sends your User-Agent and
  `Accept-Encoding: gzip`, and adds `app_key` when the `TFL_APP_KEY` env var is set. For every
  `Line::ALL` × both directions, fetch the route sequence (pause ~1 s between the 22 requests), build
  the `Network`, check that every edge end appears among that route's `lineStrings` points (warn if
  not), and save `data/network.json`.
  Run: `cargo run -p tube_core --bin build_network` — Expected: `data/network.json` written; the
  summary prints about 270 stations and no warnings.
- [ ] **Step 7: Write the network invariant tests** (they read the committed `data/network.json`):

  | Test | Assert |
  |---|---|
  | `every_station_has_a_line` | every station has ≥ 1 line |
  | `every_line_has_edges` | each of the 11 lines has ≥ 1 edge |
  | `split_stations_stay_split` | two distinct stations whose names start "Edgware Road", two that start "Hammersmith" |

  Run: `cargo test -p tube_core` — Expected: PASS. Run: `cargo tree -p tube_core --prefix none | grep -E '^gpui(_platform)? '` —
  Expected: no output.
- [ ] **Step 8: Commit.** `git commit -m "feat(core): build the Tube network from TfL route sequences"`

---

### Task M2: Draw the network

**You'll see:** all 11 lines in colour with station dots, London fitted to the window, a background
that follows light/dark mode.
**Learn:** GPUI `canvas`, `PathBuilder::stroke`, `window.paint_path`, `window.paint_quad`,
`Bounds` / `Point` / `Pixels`, `window.appearance()` · Rust newtypes, `f64` maths, geometry tests.
**Read:** `examples/painting.rs`, `examples/paths_bench.rs`.

**Files:**
- Modify: `crates/tube_core/src/geo.rs`
- Create: `crates/tube_map/src/network_layer.rs`
- Modify: `crates/tube_map/src/main.rs`, `crates/tube_map/Cargo.toml` (depend on `tube_core`)

**Interfaces (suggested):**
- Consumes: `Network`, `Line::colour`.
- Produces: `geo::WorldPx { x: f64, y: f64 }`, `geo::ScreenPx { x: f64, y: f64 }`,
  `project(LatLon, zoom: f64) -> WorldPx`, `unproject(WorldPx, zoom: f64) -> LatLon` (256-px tiles);
  `Viewport { center: LatLon, zoom: f64, width: f64, height: f64 }` with
  `Viewport::fit(sw: LatLon, ne: LatLon, width: f64, height: f64) -> Viewport`,
  `to_screen(&self, LatLon) -> ScreenPx`, `to_latlon(&self, ScreenPx) -> LatLon`.

- [ ] **Step 1: Write the failing tests** (unit tests in `geo.rs`):

  | Test | Input | Assert |
  |---|---|---|
  | `world_origin` | lat 0, lon 0, zoom 0 | `WorldPx { x: 128.0, y: 128.0 }` |
  | `central_london_z12` | lat 51.5074, lon −0.1278, zoom 12 | ≈ (523915.756, 348678.282) ± 0.001; tile (2046, 1362) |
  | `round_trip` | `unproject(project(p, 12.0), 12.0)` | within 1e-9° of p |
  | `clamps_poles` | lat 89, zoom 0 | same y as lat 85.0511 |
  | `fit_contains_bounds` | `fit(sw, ne, 1200.0, 800.0)` | both corners land inside 0..1200 × 0..800 |

- [ ] **Step 2: Run them.** Run: `cargo test -p tube_core geo` — Expected: FAIL.
- [ ] **Step 3: Implement Web Mercator.** Formulas are in the spec's facts; clamp latitude to ±85.0511.
- [ ] **Step 4: Run them.** Run: `cargo test -p tube_core geo` — Expected: PASS.
- [ ] **Step 5: Draw.** Hints: load `data/network.json` at start-up; in a `canvas`, build **one
  `PathBuilder` per line** (`move_to` at each edge's start, `line_to` along it) and `paint_path` it in
  the line's colour; stations as small circles with `paint_quad` and corner radii; pick the background
  from `window.appearance()`; refit the `Viewport` to London's bounds when the window size changes.
- [ ] **Step 6: Look.** Run: `cargo run -p tube_map` — Expected: recognisably London; the Victoria
  line light blue running north-east from Brixton; resizing re-fits; switching macOS to dark mode
  changes the background.
- [ ] **Step 7: Commit.** `git commit -m "feat(map): draw the network with GPUI paths"`

---

### Task M3: Pan and zoom

**You'll see:** drag to pan; scroll or pinch to zoom around the cursor; double-click zooms in; `+`,
`-` and `0` zoom in, out and reset.
**Learn:** GPUI `on_mouse_down/move/up`, `window.capture_pointer`, `on_scroll` + `ScrollDelta`,
`on_pinch`, `actions!` with key bindings, `FocusHandle` · Rust `Copy` value types, `clamp`,
invariants in one place.
**Read:** `examples/drag_drop.rs`, `examples/scrollable.rs`, `examples/focus_visible.rs`.

**Files:**
- Modify: `crates/tube_core/src/geo.rs`, `crates/tube_map/src/main.rs` → move view code into
  `crates/tube_map/src/map_view.rs`

**Interfaces (suggested):**
- Produces: `Viewport::pan_by(&mut self, dx: f64, dy: f64)`;
  `Viewport::zoom_around(&mut self, anchor: ScreenPx, delta: f64)` (clamps zoom to 10.0..=17.0);
  actions `ZoomIn`, `ZoomOut`, `ResetView`.

- [ ] **Step 1: Write the failing tests** (in `geo.rs`):

  | Test | Input | Assert |
  |---|---|---|
  | `zoom_keeps_anchor_fixed` | anchor (300, 200), zoom 12 → `zoom_around(anchor, 1.5)` | the lat/lon under (300, 200) moves < 0.5 px |
  | `zoom_clamps` | zoom 16, delta +10 / zoom 11, delta −10 | 17.0 / 10.0 |
  | `pan_round_trip` | `pan_by(37, -12)` then `pan_by(-37, 12)` | same centre within 1e-9° |

- [ ] **Step 2: Run them.** Run: `cargo test -p tube_core geo` — Expected: FAIL on the three new tests.
- [ ] **Step 3: Implement** `pan_by` and `zoom_around`. Hint: remember the lat/lon under the anchor,
  change the zoom, then move the centre so that lat/lon lands back under the anchor.
- [ ] **Step 4: Run them.** Expected: PASS.
- [ ] **Step 5: Wire input.** Hints: mouse down captures the pointer and stores the position; mouse move
  pans by the difference; `ScrollDelta::Pixels` zooms smoothly (try `-dy / 200`), `ScrollDelta::Lines`
  zooms in steps (try 0.5 per line); a pinch's `delta` is a magnification fraction, so the zoom change
  is `log2(1 + delta)`; `click_count == 2` zooms in by 1 at the cursor; bind `=`/`+`, `-` and `0` to
  the three actions on a focused `MapView`.
- [ ] **Step 6: Try it.** Run: `cargo run -p tube_map` — Expected: smooth with both trackpad and mouse
  wheel; zoom stops at 10 and 17; the point under the cursor stays put while zooming.
- [ ] **Step 7: Commit.** `git commit -m "feat(map): pan and zoom"`

---

### Task M4: Live data and first trains

**You'll see:** a dot per train at its estimated position, jumping every 30 s; a status bar showing
"Updated hh:mm:ss", "Waiting for data…", "Stale — last update hh:mm:ss" or "No trains running"; the
TfL credits.
**Learn:** GPUI `cx.spawn`, `cx.background_spawn`, `background_executor().timer`, `Task` lifetimes,
`WeakEntity::update`, `cx.notify` · Rust enums with data, `match`, string parsing
(`strip_prefix`, `split_once`), iterator folds, timestamps.

**Files:**
- Create: `crates/tube_core/src/{names.rs, location.rs, trains.rs, snapshot.rs, paths.rs}`,
  `crates/tube_core/tests/trains.rs`,
  `crates/tube_core/tests/fixtures/arrivals_{victoria,circle,district,hammersmith-city,metropolitan}.json`
- Modify: `crates/tube_core/src/tfl.rs`
- Create: `crates/tube_map/src/{live.rs, trains_layer.rs, overlay.rs}`; Modify: `map_view.rs`

**Interfaces (suggested):**
- Consumes: `Network`, `Viewport`, `Line`.
- Produces: `tfl::Prediction` (the fields listed in the spec) and
  `Client::arrivals(&self, &[Line]) -> Result<Vec<Prediction>, TflError>`.
- Produces: `names::normalise(&str) -> String`; `NameIndex::new(&Network)`;
  `NameIndex::resolve(&self, name: &str, line: Line) -> Option<StationId>`.
- Produces: `location::Location { AtPlatform, At(String), Between(String, String), Approaching(String), Left(String), Siding, Unknown }`;
  `location::parse_location(&str) -> Location`.
- Produces: `trains::Stop { station: StationId, eta: Timestamp }`;
  `trains::Train { line: Line, prediction_ids: Vec<String>, location: Location, timeline: Vec<Stop> }`;
  `trains::group_trains(&[Prediction]) -> Vec<Train>`;
  `trains::progress_between(tts: f64) -> f64`; `trains::progress_after_leaving(tts: f64) -> f64`;
  `trains::TrackPos { line: Line, from: StationId, to: StationId, progress: f64 }`;
  `trains::place(&Train, &Network, &NameIndex, now: Timestamp) -> Option<TrackPos>`.
- Produces: `snapshot::LiveState` with `apply(&mut self, Result<Vec<Prediction>, String>, now: Timestamp)`,
  `predictions(&self) -> &[Prediction]`, `status(&self, now: Timestamp) -> LiveStatus`;
  `snapshot::LiveStatus { Waiting, Fresh, Stale, NoTrains }`.
- Produces: `paths::Geometry::new(&Network)`,
  `Geometry::screen_path(&self, Line, &StationId, &StationId, &Viewport) -> Vec<ScreenPx>` — **the one
  path function**: M6 and M7 change its insides, never its callers; `paths::point_along(&[ScreenPx], progress: f64) -> ScreenPx` (by distance).

- [ ] **Step 1: Capture fixtures** on a weekday daytime (at night they're empty):
  `curl -sS --compressed "https://api.tfl.gov.uk/Line/victoria/Arrivals" -o crates/tube_core/tests/fixtures/arrivals_victoria.json`
  and the same for circle, district, hammersmith-city and metropolitan.
- [ ] **Step 2: Write the failing parsing tests** (unit tests in `location.rs` and `names.rs`):

  | Test | Input | Assert |
  |---|---|---|
  | `parses_between` | `Between Blackhorse Road and Tottenham Hale` | `Between("Blackhorse Road", "Tottenham Hale")` |
  | `parses_at_platform` | `At Platform` | `AtPlatform` |
  | `parses_at_station_platform` | `At Oxford Circus Platform 3` | `At("Oxford Circus")` |
  | `parses_approaching` | `Approaching Finsbury Park` | `Approaching("Finsbury Park")` |
  | `parses_left_and_departed` | `Left Tufnell Park`, `Departed Euston`, `Leaving Euston` | `Left(..)` each |
  | `parses_sidings` | `Barking Sidings` | `Siding` |
  | `parses_other` | blank, `Kennington Loop` | `Unknown` |
  | `normalise_matches_variants` | `King's Cross St. Pancras Underground Station` and `Kings Cross St. Pancras` | equal keys |
  | `resolves_per_line` | `"Hammersmith"` on District vs on Hammersmith & City | two different station ids |

- [ ] **Step 3: Write the failing grouping tests** (`tests/trains.rs`, hand-built predictions; times
  are seconds after `now`):

  | Test | Records (vehicleId · station · eta · destination · location · line) | Assert |
  |---|---|---|
  | `same_000_train_merges` | `000` · Pinner / North Harrow / Harrow-on-the-Hill · 60 / 180 / 300 · Chesham · "Approaching Pinner" · metropolitan | 1 train, 3 stops |
  | `000_in_two_places_splits` | `000` · Pinner · 60 · Chesham · "Approaching Pinner" + `000` · Wembley Park · 90 · Aldgate · "Between Preston Road and Wembley Park" | 2 trains |
  | `shared_id_two_trains` | `010` · Westminster · 20 · Upminster · "At Westminster" + `010` · Turnham Green · 60 · Upminster · "Between Gunnersbury and Turnham Green" | 2 trains |
  | `cross_listed_counts_once` | one record listed under hammersmith-city and under circle | 1 train, 1 stop |
  | `near_duplicate_merges` | `075` · Southfields · 100 · Wimbledon · "Between East Putney and Southfields" + `075` · Southfields · 130 · Wimbledon · "Approaching Southfields" | 1 train, location `Between("East Putney", "Southfields")` |
  | `terminus_platform_duplicates` | `217` · Brixton · 319 · Brixton · same location, platforms 1 and 2 | 1 train, 1 stop |
  | `line_is_majority` | one train's records: 3 votes circle, 1 vote hammersmith-city | `Line::Circle` |
  | `victoria_fixture_smoke` | `arrivals_victoria.json` | fewer trains than records; no timeline lists a station twice |
  | `fixture_names_all_resolve` | all five arrivals fixtures | every station name in every `currentLocation` resolves — grow the alias table until green |

- [ ] **Step 4: Write the failing placement and live-state tests** (Victoria line from
  `data/network.json`):

  | Test | Input | Assert |
  |---|---|---|
  | `between_progress` | `progress_between(0 / 60 / 150 / 200)` | 1.0 / 0.667 / 0.167 / 0.130 (± 0.001) |
  | `left_progress` | `progress_after_leaving(0 / 30 / 90)` | 1.0 / 0.5 / 0.25 |
  | `place_between` | `Between("Green Park", "Oxford Circus")`, next stop Oxford Circus in 60 s | Green Park → Oxford Circus, progress ≈ 0.667 |
  | `place_at_platform` | `AtPlatform`, next stop Oxford Circus | at Oxford Circus (progress 1.0 on the edge into it) |
  | `place_left` | `Left("Green Park")`, next stop Oxford Circus in 90 s | Green Park → Oxford Circus, 0.25 |
  | `siding_is_hidden` | `Siding` | `None` |
  | `expired_prediction_sits_at_station` | next stop Oxford Circus, eta 40 s **before** `now` | at Oxford Circus, not `None` |
  | `unknown_name_falls_back_to_time` | `Between("Nowhere", "Somewhere")`, stops Oxford Circus +60 s, Warren Street +180 s | Green Park → Oxford Circus (the neighbour that isn't Warren Street), progress `progress_between(60)` |
  | `waiting_before_first_data` | new `LiveState` | `Waiting` |
  | `empty_snapshot_means_no_trains` | `apply(Ok(vec![]), t)` | `NoTrains` at t + 10 s |
  | `failure_keeps_last_snapshot` | `Ok(records)` at t, `Err` at t + 30 s | predictions kept; `Fresh` at t + 60 s, `Stale` at t + 91 s |
  | `point_along_by_distance` | path (0,0) → (10,0) → (10,30), progress 0.5 | (10, 10) |
  | `screen_path_reverses` | `screen_path(l, b, a)` | `screen_path(l, a, b)` reversed |

- [ ] **Step 5: Run them.** Run: `cargo test -p tube_core` — Expected: FAIL on every new test.
- [ ] **Step 6: Implement** following the spec's "Grouping" and "Placing a train" rules. Hints: when
  collapsing cross-listed duplicates, keep every `lineId` as a vote; index stations under their name
  with and without any "(…)" qualifier and pick by line when a name is shared.
- [ ] **Step 7: Run them.** Run: `cargo test -p tube_core` — Expected: PASS.
- [ ] **Step 8: Poll and draw.** Hints: `live.rs` runs a `cx.spawn` loop — fetch with `ureq` inside
  `cx.background_spawn`, `apply` the result, `notify`, then `timer(30 s)`; keep the `Task` in your view.
  `trains_layer.rs` places each train and draws a dot at `point_along(screen_path(...), progress)`.
  `overlay.rs` shows the `LiveStatus` text and the TfL credits.
- [ ] **Step 9: Watch it.** Run: `cargo run -p tube_map` — Expected: dots on the right lines in
  plausible places; turning Wi-Fi off keeps the dots and shows "Stale" after 90 s; a request log (or
  Little Snitch) shows 2 requests a minute.
- [ ] **Step 10: Commit.** `git commit -m "feat: live trains from TfL arrivals"`

---

### Task M5: Smooth motion

**You'll see:** trains glide between stations, don't jump when new data arrives, and CPU drops to near
zero when the window is minimised.
**Learn:** GPUI timer-driven `cx.notify()` at ~30 fps vs `window.request_animation_frame()`; keeping
static layers out of the redraw (a separate view rendered through `AnyView::cached`); profiling with
Instruments · Rust state machines, `Duration` arithmetic.
**Read:** `examples/animation.rs`, `examples/opacity.rs`.

**Files:**
- Modify: `crates/tube_core/src/trains.rs`, `crates/tube_core/tests/trains.rs`
- Modify: `crates/tube_map/src/{trains_layer.rs, network_layer.rs, map_view.rs}`

**Interfaces (suggested):**
- Consumes: `Train`, `TrackPos`, `Network`.
- Produces: `trains::Motion::new(start: TrackPos, at: Timestamp, train: &Train, net: &Network, dwell_s: f64) -> Motion`;
  `Motion::position_at(&self, t: Timestamp) -> TrackPos`;
  `Motion::reconcile(&self, newer: Motion, t: Timestamp) -> Motion` (never backwards, eases over ~1 s);
  `trains::match_trains(old: &[Train], new: &[Train]) -> Vec<(usize, usize)>`.

- [ ] **Step 1: Write the failing tests.** Setup: stations A, B, C in a row on one line; a train at A
  at t0 (A → B, progress 0) with stops B at t0 + 120 s and C at t0 + 240 s; dwell 0.

  | Test | Input | Assert |
  |---|---|---|
  | `glides_halfway` | t0 + 60 s | A → B, 0.5 |
  | `arrives_at_b` | t0 + 120 s | at B |
  | `halfway_b_to_c` | t0 + 180 s | B → C, 0.5 |
  | `stops_at_end` | t0 + 300 s | at C |
  | `waits_at_break` | same, but C isn't adjacent to B | at B at t0 + 180 s |
  | `never_backwards` | shown at A → B 0.6; newer estimate A → B 0.4 | progress never drops below 0.6 |
  | `eases_to_new_estimate` | shown at A → B 0.5; newer estimate 0.7 at t | between 0.5 and 0.7 at t + 0.5 s; ≥ 0.7 at t + 1 s |
  | `sleep_wake_waits_at_last_station` | t0 + 1 h | at C, and still at C at t0 + 1 h + 30 s |
  | `match_by_prediction_ids` | old train ids {p1, p2}; new train ids {p2, p3} | matched |

- [ ] **Step 2: Run them.** Run: `cargo test -p tube_core --test trains` — Expected: FAIL.
- [ ] **Step 3: Implement** `Motion`, `reconcile` and `match_trains`. Hint: legs use the *differences*
  between successive arrival times (see the spec on traintimes' bug).
- [ ] **Step 4: Run them.** Expected: PASS.
- [ ] **Step 5: Animate.** Hints: while any train is moving, a ~33 ms `timer` loop calls `notify` on
  the trains view only; move lines and stations into their own view entity drawn through
  `AnyView::cached` so they don't repaint 30 times a second; pause the loop when the window is inactive
  or minimised (look for activation observers on `Window`/`App`) and check with Activity Monitor.
- [ ] **Step 6: Watch it.** Run: `cargo run -p tube_map` — Expected: smooth gliding; no jumps at each
  poll; CPU low while visible, near zero minimised (record both numbers in the commit message).
- [ ] **Step 7: Commit.** `git commit -m "feat: smooth train motion between polls"`

---

### Task M6: Real track curves

> **As built (2026-12-12).** Scouting all 379 edges changed the plan below in two ways. The data
> comes from the OSM API (`relation/{id}/full.json`, with Overpass only listing relation ids) into a
> committed snapshot, `data/osm/routes.json`; `build_network --refresh-osm` refetches it and
> `--offline` re-curves without calling TfL. And matching needs more rules than chain-snap-cut:
> serving relations, every pass of a loop, terminus snaps, detour and short-edge checks, and
> bending the ends onto the station dots. The spec's "Real track curves" section lists them, and
> `tests/track.rs` has a test for each.

**You'll see:** every line following its real route — the Victoria line's bends under central London,
the Metropolitan's sweep out to Amersham, the Northern line's branches — with trains riding the curves.
**Learn:** GPUI path cost at scale (thousands of points) and drawing per-zoom simplified copies ·
Rust HTTP POST with a form body, graph-style chaining, nearest point on a polyline, Douglas–Peucker.

**Files:**
- Create: `crates/tube_core/src/{osm.rs, track.rs}`, `crates/tube_core/tests/track.rs`,
  `crates/tube_core/tests/fixtures/overpass_victoria.json`
- Modify: `crates/tube_core/src/{network.rs, paths.rs, bin/build_network.rs}`, `data/network.json`,
  `crates/tube_map/src/overlay.rs` (OSM credit)

**Interfaces (suggested):**
- Consumes: `Network`, `Edge`, `Line::osm_ref`, `LatLon`, `WorldPx`.
- Produces: `osm::Relation { id: u64, name: String, ways: Vec<Vec<LatLon>> }`;
  `osm::parse_relations(&str) -> Result<Vec<Relation>, …>`; `osm::route_relations(Line) -> Result<Vec<Relation>, …>`.
- Produces: `track::metres(LatLon, LatLon) -> f64`; `track::chain(&[Vec<LatLon>]) -> Vec<Vec<LatLon>>`;
  `track::Snap { index: usize, t: f64, point: LatLon, distance_m: f64 }`;
  `track::snap(track: &[LatLon], p: LatLon, max_m: f64) -> Option<Snap>`;
  `track::cut(track: &[LatLon], from: &Snap, to: &Snap) -> Vec<LatLon>`;
  `track::simplify(&[WorldPx], tolerance: f64) -> Vec<WorldPx>`.

- [ ] **Step 1: Capture a fixture.** POST to `https://overpass-api.de/api/interpreter` with form field
  `data` = `[out:json][timeout:120];relation["route"="subway"]["network"="London Underground"]["ref"="Victoria"];out geom;`
  and save it as `overpass_victoria.json`. If the server says it's at capacity, wait and retry.
- [ ] **Step 2: Write the failing tests** (`tests/track.rs`; use 111,320 m per degree of latitude and
  111,320 · cos 51.5° per degree of longitude):

  | Test | Input | Assert |
  |---|---|---|
  | `parses_overpass_fixture` | `overpass_victoria.json` | 4 relations (Brixton ↔ Walthamstow Central, Brixton ↔ Seven Sisters), each with ways of ≥ 2 points |
  | `chain_reverses_middle_way` | ways [A, B], [C, B], [C, D] | one polyline [A, B, C, D] |
  | `snap_10m` | track (51.5, −0.10) → (51.5, −0.09); point at (51.5 + 10 / 111320, −0.095) | snaps at (51.5, −0.095), `distance_m` 10.0 ± 0.1 |
  | `snap_too_far` | same track, point 500 m north, max 300 m | `None` |
  | `cut_between_snaps` | track (51.5, −0.10) → (51.5, −0.09) → (51.51, −0.09); snaps at (51.5, −0.095) and (51.505, −0.09) | [(51.5, −0.095), (51.5, −0.09), (51.505, −0.09)] |
  | `simplify_tolerance` | (0,0), (5,0.5), (10,0) | tolerance 1 → [(0,0), (10,0)]; tolerance 0.4 → unchanged |
  | `victoria_edges_all_snap` | network + Victoria fixture | all 15 Victoria edges get curves; no fallbacks |

- [ ] **Step 3: Run them.** Run: `cargo test -p tube_core --test track` — Expected: FAIL.
- [ ] **Step 4: Implement** following the spec's "Real track curves" rules. Hint: skip relations whose
  name contains "sidings"; retry Overpass 3 times with 5 / 10 / 20 s waits.
- [ ] **Step 5: Run them.** Expected: PASS.
- [ ] **Step 6: Rebuild the data.** Run: `cargo run -p tube_core --bin build_network` — Expected: the
  summary lists the edges that fell back to straight lines and any edge longer than 1.6× its straight
  distance; inspect each one on the map.
- [ ] **Step 7: Draw curves cheaply.** Hints: `Geometry::screen_path` simplifies each path once per
  whole zoom level (tolerance ~1 px) and caches it; add "© OpenStreetMap contributors" to the credits.
- [ ] **Step 8: Look.** Run: `cargo run -p tube_map` — Expected: lines follow the track; trains ride the
  curves; panning stays smooth.
- [ ] **Step 9: Commit.** `git commit -m "feat: real track curves from OpenStreetMap"`

---

### Task M7: Side-by-side lines on shared track

**You'll see:** Circle, District, Hammersmith & City and Metropolitan running side by side through
central London, Piccadilly beside District in the west; station capsules spanning the strands; every
train on its own line's strand; the same spacing at every zoom.
**Learn:** GPUI stroke joins and caps (`StrokeOptions`, `LineJoin`, `LineCap`), capsules as
round-capped strokes, rebuilding paths only when the zoom level or visible lines change · Rust 2-D
vector maths, solving a 2×2 system, walking runs through a graph.
**Read:** the spec's "Side-by-side strands"; LOOM (Bast & Brosi) only if the crossing problem tempts you.

**Files:**
- Create: `crates/tube_core/src/strands/` (a module folder; synthetic tests in `strands/tests.rs`),
  `crates/tube_core/tests/strands_data.rs`
- Modify: `crates/tube_core/src/paths.rs`, `crates/tube_map/src/network_layer.rs`

**Interfaces (as built):**
- Consumes: `Network`, `Viewport`, `Line::shares_track_with`.
- Produces: `strands::Vec2 { x: f64, y: f64 }` with `dot`, `perp_left` (left normal on screen,
  y down: `(y, -x)`), `normalize`; `strands::offset::miter`, `offset_polyline`, `unfold`;
  `strands::SLOT_ORDER`; `Topology::build(&Network, &StrandParams)` (corridors and routes, once);
  `Layout::new(&Topology, visible: &BTreeSet<Line>, &StrandParams)` (directions and slots);
  `build_level(&Topology, &Layout, level: u8, &StrandParams) -> StrandLevel` (one per whole zoom).
  `Geometry::new` builds them all; `Geometry::set_visible(&BTreeSet<Line>)`,
  `Geometry::strands(&Viewport)` and `Geometry::capsule(&StationId, &Viewport)` serve the app.

- [ ] **Step 1: Write the failing tests** (screen y points down):

  | Test | Input | Assert |
  |---|---|---|
  | `single_line_no_offset` | one line on a segment | offset (0, 0) |
  | `two_lines_east_west` | two lines on an east–west segment, spacing 4 px | offsets (0, +2) for the first in slot order and (0, −2) |
  | `miter_east_to_south` | offset d to the left, turning from east to south | (d, −d), length d·√2 |
  | `zoom_independent` | same network, `screen_path` at zoom 11 and zoom 15 | identical pixel offsets from the centre line |
  | `hiding_rebalances` | one of two lines on a segment hidden | the other's offset is (0, 0) |
  | `side_kept_along_run` | three segments carrying {Circle, District}, stored in mixed directions | Circle stays on the same side along the run |

- [ ] **Step 2: Run them.** Run: `cargo test -p tube_core strands` — Expected: FAIL.
- [ ] **Step 3: Implement** following the spec's "Side-by-side strands" rules.
- [ ] **Step 4: Run them.** Expected: PASS.
- [ ] **Step 5: Draw strands and capsules.** Hints: `screen_path` now returns each line's own strand;
  round joins avoid spikes; a capsule is a short segment stroked with round caps (a dark stroke, then a
  narrower white one on top).
- [ ] **Step 6: Look.** Run: `cargo run -p tube_map` — Expected: zoomed in on Embankment, Edgware Road
  and Earl's Court, every line is visible; strands don't jitter while panning; tight curves don't fold
  over when zoomed out.
- [ ] **Step 7: Commit.** `git commit -m "feat: draw shared track side by side"`

---

### Task M8: Station names

**You'll see:** from zoom 14, station names beside their capsules; where two would collide only the
more important one shows (interchanges first); no names below zoom 14.
**Learn:** GPUI's text system — `window.text_system().shape_line`, `TextRun`, fonts, a `ShapedLine`'s
width, painting it; caching shaped text · Rust `sort_by_key`, rectangle overlap, caches keyed by tuples.
**Read:** `examples/text.rs`, `examples/text_layout.rs`.

**Files:**
- Create: `crates/tube_core/src/labels.rs` (synthetic tests in `labels/tests.rs`),
  `crates/tube_core/tests/labels_data.rs`, `crates/tube_map/src/names_layer.rs`,
  `crates/tube_map/src/names_view.rs`
- Modify: `crates/tube_core/src/strands/level.rs` (`Capsule::axis`), `crates/tube_core/src/names.rs`
  (`display_name`), `crates/tube_core/src/paths.rs`, `crates/tube_map/src/map_view.rs`,
  `crates/tube_map/src/network_layer.rs` (`Theme::label_text`)

**Interfaces (as built):**
- Consumes: `Geometry` (capsules, strands), `Network`, `Viewport`.
- Produces: `LabelSize`, the `LabelSizes` trait (sizes come from the app's shaped widths);
  `importance` (the spec's "Station names" rule 4, not the number of lines), `order_key`,
  `hidden_twins`; `place_level(&LevelInput, above, &LabelParams) -> Vec<Placed>` for one whole zoom
  level; `Placement::compute(&Geometry, &impl LabelSizes, &LabelParams)` for levels 14–17, top-down,
  and `Placement::at(zoom) -> &[Placed]`. A `Placed` is a box as an offset from its station's
  centre, so placement never runs on pan or zoom.

- [ ] **Step 1: Write the failing tests:**

  | Test | Input | Assert |
  |---|---|---|
  | `hidden_below_14` | any placement, zoom 13.9 | `Placement::at(13.9)` is empty |
  | `interchange_wins` | two stations 10 px apart, 60 px labels, one an interchange | only the interchange |
  | `far_apart_both_show` | two stations 200 px apart | both |
  | `stable_order` | equal importance | ties broken by name, so labels don't flicker between frames |

  The other tests are in `labels/tests.rs` and `tests/labels_data.rs`. The data tests use a pure
  width table, so they need no CoreText.

- [ ] **Step 2: Run them.** Run: `cargo test -p tube_core labels && cargo test -p tube_core --test labels_data`
  — Expected: FAIL. (The name filter `labels` doesn't match the data tests, so run
  `labels_data` by its file.)
- [ ] **Step 3: Implement** following the spec's "Station names" rules: candidates beside the
  capsule, costs, a greedy pass in `order_key` with exact overlap tests over the whole level, and a
  one-label repair.
- [ ] **Step 4: Run them.** Run the two commands from Step 2. Expected: PASS.
- [ ] **Step 5: Draw names.** Hints: shape each name once and keep the `ShapedLine`s in a map on a
  cached `NamesView` added after the trains canvas; feed their widths to `Placement::compute` on a
  background thread (it takes about 200 ms in a debug build); paint only `placement.at(zoom)`.
- [ ] **Step 6: Look.** Run: `cargo run -p tube_map` — Expected: names appear at zoom 14, never
  overlap, and panning doesn't stutter.
- [ ] **Step 7: Commit.** `git commit -m "feat: station names when zoomed in"`

---

### Task M9: Hover details

**You'll see:** hovering a train shows its line, destination, next stop and arrival time; hovering a
station shows its name and lines.
**Learn:** GPUI hit-testing your own geometry on mouse move, `deferred(anchored()…)` overlays, text
styles · Rust distance to a segment, `Option` chaining.
**Read:** `examples/popover.rs`, `examples/anchor.rs`.

**Files:**
- Create: `crates/tube_core/src/hit.rs` (unit tests inside), `crates/tube_map/src/hover.rs`
- Modify: `crates/tube_core/src/trains.rs` (`Train::next_stop`),
  `crates/tube_map/src/{map_view.rs, overlay.rs, trains_layer.rs, network_layer.rs, live.rs}`

**Interfaces (as built):**
- Produces: `hit::Hit { Train(usize), Station(usize) }`;
  `hit::nearest(trains: &[ScreenPx], stations: &[(ScreenPx, ScreenPx)], cursor: ScreenPx) -> Option<Hit>`
  (stations are capsule end points; distance is to the capsule's centre segment);
  `Countdown::until(SignedDuration)` ("due", "N min"); `Train::next_stop(now)`;
  `names::display_destination(&str) -> Option<String>`. The rules are in the spec's "Hover details".

- [ ] **Step 1: Write the failing tests:**

  | Test | Input | Assert |
  |---|---|---|
  | `train_beats_station` | train 7 px away, station 2 px away | `Train` |
  | `station_when_no_train_close` | train 9 px away, station 5 px away | `Station` |
  | `nothing_far` | train 9 px away, station 7 px away | `None` |

- [ ] **Step 2: Run them.** Run: `cargo test -p tube_core hit` — Expected: FAIL.
- [ ] **Step 3: Implement** `nearest`.
- [ ] **Step 4: Run them.** Expected: PASS.
- [ ] **Step 5: Show tooltips.** Hints: on mouse move, and on animation frames (trains move under a
  still cursor), work out the tooltip and `notify` only when it changes; render it with
  `deferred(anchored().attach(cursor box, Anchor::BottomRight).child(…))`. `.position(cursor)` with
  an `.offset` loses the offset when the tooltip switches sides near an edge, so attach it to a
  small box around the pointer instead.
- [ ] **Step 6: Look.** Run: `cargo run -p tube_map` — Expected: tooltips follow the cursor and never
  clip at the window edges.
- [ ] **Step 7: Commit.** `git commit -m "feat: hover details for trains and stations"`

---

### Task M10: Line panel and status

**You'll see:** a side panel listing the 11 lines with a colour swatch, live status ("Good Service",
"Minor Delays", …) and a show/hide toggle; hiding a line hides its trains and re-lays out the strands.

> **As built.** The spec's "Line panel" section is the reference. Differences from this task:
> - `Geometry::set_visible` (run on a background thread, newest rebuild wins) replaces the
>   `Strands::build` / `Geometry::set_strands` interface below, which never existed.
> - `worst_is_lowest` was wrong: TfL codes aren't ordered by badness (20 "Service Closed" would beat
>   10 "Good Service"). `status::badness` ranks them and `status::worst` returns
>   `BTreeMap<Line, LineState>` with every reason. The wire types live in `status.rs`, not `tfl.rs`.
> - No `uniform_list`: 11 rows in a scrollable div are enough.
> - Also fixed: same-name twins are worked out only among stations with a capsule, and a shown train
>   on a hidden line's track rides another visible line between the same stations.

**Learn:** GPUI flex layout, stateful elements (`.id()`), `on_click`, hover styles, `uniform_list`, a
second poll loop · Rust `BTreeMap`, `Ord` on enums.
**Read:** `examples/uniform_list.rs`, `examples/list_example.rs`.

**Files:**
- Create: `crates/tube_core/src/status.rs`, `crates/tube_core/tests/fixtures/status.json`
- Modify: `crates/tube_core/src/tfl.rs`
- Create: `crates/tube_map/src/panel.rs`; Modify: `crates/tube_map/src/{live.rs, map_view.rs}`

**Interfaces (suggested):**
- Consumes: `Strands::build`, `Geometry::set_strands`.
- Produces: `tfl::LineStatusEntry { id: String, line_statuses: Vec<StatusItem> }`,
  `tfl::StatusItem { status_severity: i32, status_severity_description: String }`,
  `Client::line_status(&self) -> Result<Vec<LineStatusEntry>, TflError>`;
  `status::worst(&[LineStatusEntry]) -> BTreeMap<Line, (i32, String)>`.

- [ ] **Step 1: Capture a fixture.**
  `curl -sS --compressed "https://api.tfl.gov.uk/Line/Mode/tube/Status" -o crates/tube_core/tests/fixtures/status.json`
- [ ] **Step 2: Write the failing tests:**

  | Test | Input | Assert |
  |---|---|---|
  | `worst_is_lowest` | one line with 10 "Good Service" and 9 "Minor Delays" | (9, "Minor Delays") |
  | `missing_is_unknown` | no entry for a line | "Unknown" |
  | `fixture_covers_all_lines` | `status.json` | all 11 lines present |

- [ ] **Step 3: Run them.** Run: `cargo test -p tube_core status` — Expected: FAIL.
- [ ] **Step 4: Implement** `line_status` and `worst`.
- [ ] **Step 5: Run them.** Expected: PASS.
- [ ] **Step 6: Build the panel.** Hints: a fixed-width column beside the map; one row per line (swatch,
  name, status, toggle) with `.id()` and `on_click`; a toggle rebuilds `Strands` for the visible set and
  filters trains; a second `cx.spawn` loop fetches status every 120 s.
- [ ] **Step 7: Try it.** Run: `cargo run -p tube_map` — Expected: toggles are instant; hiding District
  re-centres Circle on shared track; status refreshes every 2 minutes.
- [ ] **Step 8: Commit.** `git commit -m "feat: line panel with live status"`

---

### Task M11: Street-map tiles

> **As built.** The spec's "Street tiles" section is the reference. Differences from this task:
> - `tiles::TileClient::new(user_agent)` with `fetch(&self, TileId, Option<&TileMeta>)` replaces
>   `fetch_tile(…, user_agent)`: one long-lived agent instead of a TLS handshake per tile. Errors
>   are `TileError` (`status()`, `retry_after()`, `is_busy()`, `url()`, `is_http()`,
>   `is_not_png()`). The User-Agent is plain `tfl-gpui/0.1`.
> - `TileId::parent` returns `Option<(TileId, (u32, u32))>` (`None` at zoom 0), and
>   `TileId::ancestor(levels)` was added for placeholders further up.
> - `TileMeta` stores `expires_at`, worked out once from `max-age` − `Age`, then `Expires`
>   corrected by `Date`, then 7 days, instead of `max_age_s` and `expires`; the test rows below
>   are rewritten against it. `TileMeta::revalidated` handles a 304.
> - The fetch queue is a plain `tiles::FetchQueue` in `tube_core`, tested there: a started job is
>   never cancelled (only tiles not yet started are dropped), so 4 is the real cap. Failures back
>   off 30 s doubling to 10 min; a 429, 5xx or transport error also pauses the whole queue
>   (`FetchQueue::back_off`, honouring `Retry-After`; jobs check `may_fetch`); a 403 or 418
>   halts fetching for the session.
> - The disk cache is one file per tile (`{z}/{x}/{y}.tile`: header, JSON metadata, PNG), written
>   to a unique temporary name and renamed; damaged entries count as missing. `DiskCache::prune`
>   runs once at start-up.
> - Tiles are decoded with `Image::to_image_data` on a background thread, not `use_render_image`
>   (GPUI's asset cache never evicts). The LRU holds 128 tiles (`tiles::Lru`) and pins the tiles
>   in view; placeholders use the nearest loaded ancestor, not only the parent.
> - The tiles are a cached view of their own (`TileView`), not part of the network canvas. Dark
>   mode lays the background at 55% over them. `m` toggles the map; the credit links to
>   osm.org/copyright.

**You'll see:** OSM tiles under the lines at every zoom, aligned; a map toggle in the status bar;
"© OpenStreetMap contributors" whenever tiles show; a blurry parent tile while a sharp one loads.
**Learn:** GPUI `Image::from_bytes`, `use_render_image` + `window.paint_image` inside a canvas, image
memory and eviction, a bounded background fetch queue · Rust `std::fs`, HTTP caching rules, an LRU.
**Read:** `examples/image_loading.rs`, `examples/image_gallery.rs`.

**Files:**
- Create: `crates/tube_core/src/tiles.rs`, `crates/tube_core/tests/tiles.rs`
- Modify: `crates/tube_core/src/geo.rs`
- Create: `crates/tube_map/src/tile_layer.rs`; Modify: `crates/tube_map/src/{overlay.rs, map_view.rs}`

**Interfaces (suggested):**
- Produces: `geo::TileId { z: u8, x: u32, y: u32 }`; `Viewport::visible_tiles(&self) -> Vec<TileId>`
  (z = floor of the zoom); `Viewport::tile_scale(&self) -> f64`; `TileId::parent(self) -> (TileId, (u32, u32))`
  (parent and the quadrant inside it).
- Produces: `tiles::TileMeta { fetched_at: Timestamp, max_age_s: Option<u64>, expires: Option<Timestamp>, etag: Option<String>, last_modified: Option<String> }`;
  `tiles::Freshness { Fresh, Stale }`; `tiles::freshness(&TileMeta, now: Timestamp) -> Freshness`;
  `tiles::DiskCache::new(dir: PathBuf)`, `get(&self, TileId) -> Option<(Vec<u8>, TileMeta)>`,
  `put(&self, TileId, &[u8], &TileMeta) -> io::Result<()>`;
  `tiles::FetchResult { New(Vec<u8>, TileMeta), NotModified(TileMeta) }`;
  `tiles::fetch_tile(TileId, cached: Option<&TileMeta>, user_agent: &str) -> Result<FetchResult, …>`.

- [ ] **Step 1: Write the failing tests:**

  | Test | Input | Assert |
  |---|---|---|
  | `visible_tiles_central_london` | 1200 × 800 viewport centred on (51.5074, −0.1278), zoom 12 | x 2044..=2048, y 1360..=1363 (20 tiles) |
  | `fractional_zoom_scale` | zoom 12.4 | tiles from zoom 12; `tile_scale` ≈ 1.32 (2^0.4) |
  | `parent_tile` | (12, 2046, 1362) | parent (11, 1023, 681), quadrant (0, 0) |
  | `fresh_within_max_age` | `max-age=604800`, fetched 3 days ago | `Fresh` |
  | `stale_after_max_age` | same, fetched 8 days ago | `Stale` |
  | `default_seven_days` | no cache headers, fetched 6 days ago / 8 days ago | `Fresh` / `Stale` |
  | `disk_round_trip` | `put` then `get` in a temp dir | same bytes and meta |

- [ ] **Step 2: Run them.** Run: `cargo test -p tube_core --test tiles` — Expected: FAIL.
- [ ] **Step 3: Implement.** Hint: stale tiles are still drawn, then revalidated with `If-None-Match` /
  `If-Modified-Since`; a 304 just refreshes the metadata. Cache under
  `~/Library/Caches/tfl-gpui/tiles/{z}/{x}/{y}.png` plus a metadata file.
- [ ] **Step 4: Run them.** Expected: PASS.
- [ ] **Step 5: Draw tiles.** Hints: decode with `Image::from_bytes(ImageFormat::Png, …)`; paint inside
  the bottom canvas at `tile_scale`; keep an LRU (~256) of images and free evicted ones (see the spec's
  note on `drop_image`); at most 4 fetch tasks, visible tiles first, drop tasks for tiles that left the
  view; draw the parent's quadrant while a tile loads; add the map toggle and OSM credit.
- [ ] **Step 6: Look.** Run: `cargo run -p tube_map` — Expected: tiles line up with the lines at every
  zoom; a restart shows tiles straight from disk; never more than 4 tile requests at once; none outside
  the view.
- [ ] **Step 7: Commit.** `git commit -m "feat: OpenStreetMap street tiles"`

---

### Task M12a: The Elizabeth line and the Overground

> **As built.** The spec's "Interchanges and the Overground" section is the reference, with the
> M12a notes under "Facts", "Side-by-side strands", "Station names", "Hover details" and "Line
> panel". Claude implemented it (2026-12-22) in three stages; how each one went is below.
> - **Lines.** `Line` gains `Elizabeth` and `Liberty`, `Lioness`, `Mildmay`, `Suffragette`,
>   `Weaver`, `Windrush` after the Tube lines (`Line::ALL` has 18). New: `Mode` (`Tube`,
>   `ElizabethLine`, `Overground`, with `id`, `name`, `osm_route` and `lines`),
>   `Line::mode`, `Line::osm_ref` (`name` no longer claims to be the OSM ref),
>   `Line::is_hollow` (the 6 Overground lines) and `Line::full_name` ("Elizabeth line", not
>   "Elizabeth line line"). Colours are TfL's: Windrush shares the Central's red and Weaver the
>   Metropolitan's maroon; the hollow style tells them apart.
> - **Stations.** One station per NaPTAN id, with `Station::hub` from `topMostParentId`. The
>   design said never to merge ids, but where an Overground line uses a Tube line's own platforms
>   (Lioness and Bakerloo from Queen's Park to Harrow & Wealdstone, Mildmay and District from
>   Gunnersbury to Richmond) two ids drew one line exactly over the other, since strands bundle
>   only edges between the same two stations. `Network::same_station` maps those 13 rail ids,
>   and Clapham Junction's second Mildmay id, onto one station. `Network::resolve(line, id)`
>   turns arrivals ids into stations, with a 4-entry alias table checked against live captures.
>   `Network::hub_of`, `hub_lines` and `hubs` group the complexes. 411 stations, 532 edges.
> - **Build.** `osm::routes_query` asks for the Tube and the 7 new lines' `route=train` relations in
>   one Overpass query; `osm::line_from_tags` replaces `line_from_ref`. `build_network` gained
>   `--routes DIR` (cached route sequences) and `--overpass-answer FILE`, backs off between
>   Overpass servers, and stops if a line gets no OSM route. No line needed new track-matching
>   limits.
> - **Strands.** Lioness–Bakerloo and Mildmay–District join `shares_track_with`; `SLOT_ORDER` has
>   all 18 lines (Mildmay beside District, Lioness beside Bakerloo). Pinned strand counts were
>   re-baselined; the Tube-only overlap budget stays 3.75 % and a new all-lines budget is 5.75 %.
> - **Live data.** One arrivals URL for 18 ids; status from
>   `/Line/Mode/tube,elizabeth-line,overground/Status`. `group_trains` takes the network to
>   resolve ids, and for rail lines drops predictions beyond `RAIL_HORIZON_S` (1800 s) and cuts
>   timelines at the first gap over `TRIP_GAP_S` (900 s). Tube trains group exactly as before.
> - **Names.** `display_name` drops "(London)", the "London " of Euston, Liverpool Street and
>   Paddington, and spells "Shepherd's Bush". `labels::importance` counts the whole complex, and
>   `hidden_twins_among` names one station per complex (most important alone, the Tube on a
>   tie) before the old same-name rule, which now only matters without a hub.
> - **Drawing.** `network_layer::paint` strokes hollow lines first, colour then a 45 % middle in
>   `Theme::hollow_fill` (background, or near-white / near-black over tiles, so `NetworkView`
>   now knows whether tiles show). `Geometry::hub_connectors` (a minimum spanning tree over each
>   complex's capsule centres, `hubs::hub_links`) gives the connectors, stroked with the capsules.
>   The panel has mode headers and hollow swatches; hover lists the complex's visible lines.
> - **Not done:** the DLR (M12b, which needs a train builder for predictions with no `vehicleId`).
>   Connectors aren't hit-tested, and trains on hollow lines are ordinary coloured dots.

**You'll see:** the Elizabeth line in purple and six hollow Overground lines with their trains;
Lioness beside Bakerloo and Mildmay beside District on shared track; Paddington's four capsules
joined by thin connectors under one name; mode headers in the panel.
**Learn:** extending a model without breaking the old tests (re-baselining, recording why) ·
drawing styles from stacked strokes · GPUI borders as hollow swatches.
**Read:** `crates/gpui/src/styled.rs` (border widths), `examples/painting.rs`.

**Files:**
- Create: `crates/tube_core/src/hubs.rs`, `crates/tube_core/tests/hubs_data.rs`, fixtures for the new
  lines' route sequences, arrivals and status
- Modify: `crates/tube_core/src/{line.rs, network.rs, osm.rs, tfl.rs, names.rs, trains.rs, labels.rs, strands/mod.rs, bin/build_network.rs}`
- Modify: `crates/tube_map/src/{network_layer.rs, network_view.rs, map_view.rs, panel.rs, overlay.rs, hover.rs}`
- Regenerate: `data/network.json`, `data/osm/routes.json`

**Interfaces (as built):**
- `Mode`, `Line::{mode, osm_ref, is_hollow, full_name}`, `Mode::lines`.
- `Station::hub: Option<String>`; `Network::{same_station, station_alias, resolve, hub_of, hub_lines, hubs}`.
- `hubs::hub_links(&[ScreenPx]) -> Vec<(usize, usize)>`; `Geometry::hub_connectors(&Viewport) -> Vec<(ScreenPx, ScreenPx)>`.
- `group_trains(&[Prediction], &Network)`; `RAIL_HORIZON_S`, `TRIP_GAP_S`.

- [ ] **Step 1: Write the failing tests:**

  | Test | Input | Assert |
  |---|---|---|
  | `modes_osm_refs_and_hollowness` | `Line::ALL` | 11 Tube, 1 Elizabeth, 6 Overground; the 6 are hollow |
  | `shared_platforms_are_one_station` | committed network | Kenton is one station for Bakerloo and Lioness |
  | `arrivals_ids_resolve_per_line` | `910GWCHAPEL` | Elizabeth → `910GWCHAPXR`; Windrush stays |
  | `rail_timeline_ends_at_trip_gap` | Elizabeth stops at 60, 300 and 1500 s | the 1500 s stop dropped; kept at exactly 300 + 900 s |
  | `hub_links` tests | rows, triangles, ties | a spanning tree, lower index on ties |
  | `every_complex_is_joined_once` | committed network, z11–16.5 | 29 connectors; Paddington 3 |
  | `one_name_per_hub` | a 3-station complex | one named; the next named when its lines hide |
  | `shown_at_every_level_on_every_line` | committed network | 380 names; one per complex |
  | `hollow_lines_are_painted_first_colour_then_middle` | 4 lines | hollow first, colour then middle |
  | `station_lists_its_complex_lines_that_are_shown` | hover Liverpool Street | 6 lines; 5 without the Elizabeth line |

- [ ] **Step 2: Run them.** Run: `cargo test --workspace` — Expected: FAIL.
- [ ] **Step 3: Implement**, re-baselining pinned counts with the reason for each change.
- [ ] **Step 4: Run them.** Expected: PASS.
- [ ] **Step 5: Look.** Run: `cargo run -p tube_map` — Expected: hollow Overground lines in light and
  dark mode, with the map on and off; Lioness beside Bakerloo north of Queen's Park; connectors at
  Paddington, Stratford, Whitechapel; one "Liverpool Street" label; mode headers in the panel.
- [ ] **Step 6: Commit.** `git commit -m "feat: the Elizabeth line and the Overground"`

---

### Task M12b: The DLR

> **As built.** The spec's "DLR trains" section is the reference, with the M12b notes under
> "Facts", "Grouping", "Station names", "Line panel" and "Interchanges and the Overground".
> Claude implemented it (2026-12-22) in two stages.
> - **Line.** `Line::Dlr` after Waterloo & City (`Line::ALL` has 19): id `dlr`, name and full
>   name "DLR", `#00AFAD`, solid. `Mode::Dlr` sits between `Tube` and `ElizabethLine`, so the
>   status URL is `/Line/Mode/tube,dlr,elizabeth-line,overground/Status`, the arrivals URL has 19
>   ids and the panel has a "DLR" header with no panel code changed.
> - **Build.** `Line::osm_ref` is now an `Option` (none for the DLR, whose OSM `ref` is a service
>   code); `Mode::osm_network` replaces the Tube network constant, and `line_from_tags` and
>   `routes_query` find the DLR by `route=light_rail` and `network=Docklands Light Railway`.
>   `build_network` gained `--new-routes-only` (with `--refresh-osm`): it fetches only relations
>   the snapshot lacks, so the Tube and rail data stayed unchanged. 456 stations,
>   579 edges; all 47 DLR edges are curved.
> - **Stations and names.** Both name strippers drop " DLR Station". Hubs come from
>   `topMostParentId` with no new code: 30 complexes, 36 connectors. The DLR shares no track
>   (`shares_track_with` unchanged; `SLOT_ORDER` gains it after Waterloo & City). By the existing
>   one-name-per-hub rule, Canary Wharf, Canning Town and Shadwell are now named at their DLR
>   capsule, and Custom House reads "Custom House (for ExCel)".
> - **Trains.** `group_trains` sends DLR predictions to `trains::dlr`. Per destination, the way
>   trains run there is a tree: `DLR_ONE_WAY` holds the Delta junction's two one-way stretches
>   and `DLR_NO_THROUGH` the 25 turns at junctions no TfL route makes (both checked against the
>   route sequences), so no station has two shortest ways to any destination. Stations are taken
>   furthest first and their predictions joined to the trains coming in: from one station before,
>   soonest first, a train wherever a station's soonest prediction beats the one before by
>   `MIN_LEG_S` (30 s); where branches meet, each train takes the prediction nearest
>   `TYPICAL_LEG_S` (120 s) on, and a prediction left over starts a train, one per branch. At
>   most `MAX_LEG_S` (300 s) a stop. A train TfL lists twice at one station (once per platform,
>   a second apart) counts once. The dedup key gains the destination for DLR predictions, whose
>   `vehicleId` is always blank.
> - **Review fixes.** A review found that branches meeting at a junction could swap or lose
>   trains (the soonest prediction there failed the head check against the other branch), and
>   that Poplar → Westferry looked like a way to Lewisham. On the 09:57 capture one train
>   changed: the Canning Town arrival at +901 s now ends the Stratford International train
>   (Star Lane +841 s, 60 s on) instead of the Bank train (East India +601 s, 300 s on). Counts
>   stayed at 44 trains and 43/44/40 matched between polls.
> - **Matching between polls.** TfL's DLR prediction ids name stations (45 ids, one per
>   station, the same every poll), so `match_trains` on them would pair any two trains passing
>   one station. DLR trains carry made-up keys instead (destination, station and 60 s time
>   window); 40 of 44 trains were found again between two live polls 30 s apart, so DLR trains
>   glide like the others. Unmatched ones (mostly where TfL's own times jump) appear in place.
> - **Placing and hover.** By time alone, like the rail lines. Hover shows "DLR", "To Beckton"
>   and the next stop; nothing in `tube_map` changed but tests.
> - **Re-baselined** (old → new, with reasons, in the build notes): stations and edges, complexes,
>   connectors, named stations, Bank and Stratford importance, strand counts and violations, and
>   the all-lines overlap budget 5.75 % → 6.4 % (the DLR runs beside the Elizabeth line and the
>   Jubilee near Stratford; a new test keeps 5.75 % for every other line).
> - **Not done:** where a train comes into a junction station from is guessed (`by_time` takes
>   any neighbour that isn't its next stop), as for the rail lines. The one-name-per-hub outcome
>   at Canary Wharf, Canning Town and Shadwell wants the user's eye.

**You'll see:** the DLR in turquoise with its trains, joined to the Tube at Bank, Stratford,
Canary Wharf and the rest; a "DLR" header in the panel.
**Learn:** rebuilding identity from data that has none · checking an assumption (stable ids) against
live data before relying on it.

**Files:**
- Create: `crates/tube_core/src/trains/dlr.rs`; fixtures `route_dlr_{inbound,outbound}.json`,
  `arrivals_dlr.json`, `arrivals_dlr_poll{1,2}.json`
- Modify: `crates/tube_core/src/{line.rs, network.rs, osm.rs, tfl.rs, names.rs, trains.rs, lib.rs, strands/mod.rs, strands/layout.rs, bin/build_network.rs}`
- Modify: `crates/tube_map/src/{panel.rs, hover.rs}` (tests only)
- Regenerate: `data/network.json`, `data/osm/routes.json`

**Interfaces (as built):**
- `Line::Dlr`, `Mode::Dlr`, `Mode::osm_network`, `Line::osm_ref -> Option<&str>`.
- `DLR_ONE_WAY: [(&str, &str); 2]`, `DLR_NO_THROUGH: [(&str, &str, &str); 25]`; DLR
  `Train::vehicle_id` is `dlr:<destination>:<first stop>`, `:2` after it for a second train
  starting there.

- [ ] **Step 1: Write the failing tests:**

  | Test | Input | Assert |
  |---|---|---|
  | `dlr_route_has_45_stations_and_6_ends` | DLR route sequences | 45 stations, 47 edges, 6 ends |
  | `dlr_trains_follow_arrival_times` | Bank trains at Elverson Road, Deptford Bridge, Greenwich | 2 trains; the later one reaches Greenwich after the other |
  | `dlr_delta_junction_runs_one_way` | Canary Wharf → Westferry and back | via West India Quay to Bank, straight to Lewisham |
  | `dlr_trains_are_matched_by_their_own_keys` | the same train 30 s on | found again; two trains at one station aren't |
  | `dlr_prediction_ids_name_stations` | two live polls | 45 ids, one per station, the same in both |
  | `dlr_capture_builds_whole_trains` | 255 live predictions | 44 trains, adjacent stops 30–300 s apart, all placed |
  | `dlr_trains_are_found_again_in_the_next_poll` | two live polls 30 s apart | 40 of 44 matched, same destination |
  | `dlr_train_reads_as_dlr` | hover a DLR train | "DLR", "Beckton", "Custom House (for ExCel) · 1 min" |

- [ ] **Step 2: Run them.** Run: `cargo test --workspace` — Expected: FAIL.
- [ ] **Step 3: Implement**, re-baselining pinned counts with the reason for each change.
- [ ] **Step 4: Run them.** Expected: PASS.
- [ ] **Step 5: Look.** Run: `cargo run -p tube_map` — Expected: DLR trains moving on every
  branch, gliding from poll to poll; Bank, Stratford and Canary Wharf joined by connectors; a
  "DLR" header in the panel.
- [ ] **Step 6: Commit.** `git commit -m "feat: the DLR"`

---

### Task M13: Follow a train

> **As built.** The spec's "Following a train" section is the reference. Claude implemented it
> (2026-12-27).
> - **Core.** `tube_core::follow` has two window-free types. `Follow` holds the last seen `Train`,
>   its index in the current list and how many polls it has been missing; `Follow::poll` takes the
>   pairs `apply_live` already gets from `match_trains`. `Chase` takes the train's distance from the
>   middle and the time, and returns a whole-pixel pan or nothing.
> - **Camera.** `MapView::tick`, called by the animator, replaces the check in `live.rs`: chase the
>   train, else redraw if a train moves, the tooltip changed or the card changed. The loop always
>   ticks, so an ease goes on when no train moves. A chase that can't see its train (missing, not
>   placed, window hidden) is reset, so every return starts with an ease; no other code handles it.
> - **Clicks.** `Drag` gained the slop. `Press` counts presses at one spot, because the second
>   release of a double-click would otherwise hit empty map: the train clicked first has moved
>   towards the middle by then. A run that starts on the card resets it, so double-clicking "×"
>   doesn't zoom the map behind; a run that starts on the map goes on over the card its first click
>   showed. The press that brings the window to the front (`first_mouse`) is no click.
> - **Hover.** `Hover::under` is the hit-test both hover and clicks use; it answers `Train`,
>   `Station`, `Empty`, or `None` off the visible map (status bar and card included). `refresh` also
>   reports when the pointer moves onto or off a train, for the pointing hand.
> - **Look.** `trains_layer::paint` takes the followed index; `Theme` gains `follow_ring` and
>   `follow_halo`. The card has a fixed size so hover knows what it covers.
> - **Esc** is bound to a general `Dismiss` action, which passes the key on when there's nothing to
>   close, so M14 can close its board with it.
> - **Not done:** nothing has been checked by eye yet (step 5). GPUI's own test windows aren't set
>   up in this repo, so the wiring in `MapView` between the tested parts has no tests.

**You'll see:** click a train and the map glides to it and stays with it, ringed, with a card at the
top left; Esc, a drag or a click on empty map lets go.
**Learn:** telling a click from a drag · moving a view from a timer and why not in `render` · covering
part of a view with `occlude`.
**Read:** `crates/gpui/src/window.rs` (`invalidate_view`, `HitboxBehavior`).

**Files:**
- Create: `crates/tube_core/src/follow.rs` (unit tests inside)
- Modify: `crates/tube_core/src/lib.rs`
- Modify: `crates/tube_map/src/{map_view.rs, live.rs, hover.rs, trains_layer.rs, overlay.rs, network_layer.rs}`

**Interfaces (as built):**
- `Follow::{new(index, Train), train, index, poll(&[Train], &[(usize, usize)]) -> bool}`;
  `Chase::{hold, step(ScreenPx, Timestamp) -> Option<(f64, f64)>}`; `FOLLOW_MAX_MISSES`,
  `CHASE_EASE_S`, `CHASE_JUMP_PX`.
- `Hover::{under, over_train, set_followed}`, `hover::{Under, FollowCard, NextStop, follow_card}`,
  `MapView::{tick, stop_following, press_card, close_card}`.

- [x] **Step 1: Write the tests:**

  | Test | Input | Assert |
  |---|---|---|
  | `followed_train_is_carried_to_its_new_place_in_the_list` | the train at another index | followed there, details updated |
  | `missing_train_is_kept_and_found_again` | gone for 2 polls, then back | found; the count starts again |
  | `missing_train_is_given_up_after_three_polls` | 3 polls without it | stops on the third |
  | `missing_train_never_takes_a_train_that_continues_another` | an id shared with a paired train | still missing |
  | `chase_eases_to_the_middle_then_rests` | 360 px off | ever closer, there by 0.5 s, then still |
  | `locked_chase_moves_only_when_a_pixel_is_due` | ¼ px a frame on both axes | 25 moves in 100 frames |
  | `jump_is_eased_and_a_small_move_is_not` | 400 px; 15 px | eased; followed at once |
  | `held_or_stalled_chase_eases_instead_of_leaping` | a hold; an hour between steps | eases from where it is |
  | `small_wobble_is_a_click_and_does_not_pan` | moves of exactly 4 px | a click, no pan |
  | `passing_the_slop_pans_the_whole_way_once_and_is_no_click` | 3 px, then 5 px | no pan, then 5 px |
  | `only_the_first_press_of_a_run_can_be_a_click` | presses 1, 2, 3 | click, zoom, nothing |
  | `double_click_on_a_train_the_follow_card_then_covers_still_zooms` | press 1 on the map, 2 and 3 on the card | click, zoom, nothing; "×" ignored |
  | `press_that_brings_the_window_to_the_front_is_no_click` | an activating press, then a second | no click, then click and zoom |
  | `scrolls_zoom_pan_or_do_nothing` | a trackpad scroll by 0 | nothing |
  | `followed_train_stays_in_the_middle_as_it_moves_and_the_map_zooms` | 33 s of a District train, zoomed halfway | under 1 px off; fewer moves than frames |
  | `followed_train_has_a_pointing_hand_but_no_tooltip` | hover it | a hand, no tooltip |
  | `follow_card_counts_down_and_says_when_it_waits` | 0, 5 and 60 s on; missing | "2 min", the same, "1 min"; waiting |
  | `followed_train_is_painted_last` | 3 trains | the followed one last |

- [x] **Step 2: Implement.**
- [x] **Step 3: Run them.** Run: `cargo test --workspace` — Expected: PASS.
- [x] **Step 4: Definition of done checks** (fmt, clippy, tests).
- [ ] **Step 5: Look.** Run: `cargo run -p tube_map` — Expected: a clicked train glides to the middle in
  under half a second and stays there at every zoom; the ring reads in light and dark mode, map on
  and off; the card counts down; Esc, "×", `0`, a drag, a two-finger scroll and a click on empty map
  each let go; a click on a station or a rest of two fingers on the trackpad doesn't; double-click
  on a train follows and zooms.
- [ ] **Step 6: Commit.** `git commit -m "feat: follow a train"`

---

## Final verification (end to end)

- [ ] The "Definition of done" checks pass, and a final pass over the Rust guidelines checklist finds
  nothing left (every public item documented and `Debug`, no bare `#[allow]`, no undocumented numbers).
- [ ] Run `cargo run -p tube_map` for ~10 minutes at a busy time; compare a few trains with TfL's own
  station arrival boards — a dot reaches a station about when the board says "due".
- [ ] Zoom into Embankment: Circle and District run side by side along the real curve of the track,
  each train on its own strand.
- [ ] Activity Monitor: CPU low while animating, near zero minimised; network: at most 3 TfL requests a
  minute, no tile requests outside the viewport.
- [ ] Credits visible: "Powered by TfL Open Data" (with the OS / Geomni lines) and
  "© OpenStreetMap contributors".
