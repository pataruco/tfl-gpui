//! OpenStreetMap street tiles (M11): where they come from, how long they stay fresh, a disk
//! cache, a polite fetch queue and a small LRU for decoded images.
//!
//! OSM's tile policy (operations.osmfoundation.org/policies/tiles) shapes all of it: one
//! distinct User-Agent, no Referer, cache headers honoured, conditional requests for stale
//! tiles, and only the tiles the user is looking at.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::Hash;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use jiff::fmt::rfc2822::DateTimeParser;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::error::TileError;
use crate::geo::TileId;

/// Where tiles come from. OSM asks apps to use exactly this host; the old `a.`/`b.`/`c.`
/// subdomains may go away without notice.
pub const TILE_URL: &str = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";

/// Most tile requests in flight at once. OSM's policy names no number; four is modest for a
/// person panning a map, and one connection each keeps HTTP/1.1 from queueing.
pub const MAX_IN_FLIGHT: usize = 4;

/// How long a tile stays fresh when the server sends no cache headers: the policy's minimum.
pub const DEFAULT_TILE_LIFETIME: SignedDuration = SignedDuration::from_hours(7 * 24);

/// First wait before asking again for a tile that failed; it doubles with each failure.
pub const BACKOFF_START: Duration = Duration::from_secs(30);

/// Longest wait before asking again for a tile that keeps failing, and the longest the whole
/// queue pauses on its own after the server says it's busy.
pub const BACKOFF_MAX: Duration = Duration::from_mins(10);

/// Longest `Retry-After` honoured; a longer one is cut to this.
pub const RETRY_AFTER_MAX: Duration = Duration::from_hours(1);

/// A disk entry this long past its expiry is deleted at start-up: a revisit after that long
/// would likely get a new tile anyway.
pub const PRUNE_EXPIRED_AFTER: SignedDuration = SignedDuration::from_hours(30 * 24);

/// Size the disk cache is trimmed to at start-up, oldest tiles first: about 4,000 tiles.
pub const DISK_CACHE_MAX_BYTES: u64 = 200 * 1024 * 1024;

/// Longest a tile request may take before it gives up its slot in the queue.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Every PNG file starts with these 8 bytes.
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// First bytes of a disk cache entry; a new layout gets a new number.
const ENTRY_MAGIC: &[u8; 8] = b"OSMTILE1";

/// Bytes before an entry's metadata: [`ENTRY_MAGIC`] and the metadata's length.
const HEADER_LEN: usize = ENTRY_MAGIC.len() + 4;

/// Largest metadata an entry may claim; anything bigger means the file is damaged.
const MAX_META_LEN: usize = 64 * 1024;

/// A temporary file older than this was left by a crash and is deleted by
/// [`DiskCache::prune`].
const LEFTOVER_TEMP_AGE: Duration = Duration::from_hours(1);

/// Returns the URL of `tile`.
#[must_use]
pub fn tile_url(tile: TileId) -> String {
    TILE_URL
        .replace("{z}", &tile.z.to_string())
        .replace("{x}", &tile.x.to_string())
        .replace("{y}", &tile.y.to_string())
}

/// When a tile was fetched, until when it's fresh, and what to send to check it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileMeta {
    /// When the tile was fetched or last confirmed unchanged.
    pub fetched_at: Timestamp,
    /// When it goes stale, already worked out from the cache headers.
    pub expires_at: Timestamp,
    /// The server's `ETag`, sent back as `If-None-Match`.
    pub etag: Option<String>,
    /// The server's `Last-Modified`, sent back as `If-Modified-Since`. OSM doesn't send one.
    pub last_modified: Option<String>,
}

