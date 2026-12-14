use std::collections::{BTreeMap, HashMap};
use std::fmt;

/// What `Debug` output shows in place of a credential.
pub(crate) const REDACTED: &str = "[REDACTED]";

/// A credential as `Debug` shows it: `Some("[REDACTED]")` or `None`.
pub(crate) fn redact(secret: Option<&String>) -> Option<&'static str> {
    secret.is_some().then_some(REDACTED)
}

/// A base URL as `Debug` shows it: unchanged when it parses and carries no
/// userinfo; with any username or password replaced by `[REDACTED]@`; and
/// replaced whole by `[REDACTED]` when it has a query string or fragment
/// (either may hold a token), does not parse, has no host, or an `@` remains
/// outside the userinfo.
pub(crate) fn redact_url(url: Option<&String>) -> Option<String> {
    let raw = url?;
    if raw.contains(['?', '#']) {
        return Some(REDACTED.to_string());
    }
    let Ok(mut parsed) = reqwest::Url::parse(raw) else {
        return Some(REDACTED.to_string());
    };
    if !parsed.has_host() {
        // An opaque value such as `user:password` parses with no host.
        return Some(REDACTED.to_string());
    }
    if parsed.username().is_empty() && parsed.password().is_none() {
        return Some(if raw.contains('@') {
            REDACTED.to_string()
        } else {
            raw.clone()
        });
    }
    if parsed.set_username("").is_err() || parsed.set_password(None).is_err() {
        return Some(REDACTED.to_string());
    }
    let shown = parsed.as_str();
    Some(match shown.split_once("://") {
        Some((scheme, rest)) if !rest.contains('@') => format!("{scheme}://{REDACTED}@{rest}"),
        _ => REDACTED.to_string(),
    })
}

/// Configuration for creating an Otari client.
///
/// Its `Debug` output never shows the API key, any `extra` value (one of
/// them may be a `platform_token`) or userinfo in the base URL; the keys of
/// `extra` and the rest of the base URL stay visible.
#[derive(Clone, Default)]
pub struct Config {
    /// The API key (if not set, will try environment variable).
    pub api_key: Option<String>,

    /// The API base URL (for custom endpoints/proxies).
    pub api_base: Option<String>,

    /// Additional configuration.
    pub extra: HashMap<String, String>,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Destructured so that a new field fails to compile until it is listed.
        let Self {
            api_key,
            api_base,
            extra,
        } = self;
        let extra: BTreeMap<&str, &str> =
            extra.keys().map(|key| (key.as_str(), REDACTED)).collect();
        f.debug_struct("Config")
            .field("api_key", &redact(api_key.as_ref()))
            .field("api_base", &redact_url(api_base.as_ref()))
            .field("extra", &extra)
            .finish()
    }
}

impl Config {
    /// Create a new config with an API key.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: Some(api_key.into()),
            ..Default::default()
        }
    }

    /// Set the API base URL.
    pub fn with_api_base(mut self, api_base: impl Into<String>) -> Self {
        self.api_base = Some(api_base.into());
        self
    }

    /// Add an extra configuration value.
    pub fn with_extra(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra.insert(key.into(), value.into());
        self
    }
}
