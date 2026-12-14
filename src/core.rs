//! Shared glue between the ergonomic [`crate::Otari`] shell and the
//! OpenAPI-generated typed core (the inlined `crate::_client` module).
//!
//! Mirroring the Python reference: non-streaming calls go through
//! the generated per-endpoint API functions (returning typed models such as
//! [`crate::_client::models::ChatCompletion`]); streaming goes through the
//! hand-written SSE shim (see [`crate::client::models::stream`]); the
//! generated [`crate::_client::apis::Error`] is mapped to the SDK's typed
//! [`OtariError`] hierarchy here, in both auth modes.
//!
//! The generated functions read auth from `Configuration.client` (a
//! `reqwest::Client`), not from `Configuration.bearer_access_token` (the spec
//! declares no security scheme). So per-mode auth headers are baked into the
//! reqwest client the [`crate::Otari`] shell already constructs, and reused
//! both for the generated core and for the streaming shim.

use crate::_client::apis::configuration::Configuration;

use crate::error::{GatewayErrorDetails, OtariError};

/// Locked phrasing the gateway uses to signal that the selected provider does
/// not support a moderation request. Mirrors the Python reference's regex.
const UNSUPPORTED_MODERATION_MARKER: &str = "does not support";

/// Build a generated-core [`Configuration`] for the gateway root, reusing the
/// shell's already-authenticated `reqwest::Client`.
///
/// The generated operation paths already include the `/api/v1` prefix, so
/// `base_path` is the bare gateway origin.
pub(crate) fn make_configuration(gateway_root: &str, client: reqwest::Client) -> Configuration {
    Configuration {
        base_path: gateway_root.to_string(),
        user_agent: Some(crate::client::user_agent().to_string()),
        client,
        basic_auth: None,
        oauth_access_token: None,
        bearer_access_token: None,
        api_key: None,
    }
}

/// Map a generated `Error<T>` to the SDK's typed [`OtariError`].
///
/// Mirrors the Python reference's status -> error table:
///   400/422 -> invalid request, 401/403 -> auth, 402 -> insufficient funds,
///   404 -> model-not-found, 409 -> batch-not-complete (or
///   idempotency-in-flight when the request sent a key),
///   429 -> rate-limit (+ retry-after),
///   504 -> gateway-timeout, 502/5xx -> upstream-provider, the locked
///   moderation-capability 400 -> unsupported (surfaced in both modes),
///   else -> generic provider error. A recognized gateway error code takes
///   precedence over the status table (see [`map_response`]).
///
/// The generated core's `ResponseContent` keeps only the status and body, not
/// the response headers. On this path the error code therefore comes from the
/// body alone, and the request ID, attempt ID, `Retry-After` and budget scope
/// are always `None`.
///
/// Transport / deserialization failures (the non-`ResponseError` variants)
/// map to the corresponding [`OtariError`] transport variants.
pub(crate) fn map_error<T>(error: crate::_client::apis::Error<T>) -> OtariError {
    use crate::_client::apis::Error;

    match error {
        Error::Reqwest(e) => OtariError::from(e),
        Error::Serde(e) => OtariError::from(e),
        Error::Io(e) => OtariError::provider_error(format!("IO error: {e}")),
        Error::ResponseError(rc) => {
            map_response(rc.status.as_u16(), &rc.content, &ErrorContext::default())
        }
    }
}

/// Gateway header carrying the machine-readable error code.
const ERROR_CODE_HEADER: &str = "Otari-Error-Code";
/// Gateway header carrying the request ID.
const REQUEST_ID_HEADER: &str = "Otari-Request-ID";
/// Gateway header naming the single provider attempt that failed.
const ATTEMPT_ID_HEADER: &str = "Otari-Attempt-ID";
/// Gateway header naming the budget that blocked a request.
const BUDGET_SCOPE_HEADER: &str = "Otari-Budget-Scope";

