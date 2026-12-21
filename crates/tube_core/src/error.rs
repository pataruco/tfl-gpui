//! Error types, one per situation (M-ERRORS-CANONICAL-STRUCTS).

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;
use std::time::Duration;

/// Reading or parsing local data failed: JSON text, a fixture, or `network.json`.
#[derive(Debug)]
pub struct DataError {
    what: String,
    kind: DataErrorKind,
    backtrace: Backtrace,
}

#[derive(Debug)]
enum DataErrorKind {
    Io(std::io::Error),
    Json(serde_json::Error),
}

impl DataError {
    pub(crate) fn io(what: impl Into<String>, source: std::io::Error) -> Self {
        Self {
            what: what.into(),
            kind: DataErrorKind::Io(source),
            backtrace: Backtrace::capture(),
        }
    }

    pub(crate) fn json(what: impl Into<String>, source: serde_json::Error) -> Self {
        Self {
            what: what.into(),
            kind: DataErrorKind::Json(source),
            backtrace: Backtrace::capture(),
        }
    }

    /// Returns `true` if a file couldn't be read or written.
    #[must_use]
    pub fn is_io(&self) -> bool {
        matches!(self.kind, DataErrorKind::Io(_))
    }

    /// Returns `true` if the text wasn't the JSON we expected.
    #[must_use]
    pub fn is_json(&self) -> bool {
        matches!(self.kind, DataErrorKind::Json(_))
    }

    /// Returns the backtrace captured where the error happened (set `RUST_BACKTRACE=1`).
    #[must_use]
    pub fn backtrace(&self) -> &Backtrace {
        &self.backtrace
    }
}

impl fmt::Display for DataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            DataErrorKind::Io(_) => write!(f, "couldn't access {}", self.what),
            DataErrorKind::Json(_) => write!(f, "couldn't parse {}", self.what),
        }
    }
}

impl Error for DataError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.kind {
            DataErrorKind::Io(e) => Some(e),
            DataErrorKind::Json(e) => Some(e),
        }
    }
}

/// A request to the TfL Unified API failed.
///
/// The details live behind a `Box`: `ureq::Error` plus a `Backtrace` is over 130 bytes, and every
/// `Result` carrying the error inline would be that big too, even on the happy path.
#[derive(Debug)]
pub struct TflError(Box<TflErrorInner>);

#[derive(Debug)]
struct TflErrorInner {
    url: String,
    kind: TflErrorKind,
    backtrace: Backtrace,
}

#[derive(Debug)]
enum TflErrorKind {
    Http(ureq::Error),
    Json(serde_json::Error),
}

impl TflError {
    fn new(url: impl Into<String>, kind: TflErrorKind) -> Self {
        Self(Box::new(TflErrorInner {
            url: url.into(),
            kind,
            backtrace: Backtrace::capture(),
        }))
    }

    pub(crate) fn http(url: impl Into<String>, source: ureq::Error) -> Self {
        Self::new(url, TflErrorKind::Http(source))
    }

    pub(crate) fn json(url: impl Into<String>, source: serde_json::Error) -> Self {
        Self::new(url, TflErrorKind::Json(source))
    }

    /// Returns the URL that was requested, without the `app_key`.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.0.url
    }

    /// Returns `true` if the request failed: network trouble, a timeout, or a non-2xx status.
    #[must_use]
    pub fn is_http(&self) -> bool {
        matches!(self.0.kind, TflErrorKind::Http(_))
    }

    /// Returns `true` if TfL replied but the body wasn't the JSON we expected.
    #[must_use]
    pub fn is_json(&self) -> bool {
        matches!(self.0.kind, TflErrorKind::Json(_))
    }

    /// Returns the HTTP status if TfL answered with a non-2xx status, such as 429 when rate-limited.
    #[must_use]
    pub fn status(&self) -> Option<u16> {
        match self.0.kind {
            TflErrorKind::Http(ureq::Error::StatusCode(code)) => Some(code),
            _ => None,
        }
    }

    /// Returns the backtrace captured where the error happened (set `RUST_BACKTRACE=1`).
    #[must_use]
    pub fn backtrace(&self) -> &Backtrace {
        &self.0.backtrace
    }
}

impl fmt::Display for TflError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.kind {
            TflErrorKind::Http(_) => write!(f, "request to {} failed", self.0.url),
            TflErrorKind::Json(_) => write!(f, "unexpected response from {}", self.0.url),
        }
    }
}

impl Error for TflError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.0.kind {
            TflErrorKind::Http(e) => Some(e),
            TflErrorKind::Json(e) => Some(e),
        }
    }
}

/// Fetching a street-map tile from OpenStreetMap failed.
///
/// Boxed for the same reason as [`TflError`]: it keeps every `Result` small.
#[derive(Debug)]
pub struct TileError(Box<TileErrorInner>);

