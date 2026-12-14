//! Error types for otari.
//!
//! This module provides a unified error hierarchy that maps gateway
//! errors to common error types.

use std::borrow::Cow;
use std::time::Duration;
use thiserror::Error;

use crate::timeout::TimeoutPhase;

pub type ErrorStr = Cow<'static, str>;

/// The main error type for otari operations.
#[derive(Error, Debug)]
pub enum OtariError {
    /// Rate limit exceeded - the provider is throttling requests.
    #[error("Rate limit exceeded for {provider}: {message}")]
    RateLimit {
        message: ErrorStr,
        provider: ErrorStr,
    },

    /// Authentication failed - invalid or missing API key.
    #[error("Authentication failed for {provider}: {message}")]
    Authentication {
        message: ErrorStr,
        provider: ErrorStr,
    },

    /// Invalid request - the request parameters were invalid.
    #[error("Invalid request for {provider}: {message}")]
    InvalidRequest {
        message: ErrorStr,
        provider: ErrorStr,
    },

    /// Provider error - a general error from the provider.
    #[error("Provider error from {provider}: {message}")]
    Provider {
        message: ErrorStr,
        provider: ErrorStr,
    },

    /// Model not found - the requested model doesn't exist.
    #[error("Model '{model}' not found for {provider}")]
    ModelNotFound { model: ErrorStr, provider: ErrorStr },

    /// Context length exceeded - the input was too long.
    #[error("Context length exceeded for {provider}: {message}")]
    ContextLengthExceeded {
        message: ErrorStr,
        provider: ErrorStr,
    },

    /// Content filter triggered - the content was blocked.
    #[error("Content filtered by {provider}: {message}")]
    ContentFilter {
        message: ErrorStr,
        provider: ErrorStr,
    },

    /// Missing API key - no API key was provided or found in environment.
    #[error("Missing API key for {provider}. Set the {env_var} environment variable or pass api_key in config.")]
    MissingApiKey {
        provider: ErrorStr,
        env_var: ErrorStr,
    },

    /// Unsupported provider - the provider is not supported.
    #[error("Unsupported provider: '{provider}'.")]
    UnsupportedProvider { provider: ErrorStr },

    /// Unsupported operation - the provider does not support this operation.
    #[error("Operation '{operation}' is not supported by {provider}")]
    Unsupported {
        provider: ErrorStr,
        operation: ErrorStr,
    },

    /// Unsupported parameter - a parameter is not supported by the provider.
    #[error("Parameter '{param}' is not supported by {provider}. {hint}")]
    UnsupportedParameter {
        param: ErrorStr,
        provider: ErrorStr,
        hint: ErrorStr,
    },

    /// Batch not yet complete — results cannot be retrieved.
    #[error("Batch '{batch_id}' is not yet complete (status: {status}). Check status with retrieve_batch().")]
    BatchNotComplete {
        batch_id: ErrorStr,
        status: ErrorStr,
        provider: ErrorStr,
    },

    /// Streaming error - an error occurred during streaming.
    #[error("Streaming error from {provider}: {message}")]
    Streaming {
        message: ErrorStr,
        provider: ErrorStr,
    },

    /// Permission denied - the gateway authenticated the caller but refused the
    /// request for a policy reason (for example `model_not_allowed`,
    /// `user_blocked` or `guardrail_violation`).
    ///
    /// Produced only when the gateway sends a recognized error code; a 401 or
    /// 403 without one still maps to [`OtariError::Authentication`].
    #[error("Permission denied by otari: {}", .0.message)]
    PermissionDenied(Box<GatewayErrorDetails>),

    /// Budget exceeded - a spending budget blocked the request (gateway code
    /// `budget_exceeded`). [`GatewayErrorDetails::budget_scope`] and
    /// [`GatewayErrorDetails::retry_after`] carry the scope and reset hint when
    /// the gateway sends them.
    #[error("Budget exceeded for otari: {}", .0.message)]
    BudgetExceeded(Box<GatewayErrorDetails>),