/// Error-relevant header values of a failed gateway response.
#[derive(Debug, Default, Clone)]
pub(crate) struct ErrorContext {
    /// Raw `Otari-Error-Code` header; validated in [`resolve_code`].
    pub(crate) error_code: Option<String>,
    /// Validated `Otari-Request-ID` header.
    pub(crate) request_id: Option<String>,
    /// `Otari-Attempt-ID` header, appended to the message as before.
    pub(crate) attempt_id: Option<String>,
    /// `Retry-After` header.
    pub(crate) retry_after: Option<String>,
    /// Validated `Otari-Budget-Scope` header.
    pub(crate) budget_scope: Option<String>,
    /// Whether the request sent an `Idempotency-Key`. Only the chat, messages
    /// and responses calls can send one, so a keyed 409 is never a batch 409.
    pub(crate) keyed: bool,
}

impl ErrorContext {
    /// Extract the error-relevant headers from a failed response.
    pub(crate) fn from_headers(headers: &reqwest::header::HeaderMap) -> Self {
        let get = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(String::from)
        };
        Self {
            error_code: get(ERROR_CODE_HEADER),
            request_id: get(REQUEST_ID_HEADER).and_then(|v| valid_token(&v)),
            attempt_id: get(ATTEMPT_ID_HEADER),
            retry_after: get("retry-after"),
            budget_scope: get(BUDGET_SCOPE_HEADER).and_then(|v| valid_token(&v)),
            keyed: false,
        }
    }

    /// Record whether the request sent an `Idempotency-Key`.
    pub(crate) const fn keyed(mut self, keyed: bool) -> Self {
        self.keyed = keyed;
        self
    }
}

/// Accept a header value only if it is 1 to 128 printable, non-whitespace
/// ASCII characters.
fn valid_token(value: &str) -> Option<String> {
    let ok = !value.is_empty() && value.len() <= 128 && value.bytes().all(|b| b.is_ascii_graphic());
    ok.then(|| value.to_string())
}

/// Validate a gateway error code: after trimming, it must match
/// `^[a-z][a-z0-9_]{0,63}$`.
fn valid_code(value: &str) -> Option<String> {
    let code = value.trim();
    let mut bytes = code.bytes();
    let first_ok = bytes.next().is_some_and(|b| b.is_ascii_lowercase());
    let rest_ok = bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    (first_ok && rest_ok && code.len() <= 64).then(|| code.to_string())
}

/// Resolve the gateway error code. Precedence: the `Otari-Error-Code` header,
/// then the top-level body `code` (both the `{"detail","code"}` shape and the
/// Messages envelope), then `detail.code` when `detail` is an object. Malformed
/// candidates are skipped.
pub(crate) fn resolve_code(header: Option<&str>, body: &str) -> Option<String> {
    if let Some(code) = header.and_then(valid_code) {
        return Some(code);
    }
    let val: serde_json::Value = serde_json::from_str(body).ok()?;
    val.get("code")
        .and_then(serde_json::Value::as_str)
        .and_then(valid_code)
        .or_else(|| {
            val.get("detail")
                .filter(|d| d.is_object())
                .and_then(|d| d.get("code"))
                .and_then(serde_json::Value::as_str)
                .and_then(valid_code)
        })
}

const PERMISSION_DENIED_CODES: &[&str] = &[
    "model_not_allowed",
    "model_not_serving",
    "user_blocked",
    "user_mismatch",
    "private_inference_not_allowed",
    "country_not_supported",
    "web_access_disabled",
    "end_user_budget_not_allowed",
    "end_user_limit_reached",
    "guardrail_violation",
];

const PROVIDER_SETUP_CODES: &[&str] = &[
    "provider_not_configured",
    "provider_credential_rejected",
    "guardrail_not_configured",
];