impl TileMeta {
    /// Works out a tile's metadata from response `headers` received at `now`. Header names
    /// are matched in any case.
    ///
    /// The expiry comes from the first rule that applies (RFC 9111):
    /// 1. `Cache-Control: max-age` less the `Age` the response already has, never below zero
    ///    (`no-cache` and `no-store` count as zero);
    /// 2. `Expires`, moved onto our clock as `now + (Expires − Date)` when `Date` is sent; an
    ///    `Expires` that can't be read means already expired;
    /// 3. [`DEFAULT_TILE_LIFETIME`] after `now`.
    ///
    /// A short expiry is never raised.
    pub fn from_headers<'a>(
        headers: impl IntoIterator<Item = (&'a str, &'a str)>,
        now: Timestamp,
    ) -> Self {
        let headers = Headers::collect(headers);
        let expires_at = if let Some(max_age) = headers.max_age() {
            let left = max_age.saturating_sub(headers.age().unwrap_or(0));
            add_secs(now, left)
        } else if let Some(expires) = headers.expires {
            match (
                parse_http_date(expires),
                headers.date.and_then(parse_http_date),
            ) {
                (Some(expires), Some(date)) => {
                    let left = expires.duration_since(date).max(SignedDuration::ZERO);
                    now.checked_add(left).unwrap_or(Timestamp::MAX)
                }
                (Some(expires), None) => expires,
                (None, _) => now,
            }
        } else {
            now.checked_add(DEFAULT_TILE_LIFETIME)
                .unwrap_or(Timestamp::MAX)
        };
        Self {
            fetched_at: now,
            expires_at,
            etag: headers.etag.map(str::to_owned),
            last_modified: headers.last_modified.map(str::to_owned),
        }
    }

    /// The metadata after a `304 Not Modified` with `headers` at `now`: a new expiry, keeping
    /// this tile's validators where the 304 leaves them out.
    #[must_use]
    pub fn revalidated<'a>(
        &self,
        headers: impl IntoIterator<Item = (&'a str, &'a str)>,
        now: Timestamp,
    ) -> Self {
        let mut meta = Self::from_headers(headers, now);
        if meta.etag.is_none() {
            meta.etag.clone_from(&self.etag);
        }
        if meta.last_modified.is_none() {
            meta.last_modified.clone_from(&self.last_modified);
        }
        meta
    }
}

/// The response headers the freshness rules read.
#[derive(Debug, Default)]
struct Headers<'a> {
    cache_control: Vec<&'a str>,
    age: Option<&'a str>,
    expires: Option<&'a str>,
    date: Option<&'a str>,
    etag: Option<&'a str>,
    last_modified: Option<&'a str>,
}

impl<'a> Headers<'a> {
    fn collect(headers: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut found = Self::default();
        for (name, value) in headers {
            let value = value.trim();
            let slot = match name.to_ascii_lowercase().as_str() {
                "cache-control" => {
                    found.cache_control.push(value);
                    continue;
                }
                "age" => &mut found.age,
                "expires" => &mut found.expires,
                "date" => &mut found.date,
                "etag" => &mut found.etag,
                "last-modified" => &mut found.last_modified,
                _ => continue,
            };
            slot.get_or_insert(value);
        }
        found
    }

    /// `max-age` in seconds, or 0 for `no-cache` / `no-store`.
    fn max_age(&self) -> Option<u64> {
        let directives = self
            .cache_control
            .iter()
            .flat_map(|value| value.split(','))
            .map(str::trim);
        let mut max_age = None;
        for directive in directives {
            let (name, value) = directive.split_once('=').unwrap_or((directive, ""));
            let name = name.trim();
            if name.eq_ignore_ascii_case("max-age") {
                if let Ok(secs) = value.trim().trim_matches('"').parse::<u64>() {
                    max_age.get_or_insert(secs);
                }
            } else if name.eq_ignore_ascii_case("no-cache") || name.eq_ignore_ascii_case("no-store")
            {
                return Some(0);
            }
        }
        max_age
    }

    fn age(&self) -> Option<u64> {
        self.age.and_then(|age| age.parse().ok())
    }
}

/// `now` plus `secs` seconds, or the latest time there is.
fn add_secs(now: Timestamp, secs: u64) -> Timestamp {
    let secs = i64::try_from(secs).unwrap_or(i64::MAX);
    now.checked_add(SignedDuration::from_secs(secs))
        .unwrap_or(Timestamp::MAX)
}

/// How long a `Retry-After` header with `value`, received at `now`, asks us to wait: either
/// whole seconds or an HTTP date. `None` if it can't be read; a date already past gives zero.
#[must_use]
pub fn parse_retry_after(value: &str, now: Timestamp) -> Option<Duration> {
    let value = value.trim();
    if let Ok(secs) = value.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let at = parse_http_date(value)?;
    Some(at.duration_since(now).try_into().unwrap_or(Duration::ZERO))
}

/// Parses an HTTP date such as `Sat, 19 Dec 2026 14:15:02 GMT`.
fn parse_http_date(text: &str) -> Option<Timestamp> {
    static PARSER: DateTimeParser = DateTimeParser::new();
    PARSER.parse_timestamp(text).ok()
}