    /// Provider setup error - the gateway cannot serve the request until an
    /// operator fixes its configuration (for example `provider_not_configured`
    /// or `provider_credential_rejected`). Not retryable.
    ///
    /// Any HTTP 424 response maps here, including one without a recognized
    /// code, because the gateway uses 424 only for setup failures.
    #[error("Provider setup required for otari: {}", .0.message)]
    ProviderSetup(Box<GatewayErrorDetails>),

    /// Idempotent request still in progress - a call that sent an
    /// `Idempotency-Key` got HTTP 409 because the first request with that key
    /// has not finished.
    ///
    /// Produced only for the chat, messages and responses calls made with a
    /// key (see [`crate::RequestOptions`]); a 409 without a key keeps its
    /// previous mapping. The SDK does not retry: wait
    /// [`GatewayErrorDetails::retry_after_secs`], then resend the same request
    /// with the same key. A new key would run and bill the request again.
    #[error("Idempotent request still in progress for otari: {}", .0.message)]
    IdempotencyInFlight(Box<GatewayErrorDetails>),

    /// Serialization error - failed to serialize/deserialize data.
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// HTTP error - a network or HTTP error occurred.
    ///
    /// On a call made with an idempotency key, a transport failure (such as a
    /// connection reset before the response arrived) means the outcome is
    /// unknown: the gateway may have run the request. Retry with the same key.
    ///
    /// A timeout the SDK did not configure (for example one set on a
    /// `reqwest::Client` passed to the control-plane escape hatch) stays here,
    /// with [`reqwest::Error::is_timeout`] true.
    #[error("HTTP error: {0}")]
    Http(#[source] reqwest::Error),

    /// Timeout - a limit set with [`crate::Otari::with_timeouts`] expired
    /// before the call finished.
    ///
    /// This is the SDK's own limit. On a call made with an idempotency key the
    /// outcome is unknown, so retry with the same key. A gateway HTTP 504 is reported as a
    /// [`OtariError::Provider`] error instead, and a caller's
    /// `tokio::time::timeout` yields its own `Elapsed`.
    #[error("Request timed out: {phase} limit{} expired", fmt_after(*.after))]
    Timeout {
        /// Which limit expired.
        phase: TimeoutPhase,
        /// The configured limit, or `None` when it is not known.
        after: Option<Duration>,
    },
}

fn fmt_after(after: Option<Duration>) -> String {
    after.map_or_else(String::new, |d| format!(" of {d:?}"))
}

/// Structured details of a gateway HTTP error.
///
/// Carried by [`OtariError::PermissionDenied`], [`OtariError::BudgetExceeded`],
/// [`OtariError::ProviderSetup`] and [`OtariError::IdempotencyInFlight`]. The struct is `#[non_exhaustive]` so
/// fields can be added without a breaking change.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct GatewayErrorDetails {
    /// HTTP status code of the gateway response.
    pub status: u16,
    /// Machine-readable gateway error code (from the `Otari-Error-Code` header
    /// or the response body), when the gateway sent a well-formed one.
    pub code: Option<String>,
    /// Human-readable error detail from the response body.
    pub message: String,
    /// The gateway's `Otari-Request-ID` for the failed request, when present.
    /// Never fabricated by the SDK.
    pub request_id: Option<String>,
    /// The `Retry-After` header value, when present.
    pub retry_after: Option<String>,
    /// The `Otari-Budget-Scope` header value, when present.
    pub budget_scope: Option<String>,
}

impl GatewayErrorDetails {
    /// [`Self::retry_after`] as whole seconds, when it is a plain non-negative
    /// integer. An HTTP date or any other form gives `None`; the raw value is
    /// still in [`Self::retry_after`].
    pub fn retry_after_secs(&self) -> Option<u64> {
        self.retry_after.as_deref()?.trim().parse().ok()
    }
}

impl From<reqwest::Error> for OtariError {
    /// Wrap a transport error. When the request URL may still carry userinfo
    /// (reqwest normally moves it into a Basic auth header, but not when it
    /// cannot decode it, and a base URL without a scheme parses as an opaque
    /// URL whose userinfo stays in the string, possibly in its query or
    /// fragment), the URL is dropped from the error so that its `Display` and
    /// `Debug` output cannot disclose the credential. Any URL with no host or
    /// with an `@` anywhere is treated this way; dropping the URL only loses
    /// diagnostic detail.
    fn from(error: reqwest::Error) -> Self {
        let has_userinfo = error.url().is_some_and(|url| {
            !url.username().is_empty()
                || url.password().is_some()
                || !url.has_host()
                || url.as_str().contains('@')
        });
        Self::Http(if has_userinfo {
            error.without_url()
        } else {
            error
        })
    }
}

