//! Per-call options for the buffered inference calls.

use reqwest::header::HeaderValue;
use reqwest::RequestBuilder;

use crate::error::{OtariError, Result};

/// Header the gateway reads the idempotency key from.
pub(crate) const IDEMPOTENCY_KEY_HEADER: &str = "Idempotency-Key";

/// Longest key the gateway accepts.
const MAX_IDEMPOTENCY_KEY_LEN: usize = 255;

/// Options for one buffered inference call.
///
/// Pass them to the `*_with_options` methods: [`crate::Otari::completion_with_options`],
/// [`crate::Otari::chat_with_options`], [`crate::Otari::response_with_options`] and
/// [`crate::Otari::message_with_options`], and the same methods on
/// [`crate::Otari::with_diagnostics`] and [`crate::Otari::with_response_metadata`].
///
/// # Idempotency keys
///
/// With a key, the gateway stores a successful answer and replays it to a
/// retry of the same request with the same key, without calling the provider
/// or billing again. The SDK never makes up a key and never retries on its
/// own: you pick the key (a UUIDv4 is a good choice) and decide when to retry.
/// See the README section "Retrying safely".
///
/// ```rust,no_run
/// # use otari::{CompletionParams, Message, Otari, RequestOptions};
/// # async fn example(client: &Otari) -> otari::Result<()> {
/// let params = CompletionParams::new("openai:gpt-4o-mini", vec![Message::user("Hi")]);
/// let options = RequestOptions::new().idempotency_key("6f1c9a52-6a8e-4c39-9a57-0d1f0b0f1f4e");
/// let completion = client.completion_with_options(params, options).await?;
/// # let _ = completion;
/// # Ok(())
/// # }
/// ```
///
/// Streaming calls take no options, because the gateway ignores the key on a
/// stream and a key there would promise a replay that never happens:
///
/// ```rust,compile_fail
/// # use otari::{CompletionParams, Message, Otari, RequestOptions};
/// # async fn example(client: &Otari, params: CompletionParams) {
/// let options = RequestOptions::new().idempotency_key("k");
/// let _ = client.completion_stream_with_options(params, options).await;
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RequestOptions {
    /// The `Idempotency-Key` header value, when set. It is checked when the
    /// call is made: 1 to 255 printable ASCII characters (`0x20` to `0x7E`),
    /// with no leading or trailing space.
    pub idempotency_key: Option<String>,
}

impl RequestOptions {
    /// Options with nothing set; the call behaves like the method without
    /// options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Send `key` as the `Idempotency-Key` header. It never goes in the body.
    ///
    /// Reuse a key only for the identical request: the same body and the same
    /// values of the headers that shape it (such as `Otari-Tags`). A changed
    /// request needs a new key.
    #[must_use]
    pub fn idempotency_key(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }

    /// Add the options to `request`, checking them first.
    ///
    /// Returns whether a key was sent, which decides how a 409 is classified.
    pub(crate) fn apply(&self, request: RequestBuilder) -> Result<(RequestBuilder, bool)> {
        let Some(key) = &self.idempotency_key else {
            return Ok((request, false));
        };
        validate_idempotency_key(key)?;
        let value = HeaderValue::from_str(key).map_err(|_| invalid_key())?;
        Ok((request.header(IDEMPOTENCY_KEY_HEADER, value), true))
    }
}

/// Apply the gateway's key rules locally, so a bad key fails before any I/O.
pub(crate) fn validate_idempotency_key(key: &str) -> Result<()> {
    let ok = !key.is_empty()
        && key.len() <= MAX_IDEMPOTENCY_KEY_LEN
        && key.bytes().all(|b| (0x20..=0x7E).contains(&b))
        && !key.starts_with(' ')
        && !key.ends_with(' ');
    if ok {
        Ok(())
    } else {
        Err(invalid_key())
    }
}

fn invalid_key() -> OtariError {
    OtariError::invalid_request(
        "Idempotency-Key must be 1 to 255 printable ASCII characters, \
         with no leading or trailing space",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_rules() {
        for ok in ["a", "k-1", "has inner space", "~!@#$%^&*()"] {
            assert!(validate_idempotency_key(ok).is_ok(), "{ok:?}");
        }
        assert!(validate_idempotency_key(&"a".repeat(255)).is_ok());
        for bad in [
            String::new(),
            "a".repeat(256),
            " lead".into(),
            "trail ".into(),
            "tab\tkey".into(),
            "nl\n".into(),
            "caf\u{e9}".into(),
            "del\u{7f}".into(),
        ] {
            let err = validate_idempotency_key(&bad).unwrap_err();
            assert!(
                matches!(err, OtariError::InvalidRequest { .. }),
                "{bad:?}: {err:?}"
            );
        }
    }
}