/// Whether a cached tile can be drawn without asking the server again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    /// Still within its lifetime.
    Fresh,
    /// Past it: draw it, but check it with a conditional request.
    Stale,
}

/// Whether the tile `meta` describes is fresh at `now`.
#[must_use]
pub fn freshness(meta: &TileMeta, now: Timestamp) -> Freshness {
    if now < meta.expires_at {
        Freshness::Fresh
    } else {
        Freshness::Stale
    }
}

/// Tiles on disk, one file each at `{dir}/{z}/{x}/{y}.tile`.
///
/// A file holds a short header, the metadata as JSON, then the PNG. It's written to a unique
/// temporary name and renamed into place, so a crash or two writers at once never leave a
/// half-written entry. Anything that can't be read back is treated as missing and deleted.
#[derive(Debug, Clone)]
pub struct DiskCache {
    dir: PathBuf,
}

/// What [`DiskCache::prune`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pruned {
    /// Entries (and leftover temporary files) deleted.
    pub removed: usize,
    /// Bytes of the entries kept.
    pub kept_bytes: u64,
}

impl DiskCache {
    /// Creates a cache in `dir`. Nothing is created on disk until the first [`DiskCache::put`].
    #[must_use]
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The file `tile` is stored in.
    #[must_use]
    pub fn path(&self, tile: TileId) -> PathBuf {
        self.dir
            .join(tile.z.to_string())
            .join(tile.x.to_string())
            .join(format!("{}.tile", tile.y))
    }

    /// Reads `tile`'s PNG and metadata, or `None` if it isn't cached. An entry that can't be
    /// read back whole is deleted and counts as missing.
    #[must_use]
    pub fn get(&self, tile: TileId) -> Option<(Vec<u8>, TileMeta)> {
        let path = self.path(tile);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
            Err(e) => {
                tracing::debug!("couldn't read cached tile {tile}: {e}");
                return None;
            }
        };
        let entry = decode_entry(&bytes);
        if entry.is_none() {
            tracing::debug!("deleting damaged cached tile {tile}");
            // Another writer may already have replaced it; either way it's gone or good.
            let _ = fs::remove_file(&path);
        }
        entry
    }

    /// Stores `png` and `meta` for `tile`, replacing what was there.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the directory or file couldn't be written.
    pub fn put(&self, tile: TileId, png: &[u8], meta: &TileMeta) -> io::Result<()> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let path = self.path(tile);
        let dir = path.parent().unwrap_or(&self.dir);
        fs::create_dir_all(dir)?;
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".{}.{}.{n}.tmp", tile.y, std::process::id()));
        let written = write_entry(&temp, png, meta).and_then(|()| fs::rename(&temp, &path));
        if written.is_err() {
            let _ = fs::remove_file(&temp);
        }
        written
    }

    /// Deletes `tile`'s entry, such as one whose PNG wouldn't decode. A missing entry is fine.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the file exists but couldn't be deleted.
    pub fn remove(&self, tile: TileId) -> io::Result<()> {
        match fs::remove_file(self.path(tile)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Deletes entries that expired more than [`PRUNE_EXPIRED_AFTER`] before `now`, damaged
    /// entries and leftover temporary files, then the entries fetched longest ago until the
    /// rest fit in `max_bytes`. Meant to run once at start-up, off the UI thread.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the cache directory exists but can't be listed.
    pub fn prune(&self, now: Timestamp, max_bytes: u64) -> io::Result<Pruned> {
        let mut pruned = Pruned::default();
        let mut kept = Vec::new();
        let zooms = match fs::read_dir(&self.dir) {
            Ok(zooms) => zooms,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(pruned),
            Err(e) => return Err(e),
        };
        let cutoff = now
            .checked_sub(PRUNE_EXPIRED_AFTER)
            .unwrap_or(Timestamp::MIN);
        let files = zooms
            .flatten()
            .filter_map(|z| fs::read_dir(z.path()).ok())
            .flat_map(Iterator::flatten)
            .filter_map(|x| fs::read_dir(x.path()).ok())
            .flat_map(Iterator::flatten);
        for file in files {
            let path = file.path();
            let Ok(info) = file.metadata() else { continue };
            let name = file.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".tmp") {
                let old = info
                    .modified()
                    .ok()
                    .and_then(|at| SystemTime::now().duration_since(at).ok())
                    .is_some_and(|age| age > LEFTOVER_TEMP_AGE);
                if old && fs::remove_file(&path).is_ok() {
                    pruned.removed += 1;
                }
                continue;
            }
            if !name.ends_with(".tile") {
                continue;
            }
            match read_meta(&path) {
                Some(meta) if meta.expires_at >= cutoff => {
                    kept.push((meta.fetched_at, info.len(), path));
                }
                _ => {
                    if fs::remove_file(&path).is_ok() {
                        pruned.removed += 1;
                    }
                }
            }
        }
        // Newest first; drop from the end once over the cap.
        kept.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        for (_, len, path) in kept {
            if pruned.kept_bytes.saturating_add(len) <= max_bytes {
                pruned.kept_bytes += len;
            } else if fs::remove_file(&path).is_ok() {
                pruned.removed += 1;
            } else {
                pruned.kept_bytes += len;
            }
        }
        Ok(pruned)
    }
}

