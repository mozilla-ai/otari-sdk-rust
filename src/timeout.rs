//! SDK-enforced request timeouts.
//!
//! Nothing is bounded by default. [`crate::Otari::with_timeouts`] sets any of
//! four independent knobs:
//!
//! | knob | applies to | measured from, to |
//! |---|---|---|
//! | `connect` | every request | dial start, to TCP and TLS established |
//! | `total` | buffered (non-streaming) calls | request start, to body read and decoded |
//! | `headers` | streaming calls | request start, to status and headers received (defaults to `total`) |
//! | `idle` | streaming bodies | last received byte, to the next received byte |
//!
//! `total` never bounds a stream body; wrap the whole consumption in
//! `tokio::time::timeout` for a wall-clock limit on a stream. When a knob
//! fires the call fails with [`crate::OtariError::Timeout`], which names the
//! [`TimeoutPhase`] and the configured duration.

use std::fmt;
use std::future::Future;
use std::time::Duration;

use crate::error::{OtariError, Result};

/// The value of one timeout knob.
///
/// A [`Duration`] converts into [`Timeout::After`], so the [`Timeouts`] builder
/// methods accept either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Timeout {
    /// No SDK limit for this knob, overriding any earlier value.
    Disabled,
    /// Fail once this much time has passed. Must be greater than zero;
    /// [`crate::Otari::with_timeouts`] rejects a zero duration.
    After(Duration),
}

impl From<Duration> for Timeout {
    fn from(duration: Duration) -> Self {
        Self::After(duration)
    }
}

impl Timeout {
    const fn duration(self) -> Option<Duration> {
        match self {
            Self::Disabled => None,
            Self::After(d) => Some(d),
        }
    }
}

/// A set of timeout knobs, each one optional.
///
/// An unset knob leaves the client's current value in place when passed to
/// [`crate::Otari::with_timeouts`], [`Timeout::Disabled`] turns it off, and
/// [`Timeout::After`] sets it.
///
/// ```
/// use std::time::Duration;
/// use otari::{Timeout, Timeouts};
///
/// let timeouts = Timeouts::new()
///     .connect(Duration::from_secs(5))
///     .total(Duration::from_secs(60))
///     .idle(Duration::from_secs(60))
///     .headers(Timeout::Disabled);
/// # let _ = timeouts;
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Timeouts {
    connect: Option<Timeout>,
    total: Option<Timeout>,
    headers: Option<Timeout>,
    idle: Option<Timeout>,
}

impl Timeouts {
    /// A set with every knob unset.
    pub const fn new() -> Self {
        Self {
            connect: None,
            total: None,
            headers: None,
            idle: None,
        }
    }

    /// Limit how long establishing a connection (TCP and TLS) may take.
    ///
    /// The limit is part of the HTTP connection pool's configuration, so
    /// changing it with [`crate::Otari::with_timeouts`] builds a new pool and
    /// the returned client does not reuse the original's open connections.
    pub fn connect(mut self, timeout: impl Into<Timeout>) -> Self {
        self.connect = Some(timeout.into());
        self
    }

    /// Limit a buffered call from the moment it starts until its response
    /// body is read and decoded. Never applies to a stream body.
    pub fn total(mut self, timeout: impl Into<Timeout>) -> Self {
        self.total = Some(timeout.into());
        self
    }

    /// Limit how long a streaming call may wait for the response status and
    /// headers. When unset, the `total` value applies.
    pub fn headers(mut self, timeout: impl Into<Timeout>) -> Self {
        self.headers = Some(timeout.into());
        self
    }

    /// Limit the gap between two received chunks of a stream body. Any bytes
    /// reset it, including keepalive comments and `ping` events.
    pub fn idle(mut self, timeout: impl Into<Timeout>) -> Self {
        self.idle = Some(timeout.into());
        self
    }

    /// The `connect` knob, or `None` when unset.
    pub const fn connect_timeout(&self) -> Option<Timeout> {
        self.connect
    }

    /// The `total` knob, or `None` when unset.
    pub const fn total_timeout(&self) -> Option<Timeout> {
        self.total
    }

    /// The `headers` knob, or `None` when unset.
    pub const fn headers_timeout(&self) -> Option<Timeout> {
        self.headers
    }

    /// The `idle` knob, or `None` when unset.
    pub const fn idle_timeout(&self) -> Option<Timeout> {
        self.idle
    }