/// Classify a failed response by its gateway error code, before the status
/// table. Returns `None` when there is no code or the code is not one the SDK
/// knows, so the caller falls back to its status table.
///
/// `detail` is the extracted message with the attempt ID already appended.
pub(crate) fn map_known_code(
    status: u16,
    code: Option<&str>,
    detail: &str,
    ctx: &ErrorContext,
) -> Option<OtariError> {
    let details = || Box::new(gateway_details(status, code, detail, ctx));
    let with_retry = || append_retry(detail, ctx.retry_after.as_deref());

    let Some(code) = code else {
        return (status == 424).then(|| OtariError::ProviderSetup(details()));
    };
    let error = match code {
        "budget_exceeded" => OtariError::BudgetExceeded(details()),
        c if PERMISSION_DENIED_CODES.contains(&c) => OtariError::PermissionDenied(details()),
        c if PROVIDER_SETUP_CODES.contains(&c) => OtariError::ProviderSetup(details()),
        "rate_limited" | "upstream_rate_limited" => OtariError::rate_limit(with_retry()),
        "insufficient_funds" | "pricing_required" => {
            OtariError::provider_error(format!("Insufficient funds: {}", with_retry()))
        }
        "model_not_found" | "invalid_model" => OtariError::model_not_found(with_retry()),
        "context_length_exceeded" => OtariError::ContextLengthExceeded {
            message: with_retry().into(),
            provider: "otari".into(),
        },
        _ if status == 424 => OtariError::ProviderSetup(details()),
        _ => return None,
    };
    Some(error)
}

fn gateway_details(
    status: u16,
    code: Option<&str>,
    detail: &str,
    ctx: &ErrorContext,
) -> GatewayErrorDetails {
    GatewayErrorDetails {
        status,
        code: code.map(String::from),
        message: detail.to_string(),
        request_id: ctx.request_id.clone(),
        retry_after: ctx.retry_after.clone(),
        budget_scope: ctx.budget_scope.clone(),
    }
}

/// Classify a failed keyed request after [`map_known_code`] found nothing.
///
/// A 409 on a request that sent an `Idempotency-Key` means the first request
/// with that key is still running. The gateway sends no error code for it, so
/// the route and the key decide; batch 409s come from routes that never send a
/// key. A 422 for a reused key also carries no code, and plain validation
/// errors are 422 too, so it stays on the status table as an invalid request.
pub(crate) fn map_keyed(
    status: u16,
    code: Option<&str>,
    detail: &str,
    ctx: &ErrorContext,
) -> Option<OtariError> {
    (ctx.keyed && status == 409).then(|| {
        OtariError::IdempotencyInFlight(Box::new(gateway_details(status, code, detail, ctx)))
    })
}

/// Append the attempt ID to a message, as the SDK has always done.
pub(crate) fn append_attempt(message: String, attempt_id: Option<&str>) -> String {
    match attempt_id {
        Some(id) => format!("{message} (attempt_id={id})"),
        None => message,
    }
}

/// Append the `Retry-After` value to a message, as the SDK has always done for
/// the status-table variants.
pub(crate) fn append_retry(detail: &str, retry_after: Option<&str>) -> String {
    match retry_after {
        Some(ra) => format!("{detail} (retry_after={ra})"),
        None => detail.to_string(),
    }
}