/// A specialized Result type for otari operations.
pub type Result<T> = std::result::Result<T, OtariError>;

// ── Error helper constructors ───────────────────────────────────────

const PROVIDER_NAME: &str = "otari";

impl OtariError {
    /// Create a new rate limit error.
    pub fn rate_limit(message: impl Into<ErrorStr>) -> Self {
        Self::RateLimit {
            provider: PROVIDER_NAME.into(),
            message: message.into(),
        }
    }

    /// Create a new authentication error.
    pub fn authentication(message: impl Into<ErrorStr>) -> Self {
        Self::Authentication {
            provider: PROVIDER_NAME.into(),
            message: message.into(),
        }
    }

    /// Create a new invalid request error.
    pub fn invalid_request(message: impl Into<ErrorStr>) -> Self {
        Self::InvalidRequest {
            provider: PROVIDER_NAME.into(),
            message: message.into(),
        }
    }

    /// Create a new provider error.
    pub fn provider_error(message: impl Into<ErrorStr>) -> Self {
        Self::Provider {
            provider: PROVIDER_NAME.into(),
            message: message.into(),
        }
    }

    /// Create a new model not found error.
    pub fn model_not_found(model: impl Into<ErrorStr>) -> Self {
        Self::ModelNotFound {
            provider: PROVIDER_NAME.into(),
            model: model.into(),
        }
    }

    /// Create a new unsupported parameter error.
    pub fn unsupported_parameter(param: impl Into<ErrorStr>, hint: impl Into<ErrorStr>) -> Self {
        Self::UnsupportedParameter {
            provider: PROVIDER_NAME.into(),
            param: param.into(),
            hint: hint.into(),
        }
    }

    /// Create a new unsupported operation error.
    pub fn unsupported(operation: impl Into<ErrorStr>) -> Self {
        Self::Unsupported {
            provider: PROVIDER_NAME.into(),
            operation: operation.into(),
        }
    }

    /// Structured gateway details, for errors that carry them.
    ///
    /// Returns `Some` for [`OtariError::PermissionDenied`],
    /// [`OtariError::BudgetExceeded`], [`OtariError::ProviderSetup`] and
    /// [`OtariError::IdempotencyInFlight`], and
    /// `None` for every other variant. The older variants (such as
    /// [`OtariError::RateLimit`] or [`OtariError::Authentication`]) keep their
    /// existing fields for compatibility, so they cannot carry these details.
    pub const fn gateway_details(&self) -> Option<&GatewayErrorDetails> {
        match self {
            Self::PermissionDenied(d)
            | Self::BudgetExceeded(d)
            | Self::ProviderSetup(d)
            | Self::IdempotencyInFlight(d) => Some(d),
            _ => None,
        }
    }

    /// HTTP status of the gateway response. See [`Self::gateway_details`] for
    /// which variants carry it.
    pub fn status(&self) -> Option<u16> {
        self.gateway_details().map(|d| d.status)
    }

    /// Gateway error code (for example `budget_exceeded`). See
    /// [`Self::gateway_details`] for which variants carry it.
    pub fn gateway_code(&self) -> Option<&str> {
        self.gateway_details().and_then(|d| d.code.as_deref())
    }

    /// The gateway's `Otari-Request-ID` for the failed request. See
    /// [`Self::gateway_details`] for which variants carry it.
    pub fn request_id(&self) -> Option<&str> {
        self.gateway_details().and_then(|d| d.request_id.as_deref())
    }

    /// Create a new unsupported operation error when the provider name is
    /// only known at runtime (e.g. parsed from an HTTP response body).
    pub fn unsupported_dynamic(
        provider: impl Into<ErrorStr>,
        operation: impl Into<ErrorStr>,
    ) -> Self {
        Self::Unsupported {
            provider: provider.into(),
            operation: operation.into(),
        }
    }
}
