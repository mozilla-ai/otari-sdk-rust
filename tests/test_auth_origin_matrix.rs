//! Shared auth and origin matrix: which origin a client resolves and which
//! credential reaches the wire, for each combination of explicit config and
//! `OTARI_*` environment variables.
//!
//! The case names match the other Otari SDKs. Every credential is a dummy
//! marker and every request goes to a loopback mock; the hosted origins are
//! asserted through [`Otari::api_base`] only, never contacted.
//!
//! Related coverage elsewhere: env resolution unit tests live in
//! `src/client/mod.rs` (`env_tests`), redirect refusal per call kind in
//! `tests/test_redirect.rs`, and credential redaction in
//! `tests/test_debug_redaction.rs`.

use otari::{CompletionParams, Config, Message, Otari, OtariError};
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const HOSTED_TOKEN: &str = "marker-hosted-token";
const STALE_TOKEN: &str = "marker-stale-hosted-token";
const ENV_API_KEY: &str = "marker-env-api-key";
const EXPLICIT_KEY: &str = "marker-explicit-key";
const ADMIN_KEY: &str = "marker-admin-key";
const ENV_ADMIN_KEY: &str = "marker-env-admin-key";

/// Every variable that could influence client construction, plus
/// `OTARI_ADMIN_KEY`, which the SDK does not read (asserted below).
const ENV_VARS: &[&str] = &[
    "OTARI_AI_TOKEN",
    "OTARI_API_KEY",
    "OTARI_API_BASE",
    "OTARI_ADMIN_KEY",
];

/// Env is process global and the tests in this binary run concurrently, so
/// each case holds this lock for its whole body.
static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Clears the env on creation and again on drop, so a failing case cannot
/// leak markers into the next one.
struct CleanEnv<'a> {
    _guard: tokio::sync::MutexGuard<'a, ()>,
}

impl CleanEnv<'_> {
    async fn acquire() -> Self {
        let guard = ENV_LOCK.lock().await;
        clear_env();
        Self { _guard: guard }
    }

    #[allow(clippy::unused_self)]
    fn set(&self, name: &str, value: &str) {
        std::env::set_var(name, value);
    }
}

impl Drop for CleanEnv<'_> {
    fn drop(&mut self) {
        clear_env();
    }
}

fn clear_env() {
    for name in ENV_VARS {
        std::env::remove_var(name);
    }
}

fn params() -> CompletionParams {
    CompletionParams::new("openai:gpt-4o-mini", vec![Message::user("hello")])
}

fn completion_body() -> serde_json::Value {
    serde_json::json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 0,
        "model": "openai:gpt-4o-mini",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "hi"},
            "finish_reason": "stop",
        }],
    })
}

/// A loopback gateway answering every request with a chat completion, or an
/// empty JSON list for the control-plane routes.
async fn gateway() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(completion_body()))
        .mount(&server)
        .await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    server
}

/// The single request `server` received.
async fn only_request(server: &MockServer) -> Request {
    let mut requests = server.received_requests().await.expect("recording is on");
    assert_eq!(requests.len(), 1, "expected exactly one request");
    requests.remove(0)
}

fn header(request: &Request, name: &str) -> Option<String> {
    request
        .headers
        .get(name)
        .map(|v| v.to_str().expect("ascii header").to_string())
}

/// No header value of `request` carries `marker`.
fn assert_marker_absent(request: &Request, marker: &str) {
    for (name, value) in &request.headers {
        let value = value.to_str().unwrap_or_default();
        assert!(
            !value.contains(marker),
            "header {name} carried a credential marker it must not"
        );
    }
}

#[tokio::test]
async fn hosted_default() {
    let env = CleanEnv::acquire().await;
    env.set("OTARI_AI_TOKEN", HOSTED_TOKEN);

    let client = Otari::from_config(Config::default()).expect("hosted client builds");
    assert!(client.is_platform_mode());
    assert_eq!(client.api_base(), "https://api.otari.ai");

    // The hosted origin is never contacted. The wire shape of the same
    // env-only credential is observed on a loopback origin instead; an
    // explicit base URL changes only the origin, not the auth mode.
    let server = gateway().await;
    let client = Otari::from_config(Config::default().with_api_base(server.uri()))
        .expect("hosted client builds");
    assert!(client.is_platform_mode());
    client.completion(params()).await.expect("completion");

    let request = only_request(&server).await;
    assert_eq!(
        header(&request, "authorization").as_deref(),
        Some(format!("Bearer {HOSTED_TOKEN}").as_str())
    );
    assert_eq!(header(&request, "otari-key"), None);
}

#[tokio::test]
async fn hosted_eu_override() {
    let env = CleanEnv::acquire().await;
    env.set("OTARI_AI_TOKEN", HOSTED_TOKEN);
    env.set("OTARI_API_BASE", "https://eu.api.otari.ai");

    let client = Otari::from_config(Config::default()).expect("hosted client builds");
    assert!(client.is_platform_mode());
    assert_eq!(client.api_base(), "https://eu.api.otari.ai");
}

#[tokio::test]
async fn explicit_origin_over_env() {
    let env = CleanEnv::acquire().await;
    let env_origin = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&env_origin)
        .await;
    env.set("OTARI_API_BASE", &env_origin.uri());

    let server = gateway().await;
    let client = Otari::from_config(Config::new(EXPLICIT_KEY).with_api_base(server.uri()))
        .expect("client builds");
    assert_eq!(client.api_base(), server.uri());
    client.completion(params()).await.expect("completion");

    let request = only_request(&server).await;
    assert_eq!(
        header(&request, "otari-key").as_deref(),
        Some(format!("Bearer {EXPLICIT_KEY}").as_str())
    );
    assert_eq!(header(&request, "authorization"), None);
    let env_hits = env_origin
        .received_requests()
        .await
        .expect("recording is on");
    assert_eq!(env_hits.len(), 0, "the env origin must not be contacted");
}