/// Map a status + raw body + response headers to a typed [`OtariError`].
/// Shared by the generated-core path and the manual reqwest paths so both
/// auth modes get one mapping table.
///
/// Classification order: the unsupported-moderation 400, then a recognized
/// gateway error code (see [`map_known_code`]), then the status table.
pub(crate) fn map_response(status: u16, body: &str, ctx: &ErrorContext) -> OtariError {
    let message = extract_detail(body).unwrap_or_else(|| {
        if body.is_empty() {
            format!("HTTP {status}")
        } else {
            body.to_string()
        }
    });

    let detail = append_attempt(message, ctx.attempt_id.as_deref());

    // Unsupported-capability (moderation) is surfaced regardless of mode.
    if status == 400
        && detail.contains(UNSUPPORTED_MODERATION_MARKER)
        && detail.contains("moderation")
    {
        let provider = parse_unsupported_provider(&detail).unwrap_or_else(|| "unknown".to_string());
        let capability = if detail.contains("multimodal") {
            "multimodal_moderation"
        } else {
            "moderation"
        };
        return OtariError::unsupported_dynamic(provider, capability);
    }

    let code = resolve_code(ctx.error_code.as_deref(), body);
    if let Some(error) = map_known_code(status, code.as_deref(), &detail, ctx) {
        return error;
    }
    if let Some(error) = map_keyed(status, code.as_deref(), &detail, ctx) {
        return error;
    }

    let detail_with_retry = append_retry(&detail, ctx.retry_after.as_deref());

    match status {
        400 | 422 => OtariError::invalid_request(detail_with_retry),
        401 | 403 => OtariError::authentication(detail_with_retry),
        402 => OtariError::provider_error(format!("Insufficient funds: {detail_with_retry}")),
        404 => OtariError::model_not_found(detail_with_retry),
        409 => {
            let batch_id = extract_batch_id(&detail_with_retry).unwrap_or_default();
            let batch_status =
                extract_batch_status(&detail_with_retry).unwrap_or_else(|| "unknown".to_string());
            OtariError::BatchNotComplete {
                batch_id: batch_id.into(),
                status: batch_status.into(),
                provider: "otari".into(),
            }
        }
        429 => OtariError::rate_limit(detail_with_retry),
        504 => OtariError::provider_error(format!("Gateway timeout: {detail_with_retry}")),
        500..=599 => {
            OtariError::provider_error(format!("Upstream provider error: {detail_with_retry}"))
        }
        _ => OtariError::provider_error(format!("HTTP {status}: {detail_with_retry}")),
    }
}

/// Pull the gateway's human-readable detail from an error body.
///
/// Recognizes the FastAPI / gateway `{"detail": "..."}` shape and the
/// OpenAI-style `{"error": {"message": "..."}}` / `{"error": "..."}` shapes.
fn extract_detail(body: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(body).ok()?;
    if let Some(detail) = val.get("detail") {
        if let Some(s) = detail.as_str() {
            return Some(s.to_string());
        }
        return Some(detail.to_string());
    }
    if let Some(err) = val.get("error") {
        if let Some(msg) = err.get("message").and_then(serde_json::Value::as_str) {
            return Some(msg.to_string());
        }
        if let Some(s) = err.as_str() {
            return Some(s.to_string());
        }
    }
    if let Some(msg) = val.get("message").and_then(serde_json::Value::as_str) {
        return Some(msg.to_string());
    }
    None
}

/// Parse `"Provider <name> does not support ..."` into `<name>`.
fn parse_unsupported_provider(detail: &str) -> Option<String> {
    let after = detail.strip_prefix("Provider ")?;
    let before = after.split(" does not").next()?;
    if before.is_empty() {
        None
    } else {
        Some(before.to_string())
    }
}

/// Extract `<id>` from `"Batch '<id>' ..."` (case-insensitive on the leading B).
fn extract_batch_id(detail: &str) -> Option<String> {
    let marker = "atch '";
    let start = detail.find(marker)?;
    let rest = &detail[start + marker.len()..];
    let end = rest.find('\'')?;
    let value = &rest[..end];
    (!value.is_empty()).then(|| value.to_string())
}