/// Writes one cache entry to `path`.
fn write_entry(path: &Path, png: &[u8], meta: &TileMeta) -> io::Result<()> {
    let json = serde_json::to_vec(meta).map_err(io::Error::other)?;
    let len = u32::try_from(json.len()).map_err(io::Error::other)?;
    let mut file = fs::File::create(path)?;
    file.write_all(ENTRY_MAGIC)?;
    file.write_all(&len.to_le_bytes())?;
    file.write_all(&json)?;
    file.write_all(png)?;
    file.flush()
}

/// Splits a cache entry into its PNG and metadata, or `None` if it's damaged.
fn decode_entry(bytes: &[u8]) -> Option<(Vec<u8>, TileMeta)> {
    let len = meta_len(bytes.get(..HEADER_LEN)?)?;
    let json = bytes.get(HEADER_LEN..HEADER_LEN + len)?;
    let meta = serde_json::from_slice(json).ok()?;
    let png = bytes.get(HEADER_LEN + len..)?;
    png.starts_with(PNG_SIGNATURE).then(|| (png.to_vec(), meta))
}

/// The metadata length an entry's header claims, or `None` if it isn't an entry header.
fn meta_len(header: &[u8]) -> Option<usize> {
    let (magic, len) = header.split_at_checked(ENTRY_MAGIC.len())?;
    if magic != ENTRY_MAGIC {
        return None;
    }
    let len = u32::from_le_bytes(len.try_into().ok()?);
    let len = usize::try_from(len).ok()?;
    (len <= MAX_META_LEN).then_some(len)
}

/// Reads only the metadata of the entry at `path`.
fn read_meta(path: &Path) -> Option<TileMeta> {
    let mut file = fs::File::open(path).ok()?;
    let mut header = [0; HEADER_LEN];
    file.read_exact(&mut header).ok()?;
    let mut json = vec![0; meta_len(&header)?];
    file.read_exact(&mut json).ok()?;
    serde_json::from_slice(&json).ok()
}

/// Whether `bytes` start like a PNG file.
#[must_use]
pub fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(PNG_SIGNATURE)
}

/// What a tile request returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchResult {
    /// A new PNG and its metadata.
    New(Vec<u8>, TileMeta),
    /// `304 Not Modified`: the cached PNG is still good, with this refreshed metadata.
    NotModified(TileMeta),
}

/// A blocking client for OpenStreetMap's tile server.
///
/// One long-lived connection pool with room for [`MAX_IN_FLIGHT`] connections; no Referer and
/// no `Cache-Control` request headers, as the tile policy asks. Cheap to clone; clones share
/// the pool.
#[derive(Debug, Clone)]
pub struct TileClient {
    agent: ureq::Agent,
}

impl TileClient {
    /// Creates a client that identifies itself as `user_agent`.
    #[must_use]
    pub fn new(user_agent: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .user_agent(user_agent)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .max_idle_connections_per_host(MAX_IN_FLIGHT)
            // Error statuses come back as responses, so `Retry-After` can be read.
            .http_status_as_error(false)
            .build()
            .into();
        Self { agent }
    }