#[derive(Debug)]
struct TileErrorInner {
    url: String,
    kind: TileErrorKind,
    backtrace: Backtrace,
}

#[derive(Debug)]
enum TileErrorKind {
    Http(ureq::Error),
    /// A non-2xx status other than 304, with the `Retry-After` the server sent, if any.
    Status {
        code: u16,
        retry_after: Option<Duration>,
    },
    NotPng,
}

impl TileError {
    fn new(url: impl Into<String>, kind: TileErrorKind) -> Self {
        Self(Box::new(TileErrorInner {
            url: url.into(),
            kind,
            backtrace: Backtrace::capture(),
        }))
    }

    pub(crate) fn http(url: impl Into<String>, source: ureq::Error) -> Self {
        Self::new(url, TileErrorKind::Http(source))
    }

    pub(crate) fn bad_status(
        url: impl Into<String>,
        code: u16,
        retry_after: Option<Duration>,
    ) -> Self {
        Self::new(url, TileErrorKind::Status { code, retry_after })
    }

    pub(crate) fn not_png(url: impl Into<String>) -> Self {
        Self::new(url, TileErrorKind::NotPng)
    }

    /// Returns the tile's URL.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.0.url
    }

    /// Returns `true` if the request failed: network trouble, a timeout, or a non-2xx status.
    #[must_use]
    pub fn is_http(&self) -> bool {
        matches!(
            self.0.kind,
            TileErrorKind::Http(_) | TileErrorKind::Status { .. }
        )
    }

    /// Returns `true` if the server answered 200 but the body wasn't a PNG.
    #[must_use]
    pub fn is_not_png(&self) -> bool {
        matches!(self.0.kind, TileErrorKind::NotPng)
    }

    /// Returns the HTTP status if the server answered with a non-2xx status, such as 403 when
    /// it blocks this app or 429 when it's busy.
    #[must_use]
    pub fn status(&self) -> Option<u16> {
        match self.0.kind {
            TileErrorKind::Http(ureq::Error::StatusCode(code))
            | TileErrorKind::Status { code, .. } => Some(code),
            _ => None,
        }
    }

    /// Returns how long the server asked us to wait (`Retry-After`), if it said.
    #[must_use]
    pub fn retry_after(&self) -> Option<Duration> {
        match self.0.kind {
            TileErrorKind::Status { retry_after, .. } => retry_after,
            _ => None,
        }
    }

    /// Returns `true` if the server is likely overloaded or out of reach: a 429, a 5xx, or a
    /// request that got no answer. Then no tile should be asked for for a while.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        match self.0.kind {
            TileErrorKind::Http(ureq::Error::StatusCode(code))
            | TileErrorKind::Status { code, .. } => code == 429 || code >= 500,
            TileErrorKind::Http(_) => true,
            TileErrorKind::NotPng => false,
        }
    }

    /// Returns the backtrace captured where the error happened (set `RUST_BACKTRACE=1`).
    #[must_use]
    pub fn backtrace(&self) -> &Backtrace {
        &self.0.backtrace
    }
}

impl fmt::Display for TileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.kind {
            TileErrorKind::Http(_) => write!(f, "tile request to {} failed", self.0.url),
            TileErrorKind::Status { code, .. } => {
                write!(
                    f,
                    "tile request to {} failed with status {code}",
                    self.0.url
                )
            }
            TileErrorKind::NotPng => write!(f, "tile from {} isn't a PNG", self.0.url),
        }
    }
}

impl Error for TileError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.0.kind {
            TileErrorKind::Http(e) => Some(e),
            TileErrorKind::Status { .. } | TileErrorKind::NotPng => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://tile.openstreetmap.org/0/0/0.png";

    #[test]
    fn busy_statuses() {
        for code in [429, 500, 502, 503, 504] {
            let e = TileError::bad_status(URL, code, None);
            assert!(e.is_busy(), "{code} is busy");
            assert!(e.is_http());
            assert_eq!(e.status(), Some(code));
        }
        for code in [400, 403, 404, 418] {
            assert!(!TileError::bad_status(URL, code, None).is_busy(), "{code}");
        }
        assert!(TileError::http(URL, ureq::Error::ConnectionFailed).is_busy());
        assert!(TileError::http(URL, ureq::Error::StatusCode(503)).is_busy());
        assert!(!TileError::not_png(URL).is_busy());
    }

    #[test]
    fn retry_after_is_kept() {
        let wait = Duration::from_secs(120);
        let e = TileError::bad_status(URL, 429, Some(wait));
        assert_eq!(e.retry_after(), Some(wait));
        assert_eq!(e.status(), Some(429));
        assert_eq!(
            e.to_string(),
            format!("tile request to {URL} failed with status 429")
        );
        assert_eq!(TileError::not_png(URL).retry_after(), None);
    }
}