/// Extract `<status>` from `"... (status: <status>) ..."`.
fn extract_batch_status(detail: &str) -> Option<String> {
    let marker = "status: ";
    let start = detail.find(marker)?;
    let rest = &detail[start + marker.len()..];
    let end = rest
        .find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(rest.len());
    let value = &rest[..end];
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_status_codes() {
        assert!(matches!(
            map_response(401, r#"{"detail":"nope"}"#, &ErrorContext::default()),
            OtariError::Authentication { .. }
        ));
        assert!(matches!(
            map_response(403, r#"{"detail":"nope"}"#, &ErrorContext::default()),
            OtariError::Authentication { .. }
        ));
        assert!(matches!(
            map_response(404, r#"{"detail":"gone"}"#, &ErrorContext::default()),
            OtariError::ModelNotFound { .. }
        ));
        assert!(matches!(
            map_response(429, r#"{"detail":"slow"}"#, &ErrorContext::default()),
            OtariError::RateLimit { .. }
        ));
        assert!(matches!(
            map_response(
                409,
                r#"{"detail":"Batch 'b1' is not yet complete (status: in_progress)."}"#,
                &ErrorContext::default()
            ),
            OtariError::BatchNotComplete { .. }
        ));
        assert!(matches!(
            map_response(502, "{}", &ErrorContext::default()),
            OtariError::Provider { .. }
        ));
        assert!(matches!(
            map_response(504, "{}", &ErrorContext::default()),
            OtariError::Provider { .. }
        ));
        assert!(matches!(
            map_response(418, "{}", &ErrorContext::default()),
            OtariError::Provider { .. }
        ));
    }

    #[test]
    fn unsupported_moderation_in_any_mode() {
        let err = map_response(
            400,
            r#"{"detail":"Provider anthropic does not support moderation"}"#,
            &ErrorContext::default(),
        );
        match err {
            OtariError::Unsupported {
                provider,
                operation,
            } => {
                assert_eq!(provider, "anthropic");
                assert_eq!(operation, "moderation");
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn batch_not_complete_extracts_fields() {
        let err = map_response(
            409,
            r#"{"detail":"Batch 'batch_abc' is not yet complete (status: validating)."}"#,
            &ErrorContext::default(),
        );
        match err {
            OtariError::BatchNotComplete {
                batch_id, status, ..
            } => {
                assert_eq!(batch_id, "batch_abc");
                assert_eq!(status, "validating");
            }
            other => panic!("expected BatchNotComplete, got {other:?}"),
        }
    }

    #[test]
    fn attempt_id_in_message() {
        let err = map_response(
            402,
            r#"{"detail":"no funds"}"#,
            &ErrorContext {
                attempt_id: Some("abc-123".into()),
                ..ErrorContext::default()
            },
        );
        assert!(err.to_string().contains("attempt_id=abc-123"));
    }

    fn ctx(headers: &[(&str, &str)]) -> ErrorContext {
        let mut map = reqwest::header::HeaderMap::new();
        for (name, value) in headers {
            map.insert(
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                reqwest::header::HeaderValue::from_str(value).unwrap(),
            );
        }
        ErrorContext::from_headers(&map)
    }

    const BUDGET_BODY: &str = r#"{"detail":"Budget exceeded","code":"budget_exceeded"}"#;

    #[test]
    fn unauthorized_without_code_is_authentication() {
        let err = map_response(401, r#"{"detail":"bad key"}"#, &ctx(&[]));
        assert!(matches!(err, OtariError::Authentication { .. }));
        assert_eq!(err.request_id(), None);
        assert_eq!(err.gateway_code(), None);
    }

    #[test]
    fn budget_exceeded_via_header_and_body() {
        let err = map_response(
            403,
            BUDGET_BODY,
            &ctx(&[
                ("Otari-Error-Code", "budget_exceeded"),
                ("Otari-Request-ID", "req-123"),
                ("Otari-Budget-Scope", "user"),
                ("Retry-After", "3600"),
            ]),
        );
        let OtariError::BudgetExceeded(details) = &err else {
            panic!("expected BudgetExceeded, got {err:?}");
        };
        assert_eq!(details.status, 403);
        assert_eq!(details.code.as_deref(), Some("budget_exceeded"));
        assert_eq!(details.message, "Budget exceeded");
        assert_eq!(details.request_id.as_deref(), Some("req-123"));
        assert_eq!(details.budget_scope.as_deref(), Some("user"));
        assert_eq!(details.retry_after.as_deref(), Some("3600"));
        assert_eq!(err.status(), Some(403));
        assert_eq!(err.gateway_code(), Some("budget_exceeded"));
        assert_eq!(err.request_id(), Some("req-123"));
        assert!(!err.to_string().contains("req-123"));
        assert_eq!(
            err.to_string(),
            "Budget exceeded for otari: Budget exceeded"
        );
    }

    #[test]
    fn budget_exceeded_via_body_only() {
        let err = map_response(403, BUDGET_BODY, &ctx(&[]));
        assert!(matches!(err, OtariError::BudgetExceeded(_)));
        assert_eq!(err.request_id(), None);
    }

    #[test]
    fn budget_exceeded_via_messages_envelope() {
        let body = r#"{"type":"error","error":{"type":"permission_error","message":"Budget exceeded"},"code":"budget_exceeded"}"#;
        let err = map_response(403, body, &ctx(&[]));
        let OtariError::BudgetExceeded(details) = &err else {
            panic!("expected BudgetExceeded, got {err:?}");
        };
        assert_eq!(details.message, "Budget exceeded");
    }

    #[test]
    fn guardrail_violation_via_detail_object() {
        let body = r#"{"detail":{"code":"guardrail_violation","message":"blocked"}}"#;
        let err = map_response(403, body, &ctx(&[]));
        assert!(matches!(err, OtariError::PermissionDenied(_)));
        assert_eq!(err.gateway_code(), Some("guardrail_violation"));
    }

    #[test]
    fn model_not_allowed_is_permission_denied() {
        let err = map_response(
            403,
            r#"{"detail":"Model not allowed","code":"model_not_allowed"}"#,
            &ctx(&[("Otari-Request-ID", "req-9")]),
        );
        assert!(matches!(err, OtariError::PermissionDenied(_)));
        assert_eq!(err.gateway_code(), Some("model_not_allowed"));
        assert_eq!(err.request_id(), Some("req-9"));
    }

    #[test]
    fn forbidden_without_code_stays_authentication() {
        let err = map_response(403, r#"{"detail":"nope"}"#, &ctx(&[]));
        assert!(matches!(err, OtariError::Authentication { .. }));
    }

    #[test]
    fn provider_setup_codes() {
        for code in ["provider_not_configured", "provider_credential_rejected"] {
            let body = format!(r#"{{"detail":"setup","code":"{code}"}}"#);
            let err = map_response(424, &body, &ctx(&[]));
            assert!(matches!(err, OtariError::ProviderSetup(_)), "{code}");
            assert_eq!(err.gateway_code(), Some(code));
        }
    }

    #[test]
    fn failed_dependency_without_known_code_is_provider_setup() {
        let err = map_response(424, r#"{"detail":"setup"}"#, &ctx(&[]));
        assert!(matches!(err, OtariError::ProviderSetup(_)));
        assert_eq!(err.gateway_code(), None);

        let err = map_response(424, r#"{"detail":"x","code":"future_thing"}"#, &ctx(&[]));
        assert_eq!(err.gateway_code(), Some("future_thing"));
    }

    #[test]
    fn rate_limited_code_keeps_retry_after() {
        let err = map_response(
            429,
            r#"{"detail":"slow down","code":"rate_limited"}"#,
            &ctx(&[("Retry-After", "30")]),
        );
        assert!(matches!(err, OtariError::RateLimit { .. }));
        assert!(err.to_string().contains("retry_after=30"));
    }

    #[test]
    fn insufficient_funds_code() {
        let err = map_response(
            402,
            r#"{"detail":"no funds","code":"insufficient_funds"}"#,
            &ctx(&[]),
        );
        let OtariError::Provider { message, .. } = &err else {
            panic!("expected Provider, got {err:?}");
        };
        assert!(message.starts_with("Insufficient funds: no funds"));
    }

    #[test]
    fn invalid_model_code_is_model_not_found() {
        let err = map_response(
            400,
            r#"{"detail":"bad model","code":"invalid_model"}"#,
            &ctx(&[]),
        );
        assert!(matches!(err, OtariError::ModelNotFound { .. }));
    }

    #[test]
    fn context_length_code() {
        let err = map_response(
            400,
            r#"{"detail":"too long","code":"context_length_exceeded"}"#,
            &ctx(&[]),
        );
        assert!(matches!(err, OtariError::ContextLengthExceeded { .. }));
    }

    #[test]
    fn html_proxy_timeout_page() {
        let err = map_response(504, "<html><body>Gateway Timeout</body></html>", &ctx(&[]));
        let OtariError::Provider { message, .. } = &err else {
            panic!("expected Provider, got {err:?}");
        };
        assert!(message.starts_with("Gateway timeout: "));
        assert_eq!(err.gateway_code(), None);
        assert_eq!(err.request_id(), None);
    }

    #[test]
    fn unknown_code_falls_back_to_status() {
        let body = r#"{"detail":"x","code":"future_thing"}"#;
        assert!(matches!(
            map_response(400, body, &ctx(&[])),
            OtariError::InvalidRequest { .. }
        ));
        assert!(matches!(
            map_response(403, body, &ctx(&[])),
            OtariError::Authentication { .. }
        ));
        assert_eq!(resolve_code(None, body).as_deref(), Some("future_thing"));
    }

    #[test]
    fn validation_422_with_code_stays_on_status_table() {
        let err = map_response(
            422,
            r#"{"detail":"bad field","code":"validation_error"}"#,
            &ctx(&[]),
        );
        assert!(matches!(err, OtariError::InvalidRequest { .. }));
    }

    #[test]
    fn header_code_wins_over_body() {
        let err = map_response(
            403,
            r#"{"detail":"no","code":"model_not_allowed"}"#,
            &ctx(&[("Otari-Error-Code", "budget_exceeded")]),
        );
        assert!(matches!(err, OtariError::BudgetExceeded(_)));
        assert_eq!(err.gateway_code(), Some("budget_exceeded"));
    }

    #[test]
    fn malformed_codes_are_rejected() {
        for bad in ["Budget_Exceeded", "1abc", "has-dash", "", "a b"] {
            assert_eq!(valid_code(bad), None, "{bad:?}");
        }
        assert_eq!(valid_code(&"a".repeat(65)), None);
        assert_eq!(valid_code(&"a".repeat(64)).map(|c| c.len()), Some(64));
        assert_eq!(
            valid_code("  budget_exceeded ").as_deref(),
            Some("budget_exceeded")
        );

        // A malformed header falls through to the body code.
        let err = map_response(
            403,
            r#"{"detail":"no","code":"model_not_allowed"}"#,
            &ctx(&[("Otari-Error-Code", "NOT VALID")]),
        );
        assert!(matches!(err, OtariError::PermissionDenied(_)));

        // A malformed body code is treated as absent.
        let err = map_response(
            403,
            r#"{"detail":"no","code":"Budget-Exceeded"}"#,
            &ctx(&[]),
        );
        assert!(matches!(err, OtariError::Authentication { .. }));
    }

    #[test]
    fn malformed_request_ids_are_rejected() {
        let err = map_response(403, BUDGET_BODY, &ctx(&[("Otari-Request-ID", "has space")]));
        assert_eq!(err.request_id(), None);
        let long = "r".repeat(129);
        let err = map_response(403, BUDGET_BODY, &ctx(&[("Otari-Request-ID", &long)]));
        assert_eq!(err.request_id(), None);
        let max = "r".repeat(128);
        let err = map_response(403, BUDGET_BODY, &ctx(&[("Otari-Request-ID", &max)]));
        assert_eq!(err.request_id(), Some(max.as_str()));
    }

    #[test]
    fn generated_core_path_uses_body_code_only() {
        use crate::_client::apis::{Error, ResponseContent};
        let err = map_error::<()>(Error::ResponseError(ResponseContent {
            status: reqwest::StatusCode::FORBIDDEN,
            content: BUDGET_BODY.to_string(),
            entity: None,
        }));
        assert!(matches!(err, OtariError::BudgetExceeded(_)));
        assert_eq!(err.request_id(), None);
    }
}