    /// Fetches `tile`. With `cached` metadata it asks only for changes (`If-None-Match`, and
    /// `If-Modified-Since` if a `Last-Modified` was stored).
    ///
    /// # Errors
    ///
    /// Returns a [`TileError`] if the request fails, the server answers with a non-2xx status
    /// other than 304 (with its `Retry-After`, if sent), or the body isn't a PNG.
    pub fn fetch(&self, tile: TileId, cached: Option<&TileMeta>) -> Result<FetchResult, TileError> {
        let url = tile_url(tile);
        let mut request = self.agent.get(&url);
        if let Some(meta) = cached {
            if let Some(etag) = &meta.etag {
                request = request.header("If-None-Match", etag);
            }
            if let Some(modified) = &meta.last_modified {
                request = request.header("If-Modified-Since", modified);
            }
        }
        let mut response = request.call().map_err(|e| TileError::http(&url, e))?;
        let now = Timestamp::now();
        let status = response.status().as_u16();
        if !(200..300).contains(&status) && status != 304 {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| parse_retry_after(value, now));
            return Err(TileError::bad_status(&url, status, retry_after));
        }
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| Some((name.as_str(), value.to_str().ok()?)));
        // ureq hands back a 304 as a success with an empty body.
        if status == 304 {
            let meta = match cached {
                Some(old) => old.revalidated(headers, now),
                None => TileMeta::from_headers(headers, now),
            };
            return Ok(FetchResult::NotModified(meta));
        }
        let meta = TileMeta::from_headers(headers, now);
        let png = response
            .body_mut()
            .read_to_vec()
            .map_err(|e| TileError::http(&url, e))?;
        if !is_png(&png) {
            return Err(TileError::not_png(&url));
        }
        Ok(FetchResult::New(png, meta))
    }
}

/// How a tile job ended, as far as the [`FetchQueue`] cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchOutcome {
    /// The tile is drawn: from disk, from the server, or confirmed unchanged.
    Loaded,
    /// It couldn't be had: a network error, a bad status or a damaged image. It waits before
    /// it's tried again.
    Failed,
    /// The server refused this app (403 Forbidden or 418): fetching stops for the session.
    Blocked,
}

impl FetchOutcome {
    /// The outcome of a request that failed with HTTP `status`, if it got that far.
    #[must_use]
    pub fn failed(status: Option<u16>) -> Self {
        match status {
            Some(403 | 418) => Self::Blocked,
            _ => Self::Failed,
        }
    }
}

/// Which tile to load next: the visible ones, centre first, at most [`MAX_IN_FLIGHT`] at a
/// time, with failed tiles waiting longer each time.
///
/// It only decides; the caller runs each job and reports back with [`FetchQueue::done`]. A job
/// once started is never cancelled, so the in-flight count is the real number of requests.
///
/// When the server says it's busy ([`FetchQueue::back_off`]) the whole queue stops asking it
/// for a while, not only for the tile that failed: jobs still start, but they read from disk
/// only, as when [`FetchQueue::halted`].
#[derive(Debug, Default)]
pub struct FetchQueue {
    wanted: Vec<TileId>,
    in_flight: HashSet<TileId>,
    failures: HashMap<TileId, Failure>,
    halted: bool,
    /// The queue-wide pause after the server said it's busy, if there's been one.
    paused: Option<Failure>,
}

/// A tile that failed: how long it waited last time, and when it may be tried again.
#[derive(Debug, Clone, Copy)]
struct Failure {
    wait: Duration,
    retry_at: Instant,
}

impl FetchQueue {
    /// Sets the tiles wanted now, in the order to load them. Tiles no longer wanted are never
    /// started; jobs already running carry on.
    pub fn set_wanted(&mut self, wanted: Vec<TileId>) {
        self.wanted = wanted;
    }

    /// The tiles wanted now.
    #[must_use]
    pub fn wanted(&self) -> &[TileId] {
        &self.wanted
    }

    /// Starts the next tile to load at `now`, if a slot is free: the first wanted tile that
    /// isn't `loaded`, in flight, or waiting after a failure.
    pub fn next(&mut self, now: Instant, loaded: impl Fn(TileId) -> bool) -> Option<TileId> {
        if self.in_flight.len() >= MAX_IN_FLIGHT {
            return None;
        }
        let tile = self.wanted.iter().copied().find(|&tile| {
            !self.in_flight.contains(&tile)
                && !loaded(tile)
                && self.failures.get(&tile).is_none_or(|f| f.retry_at <= now)
        })?;
        self.in_flight.insert(tile);
        Some(tile)
    }

