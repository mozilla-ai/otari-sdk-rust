use std::collections::{BTreeMap, HashMap};
use std::fmt;

/// What `Debug` output shows in place of a credential.
pub(crate) const REDACTED: &str = "[REDACTED]";

/// A credential as `Debug` shows it: `Some("[REDACTED]")` or `None`.
pub(crate) fn redact(secret: Option<&String>) -> Option<&'static str> {
    secret.is_some().then_some(REDACTED)
}

/// A base URL as `Debug` shows it: unchanged, except that userinfo
/// (`user:password@`) becomes `[REDACTED]@`. A value with an `@` that does not
/// look like `scheme://authority` is redacted whole.
pub(crate) fn redact_url(url: Option<&String>) -> Option<String> {
    let url = url?;
    let Some((scheme, rest)) = url.split_once("://") else {
        return Some(if url.contains('@') {
            REDACTED.to_string()
        } else {
            url.clone()
        });
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    Some(match authority.rfind('@') {
        Some(at) => format!("{scheme}://{REDACTED}{}{tail}", &authority[at..]),
        None => url.clone(),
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
