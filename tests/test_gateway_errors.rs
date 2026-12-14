//! Code-first gateway error mapping through the public client, against a
//! local mock gateway.

use otari::{CompletionParams, Config, Message, Otari, OtariError};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn client(base: &str) -> Otari {
    Otari::from_config(Config {
        api_key: Some("test-key".to_string()),
        api_base: Some(base.to_string()),
        extra: Default::default(),
    })
    .unwrap()
}

fn params() -> CompletionParams {
    CompletionParams::new("openai:gpt-4o-mini", vec![Message::user("hello")])
}

fn budget_response() -> ResponseTemplate {
    ResponseTemplate::new(403)
        .insert_header("Otari-Error-Code", "budget_exceeded")
        .insert_header("Otari-Request-ID", "req-budget-1")
        .insert_header("Otari-Budget-Scope", "user")
        .insert_header("Retry-After", "120")
        .set_body_json(serde_json::json!({
            "detail": "Budget exceeded",
            "code": "budget_exceeded",
        }))
}

async fn server_with(route: &str, response: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(route))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

fn assert_budget(err: &OtariError) {
    let OtariError::BudgetExceeded(details) = err else {
        panic!("expected BudgetExceeded, got {err:?}");
    };
    assert_eq!(details.status, 403);
    assert_eq!(details.code.as_deref(), Some("budget_exceeded"));
    assert_eq!(details.request_id.as_deref(), Some("req-budget-1"));
    assert_eq!(details.budget_scope.as_deref(), Some("user"));
    assert_eq!(details.retry_after.as_deref(), Some("120"));
}

#[tokio::test]
async fn completion_budget_exceeded() {
    let server = server_with("/api/v1/chat/completions", budget_response()).await;
    let err = client(&server.uri())
        .completion(params())
        .await
        .unwrap_err();
    assert_budget(&err);
}

#[tokio::test]
async fn completion_stream_pre_first_chunk_budget_exceeded() {
    let server = server_with("/api/v1/chat/completions", budget_response()).await;
    let Err(err) = client(&server.uri()).completion_stream(params()).await else {
        panic!("expected a typed error, got a stream");
    };
    assert_budget(&err);
}

#[tokio::test]
async fn message_stream_pre_first_chunk_budget_exceeded() {
    let server = server_with("/api/v1/messages", budget_response()).await;
    let Err(err) = client(&server.uri())
        .message_stream(serde_json::json!({"model": "m", "messages": []}))
        .await
    else {
        panic!("expected a typed error, got a stream");
    };
    assert_budget(&err);
}

#[tokio::test]
async fn chat_budget_exceeded() {
    let server = server_with("/api/v1/chat/completions", budget_response()).await;
    let err = client(&server.uri())
        .chat(serde_json::json!({"model": "m", "messages": []}))
        .await
        .unwrap_err();
    assert_budget(&err);
}

#[tokio::test]
async fn completion_provider_setup() {
    let response = ResponseTemplate::new(424)
        .insert_header("Otari-Request-ID", "req-424")
        .set_body_json(serde_json::json!({
            "detail": "Provider credentials were rejected",
            "code": "provider_credential_rejected",
        }));
    let server = server_with("/api/v1/chat/completions", response).await;
    let err = client(&server.uri())
        .completion(params())
        .await
        .unwrap_err();
    assert!(matches!(err, OtariError::ProviderSetup(_)));
    assert_eq!(err.gateway_code(), Some("provider_credential_rejected"));
    assert_eq!(err.request_id(), Some("req-424"));
}

#[tokio::test]
async fn completion_forbidden_without_code_is_authentication() {
    let response =
        ResponseTemplate::new(403).set_body_json(serde_json::json!({"detail": "Forbidden"}));
    let server = server_with("/api/v1/chat/completions", response).await;
    let err = client(&server.uri())
        .completion(params())
        .await
        .unwrap_err();
    assert!(matches!(err, OtariError::Authentication { .. }));
    assert_eq!(err.request_id(), None);
}

#[tokio::test]
async fn completion_html_timeout_page() {
    let response = ResponseTemplate::new(504).set_body_raw(
        "<html><body>504 Gateway Time-out</body></html>",
        "text/html",
    );
    let server = server_with("/api/v1/chat/completions", response).await;
    let err = client(&server.uri())
        .completion(params())
        .await
        .unwrap_err();
    let OtariError::Provider { message, .. } = &err else {
        panic!("expected Provider, got {err:?}");
    };
    assert!(message.starts_with("Gateway timeout: "));
    assert_eq!(err.gateway_code(), None);
    assert_eq!(err.request_id(), None);
}
