//! Error types, one per situation (M-ERRORS-CANONICAL-STRUCTS).

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;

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