#[tokio::test]
async fn explicit_self_hosted_with_stale_hosted_token() {
    let env = CleanEnv::acquire().await;
    env.set("OTARI_AI_TOKEN", STALE_TOKEN);

    let server = gateway().await;
    let client = Otari::from_config(Config::new(EXPLICIT_KEY).with_api_base(server.uri()))
        .expect("client builds");
    assert!(!client.is_platform_mode());
    client.completion(params()).await.expect("completion");

    let request = only_request(&server).await;
    assert_eq!(
        header(&request, "otari-key").as_deref(),
        Some(format!("Bearer {EXPLICIT_KEY}").as_str())
    );
    assert_eq!(header(&request, "authorization"), None);
    assert_marker_absent(&request, STALE_TOKEN);
}

/// Env only, every credential set. This pins the documented precedence
/// (README "Authentication": `OTARI_AI_TOKEN` wins over `OTARI_API_KEY`),
/// including that the hosted token goes to whatever origin `OTARI_API_BASE`
/// names, as a custom proxy origin must keep working.
#[tokio::test]
async fn mixed_env_credentials() {
    let env = CleanEnv::acquire().await;
    let server = gateway().await;
    env.set("OTARI_AI_TOKEN", HOSTED_TOKEN);
    env.set("OTARI_API_KEY", ENV_API_KEY);
    env.set("OTARI_API_BASE", &server.uri());

    let client = Otari::from_config(Config::default()).expect("client builds");
    assert!(client.is_platform_mode());
    assert_eq!(client.api_base(), server.uri());
    client.completion(params()).await.expect("completion");

    let request = only_request(&server).await;
    assert_eq!(
        header(&request, "authorization").as_deref(),
        Some(format!("Bearer {HOSTED_TOKEN}").as_str())
    );
    assert_eq!(header(&request, "otari-key"), None);
    assert_marker_absent(&request, ENV_API_KEY);
}

/// The control plane takes its admin key as an explicit argument only: no
/// env variable supplies it, and the inference credentials, whether from
/// config or env, never reach a management request.
#[tokio::test]
async fn admin_precedence() {
    let env = CleanEnv::acquire().await;
    env.set("OTARI_AI_TOKEN", HOSTED_TOKEN);
    env.set("OTARI_API_KEY", ENV_API_KEY);
    env.set("OTARI_ADMIN_KEY", ENV_ADMIN_KEY);

    let server = gateway().await;
    let client = Otari::from_config(Config::new(EXPLICIT_KEY).with_api_base(server.uri()))
        .expect("client builds");
    let keys = client
        .control_plane(ADMIN_KEY)
        .expect("valid admin key")
        .keys()
        .list(None, None)
        .await
        .expect("list keys");
    assert_eq!(keys.len(), 0);

    let request = only_request(&server).await;
    assert_eq!(request.url.path(), "/api/v1/keys");
    assert_eq!(
        header(&request, "authorization").as_deref(),
        Some(format!("Bearer {ADMIN_KEY}").as_str())
    );
    assert_eq!(header(&request, "otari-key"), None);
    for marker in [HOSTED_TOKEN, ENV_API_KEY, EXPLICIT_KEY, ENV_ADMIN_KEY] {
        assert_marker_absent(&request, marker);
    }
}

/// A loopback gateway answering `status` with a `Location` on a second
/// loopback origin, which records every request it gets.
async fn redirect_to_wrong_origin(status: u16) -> (MockServer, MockServer) {
    let wrong = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_json(completion_body()))
        .mount(&wrong)
        .await;

    let gateway = MockServer::start().await;
    Mock::given(any())
        .respond_with(
            ResponseTemplate::new(status)
                .insert_header("Location", format!("{}/api/v1/keys", wrong.uri())),
        )
        .mount(&gateway)
        .await;
    (gateway, wrong)
}

fn assert_redirect_refused<T: std::fmt::Debug>(result: Result<T, OtariError>, marker: &str) {
    match result {
        Err(OtariError::Http(e)) if e.is_redirect() => {
            let rendered = format!("{e} {e:?}");
            assert!(!rendered.contains(marker), "the error echoed a credential");
        }
        other => panic!("expected a refused redirect, got: {other:?}"),
    }
}

#[tokio::test]
async fn wrong_origin_redirect_refused() {
    let _env = CleanEnv::acquire().await;
    for status in [307, 302] {
        let (gateway, wrong) = redirect_to_wrong_origin(status).await;
        let client = Otari::from_config(Config::new(EXPLICIT_KEY).with_api_base(gateway.uri()))
            .expect("client builds");

        assert_redirect_refused(client.completion(params()).await, EXPLICIT_KEY);
        let control_plane = client.control_plane(ADMIN_KEY).expect("valid admin key");
        assert_redirect_refused(control_plane.keys().list(None, None).await, ADMIN_KEY);

        let hits = wrong.received_requests().await.expect("recording is on");
        assert_eq!(hits.len(), 0, "{status}: the redirect target was contacted");
        let sent = gateway.received_requests().await.expect("recording is on");
        assert_eq!(
            sent.len(),
            2,
            "{status}: one inference and one management call"
        );
    }
}