    /// Fail when any knob is a zero duration.
    pub(crate) fn validate(&self) -> Result<()> {
        for (name, knob) in [
            ("connect", self.connect),
            ("total", self.total),
            ("headers", self.headers),
            ("idle", self.idle),
        ] {
            if knob == Some(Timeout::After(Duration::ZERO)) {
                return Err(OtariError::invalid_request(format!(
                    "the {name} timeout must be greater than zero; \
                     use Timeout::Disabled to turn it off"
                )));
            }
        }
        Ok(())
    }

    /// Overlay `other` on `self`, field by field: a field set in `other` wins.
    pub(crate) fn merge(self, other: Self) -> Self {
        Self {
            connect: other.connect.or(self.connect),
            total: other.total.or(self.total),
            headers: other.headers.or(self.headers),
            idle: other.idle.or(self.idle),
        }
    }

    /// The durations actually in force.
    pub(crate) fn limits(&self) -> Limits {
        let total = self.total.and_then(Timeout::duration);
        Limits {
            connect: self.connect.and_then(Timeout::duration),
            total,
            headers: self.headers.map_or(total, Timeout::duration),
            idle: self.idle.and_then(Timeout::duration),
        }
    }
}

/// Which SDK-enforced limit a [`crate::OtariError::Timeout`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TimeoutPhase {
    /// Establishing the connection took too long.
    Connect,
    /// A streaming call waited too long for the response headers.
    Headers,
    /// A buffered call took too long overall.
    Total,
    /// A stream body went too long without receiving any bytes.
    Idle,
}

impl fmt::Display for TimeoutPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Connect => "connect",
            Self::Headers => "headers",
            Self::Total => "total",
            Self::Idle => "idle",
        })
    }
}

/// The durations in force for one client, after defaults are applied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Limits {
    pub(crate) connect: Option<Duration>,
    pub(crate) total: Option<Duration>,
    pub(crate) headers: Option<Duration>,
    pub(crate) idle: Option<Duration>,
}

impl Limits {
    /// Run `fut` under `limit`, reporting expiry as `phase`.
    ///
    /// Connect timeouts raised by the HTTP client inside `fut` are reported
    /// as [`TimeoutPhase::Connect`].
    pub(crate) async fn run<T>(
        self,
        phase: TimeoutPhase,
        limit: Option<Duration>,
        fut: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        let result = match limit {
            Some(after) => match tokio::time::timeout(after, fut).await {
                Ok(result) => result,
                Err(_) => return Err(timeout(phase, after)),
            },
            None => fut.await,
        };
        result.map_err(|e| self.classify(e, None))
    }

    /// Report an HTTP timeout that one of this client's limits caused as
    /// [`OtariError::Timeout`]. `client_total` is the total limit set on the
    /// `reqwest::Client` itself, if any. Any other error is returned as is.
    pub(crate) fn classify(self, error: OtariError, client_total: Option<Duration>) -> OtariError {
        match error {
            OtariError::Http(e) if e.is_timeout() => match (self.connect, client_total) {
                (Some(after), _) if e.is_connect() => timeout(TimeoutPhase::Connect, after),
                (_, Some(after)) => timeout(TimeoutPhase::Total, after),
                _ => OtariError::Http(e),
            },
            other => other,
        }
    }
}

pub(crate) const fn timeout(phase: TimeoutPhase, after: Duration) -> OtariError {
    OtariError::Timeout {
        phase,
        after: Some(after),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn headers_defaults_to_total() {
        let limits = Timeouts::new().total(S).limits();
        assert_eq!(limits.headers, Some(S));
        let limits = Timeouts::new().total(S).headers(Timeout::Disabled).limits();
        assert_eq!(limits.headers, None);
        assert_eq!(limits.total, Some(S));
    }

    #[test]
    fn merge_is_field_wise() {
        let base = Timeouts::new().total(S).idle(S);
        let merged = base.merge(Timeouts::new().idle(Timeout::Disabled).connect(2 * S));
        assert_eq!(merged.total_timeout(), Some(Timeout::After(S)));
        assert_eq!(merged.idle_timeout(), Some(Timeout::Disabled));
        assert_eq!(merged.connect_timeout(), Some(Timeout::After(2 * S)));
        assert_eq!(merged.headers_timeout(), None);
    }

    #[test]
    fn zero_is_rejected() {
        let err = Timeouts::new().idle(Duration::ZERO).validate().unwrap_err();
        assert!(matches!(err, OtariError::InvalidRequest { .. }));
        assert!(Timeouts::new().idle(Timeout::Disabled).validate().is_ok());
    }
}