    /// Records that the job for `tile` ended at `now` with `outcome`, freeing its slot.
    pub fn done(&mut self, tile: TileId, outcome: FetchOutcome, now: Instant) {
        self.in_flight.remove(&tile);
        if outcome == FetchOutcome::Loaded {
            self.failures.remove(&tile);
            // A success after the pause is over: the next pause starts short again.
            if self.paused.is_some_and(|p| p.retry_at <= now) {
                self.paused = None;
            }
            return;
        }
        if outcome == FetchOutcome::Blocked {
            self.halted = true;
        }
        let wait = self
            .failures
            .get(&tile)
            .map_or(BACKOFF_START, |f| (f.wait * 2).min(BACKOFF_MAX));
        self.failures.insert(
            tile,
            Failure {
                wait,
                retry_at: now + wait,
            },
        );
    }

    /// Pauses all requests to the server from `now`, after it answered busy (429 or 5xx) or
    /// couldn't be reached. The pause is [`BACKOFF_START`], doubling with each pause in a row up
    /// to [`BACKOFF_MAX`], or the server's `retry_after` (up to [`RETRY_AFTER_MAX`]) if that's
    /// longer. A pause already running is never cut short, and several busy answers during one
    /// pause (the other jobs in flight) count as one.
    pub fn back_off(&mut self, now: Instant, retry_after: Option<Duration>) {
        let wait = match self.paused {
            None => BACKOFF_START,
            Some(p) if p.retry_at > now => p.wait,
            Some(p) => (p.wait * 2).min(BACKOFF_MAX),
        };
        let asked = retry_after.unwrap_or(Duration::ZERO).min(RETRY_AFTER_MAX);
        let retry_at = now + wait.max(asked);
        let retry_at = self.paused.map_or(retry_at, |p| p.retry_at.max(retry_at));
        self.paused = Some(Failure { wait, retry_at });
    }

    /// Whether a job may ask the server at `now`: fetching isn't halted or paused. A job that
    /// may not reads from disk only.
    #[must_use]
    pub fn may_fetch(&self, now: Instant) -> bool {
        !self.halted && self.paused.is_none_or(|p| p.retry_at <= now)
    }

    /// How many jobs are running.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.in_flight.len()
    }

    /// Whether the server refused this app. Jobs still read tiles from disk, but must not ask
    /// the server for the rest of the session.
    #[must_use]
    pub fn halted(&self) -> bool {
        self.halted
    }
}

/// A least-recently-used map that holds about `capacity` entries.
///
/// Small and simple: eviction scans every entry, which is fine for the 100 or so decoded tiles
/// it's used for.
#[derive(Debug)]
pub struct Lru<K, V> {
    capacity: usize,
    clock: u64,
    entries: HashMap<K, (u64, V)>,
}

impl<K: Copy + Eq + Hash, V> Lru<K, V> {
    /// Creates an empty map that keeps `capacity` entries.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            clock: 0,
            entries: HashMap::new(),
        }
    }

    /// How many entries it holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether it holds nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether `key` is in the map, without counting as a use.
    #[must_use]
    pub fn contains(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    /// Returns the value for `key` and marks it as just used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        self.clock += 1;
        let entry = self.entries.get_mut(key)?;
        entry.0 = self.clock;
        Some(&entry.1)
    }

    /// Inserts `value` for `key` as just used, then evicts the least recently used entries
    /// that aren't `pinned` until it's back to its capacity. Returns what was evicted, and the
    /// old value for `key` if there was one, so the caller can free them.
    ///
    /// If too much is pinned it grows past its capacity rather than evict a pinned entry, and
    /// shrinks back on a later insert.
    pub fn insert(&mut self, key: K, value: V, pinned: impl Fn(&K) -> bool) -> Vec<(K, V)> {
        self.clock += 1;
        let mut evicted = Vec::new();
        if let Some((_, old)) = self.entries.insert(key, (self.clock, value)) {
            evicted.push((key, old));
        }
        while self.entries.len() > self.capacity {
            let oldest = self
                .entries
                .iter()
                .filter(|(k, _)| **k != key && !pinned(k))
                .min_by_key(|(_, (used, _))| *used)
                .map(|(k, _)| *k);
            let Some(oldest) = oldest else { break };
            if let Some((_, value)) = self.entries.remove(&oldest) {
                evicted.push((oldest, value));
            }
        }
        evicted
    }
}
