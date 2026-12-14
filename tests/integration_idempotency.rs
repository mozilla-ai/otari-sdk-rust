//! Lost-response replay through the public SDK against a real gateway.
//!
//! Needs the shared replay fixture (a real Otari gateway, a fake provider and a
//! lossy proxy), exported with `eval "$(./fixture.sh env)"`. Without
//! `OTARI_FIXTURE_PROXY_URL` every test prints a note and returns, so regular
//! CI skips them. Run with `--test-threads=1`; the tests also hold a shared
//! lock because the fixture's provider counter is global.
//!
//! - Case A: the proxy drops a keyed call's answer after the gateway billed and
//!   stored it; retries with the same key replay it, one execution, one charge.
//! - Case B: a keyed retry while the first call is still running gets
//!   `IdempotencyInFlight` with `Retry-After: 5`, then a replay.
//! - Case C: the same key with a changed body is refused without running.
//! - Case D: two unkeyed identical calls run twice, so the harness can see a
//!   double execution.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use otari::{
    CompletionParams, Config, Message, Otari, OtariError, RequestOptions, ResponseMetadata,
};
use serde_json::{json, Value};

/// One priced call: 10 input tokens at $1/M plus 20 output tokens at $2/M.
const EXPECTED_SPEND: f64 = 0.00005;

static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    proxy: String,
    gateway: String,
    control: String,
    master: String,
    model: String,
    http: reqwest::Client,
}

impl Fixture {
    fn from_env() -> Option<Self> {
        let Ok(proxy) = std::env::var("OTARI_FIXTURE_PROXY_URL") else {
            println!("OTARI_FIXTURE_PROXY_URL is unset; skipping the replay fixture test");
            return None;
        };
        let var = |name: &str| {
            std::env::var(name)
                .unwrap_or_else(|_| panic!("{name} must be set with OTARI_FIXTURE_PROXY_URL"))
                .trim_end_matches('/')
                .to_string()
        };
        Some(Self {
            proxy: proxy.trim_end_matches('/').to_string(),
            gateway: var("OTARI_FIXTURE_GATEWAY_URL"),
            control: var("OTARI_FIXTURE_CONTROL_URL"),
            master: var("OTARI_FIXTURE_MASTER_KEY"),
            model: std::env::var("OTARI_FIXTURE_MODEL")
                .unwrap_or_else(|_| "fake:fake-model".to_string()),
            http: reqwest::Client::new(),
        })
    }

    async fn state(&self) -> Value {
        self.http
            .get(format!("{}/state", self.control))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn control(&self, route: &str, body: Value) {
        let status = self
            .http
            .post(format!("{}{route}", self.control))
            .json(&body)
            .send()
            .await
            .unwrap()
            .status();
        assert!(status.is_success(), "control {route}: {status}");
    }

    async fn admin(&self, method: reqwest::Method, route: &str, body: Option<Value>) -> Value {
        let mut request = self
            .http
            .request(method, format!("{}{route}", self.gateway))
            .bearer_auth(&self.master);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        assert!(status.is_success(), "{route}: {status} {text}");
        serde_json::from_str(&text).unwrap()
    }

    /// A fresh user with its own API key, and an SDK client that uses that key
    /// through the lossy proxy.
    async fn caller(&self, tag: &str) -> (String, Otari) {
        let user_id = format!("rust-sdk-{tag}-{}", unique());
        let created = self
            .admin(
                reqwest::Method::POST,
                "/api/v1/keys",
                Some(json!({"user_id": user_id, "key_name": format!("rust sdk {tag}")})),
            )
            .await;
        let key = created["key"].as_str().unwrap().to_string();
        let client = Otari::from_config(Config {
            api_key: Some(key),
            api_base: Some(self.proxy.clone()),
            extra: Default::default(),
        })
        .unwrap();
        (user_id, client)
    }

    async fn usage_rows(&self, user_id: &str) -> usize {
        self.admin(
            reqwest::Method::GET,
            &format!("/api/v1/users/{user_id}/usage?limit=1000"),
            None,
        )
        .await
        .as_array()
        .unwrap()
        .len()
    }

    async fn spend(&self, user_id: &str) -> f64 {
        let user = self
            .admin(
                reqwest::Method::GET,
                &format!("/api/v1/users/{user_id}"),
                None,
            )
            .await;
        match &user["spend"] {
            Value::Number(n) => n.as_f64().unwrap(),
            Value::String(s) => s.parse().unwrap(),
            other => panic!("unexpected spend {other}"),
        }
    }
}

fn unique() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{nanos}-{}", COUNTER.fetch_add(1, Ordering::SeqCst))
}

fn hits(state: &Value) -> u64 {
    state["providerHits"].as_u64().unwrap()
}

/// The inference entry points under test. `Completion` and `Chat` share the
/// chat route through the two SDK methods.
#[derive(Clone, Copy, Debug)]
enum Proto {
    Completion,
    Chat,
    Messages,
    Responses,
}

const PROTOS: [Proto; 4] = [
    Proto::Completion,
    Proto::Chat,
    Proto::Messages,
    Proto::Responses,
];

/// What a call returned: the response `id`, and the whole body when the SDK
/// hands back raw JSON.
#[derive(Debug)]
struct Answer {
    id: String,
    body: Option<Value>,
}

impl Proto {
    fn body(self, model: &str, text: &str) -> Value {
        match self {
            Self::Completion | Self::Chat => {
                json!({"model": model, "messages": [{"role": "user", "content": text}]})
            }
            Self::Messages => json!({
                "model": model,
                "max_tokens": 64,
                "messages": [{"role": "user", "content": text}]
            }),
            Self::Responses => json!({"model": model, "input": text}),
        }
    }

    fn params(model: &str, text: &str) -> CompletionParams {
        CompletionParams::new(model, vec![Message::user(text)])
    }

    async fn call(
        self,
        client: &Otari,
        model: &str,
        text: &str,
        options: RequestOptions,
    ) -> Result<Answer, OtariError> {
        let body = self.body(model, text);
        match self {
            Self::Completion => client
                .completion_with_options(Self::params(model, text), options)
                .await
                .map(|c| Answer {
                    id: c.id,
                    body: None,
                }),
            Self::Chat => client
                .chat_with_options(body, options)
                .await
                .map(|c| Answer {
                    id: c.id,
                    body: None,
                }),
            Self::Messages => client.message_with_options(body, options).await.map(raw),
            Self::Responses => client.response_with_options(body, options).await.map(raw),
        }
    }

    async fn call_with_diagnostics(
        self,
        client: &Otari,
        model: &str,
        text: &str,
        options: RequestOptions,
    ) -> Result<(Answer, ResponseMetadata), OtariError> {
        let view = client.with_diagnostics();
        let body = self.body(model, text);
        match self {
            Self::Completion => view
                .completion_with_options(Self::params(model, text), options)
                .await
                .map(|(c, m)| {
                    (
                        Answer {
                            id: c.id,
                            body: None,
                        },
                        m,
                    )
                }),
            Self::Chat => view.chat_with_options(body, options).await.map(|(c, m)| {
                (
                    Answer {
                        id: c.id,
                        body: None,
                    },
                    m,
                )
            }),
            Self::Messages => view
                .message_with_options(body, options)
                .await
                .map(|(v, m)| (raw(v), m)),
            Self::Responses => view
                .response_with_options(body, options)
                .await
                .map(|(v, m)| (raw(v), m)),
        }
    }
}

fn raw(value: Value) -> Answer {
    Answer {
        id: value["id"].as_str().unwrap().to_string(),
        body: Some(value),
    }
}

fn key_for(proto: Proto, case: &str) -> String {
    format!("rust-sdk-{case}-{proto:?}-{}", unique())
}

/// The caller's retry recipe: same request, same key, and wait `Retry-After`
/// on `IdempotencyInFlight`. The SDK never does this by itself.
async fn retry_same_key(
    proto: Proto,
    client: &Otari,
    model: &str,
    key: &str,
) -> (Answer, ResponseMetadata) {
    for _ in 0..10 {
        let options = RequestOptions::new().idempotency_key(key);
        match proto
            .call_with_diagnostics(client, model, "say hi", options)
            .await
        {
            Ok(answer) => return answer,
            Err(OtariError::IdempotencyInFlight(details)) => {
                let wait = details.retry_after_secs().unwrap_or(1);
                tokio::time::sleep(Duration::from_secs(wait)).await;
            }
            Err(other) => panic!("{proto:?}: retry failed: {other:?}"),
        }
    }
    panic!("{proto:?}: still in flight after 10 tries");
}

#[tokio::test]
async fn case_a_lost_response_replays_once_billed() {
    let Some(fx) = Fixture::from_env() else {
        return;
    };
    let _guard = LOCK.lock().await;
    for proto in PROTOS {
        let (user_id, client) = fx.caller("a").await;
        let key = key_for(proto, "a");

        let s0 = fx.state().await;
        fx.control("/drop-next", json!({"count": 1})).await;
        let err = proto
            .call(
                &client,
                &fx.model,
                "say hi",
                RequestOptions::new().idempotency_key(&key),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, OtariError::Http(_)),
            "{proto:?}: a lost response must be an outcome-unknown transport error, got {err:?}"
        );

        let s1 = fx.state().await;
        assert_eq!(
            s1["proxyRequests"].as_u64().unwrap() - s0["proxyRequests"].as_u64().unwrap(),
            1,
            "{proto:?}: the SDK sent the call exactly once"
        );
        let drops0 = s0["drops"].as_array().unwrap().len();
        let drops = s1["drops"].as_array().unwrap();
        assert_eq!(drops.len() - drops0, 1, "{proto:?}");
        let dropped = drops.last().unwrap();
        assert_eq!(dropped["status"], 200, "{proto:?}: {dropped}");
        assert_eq!(dropped["idempotencyKey"], key.as_str(), "{proto:?}");
        let dropped_request_id = dropped["headers"]["otari-request-id"]
            .as_str()
            .unwrap_or_else(|| panic!("{proto:?}: no otari-request-id on {dropped}"))
            .to_string();
        // The raw body, not the fixture's `json` field: that one went through
        // a JavaScript parse, which turns `1.0` into `1`.
        let dropped_json: Value = serde_json::from_str(dropped["body"].as_str().unwrap()).unwrap();
        assert_eq!(hits(&s1) - hits(&s0), 1, "{proto:?}");

        for attempt in ["second", "third"] {
            let (answer, metadata) = retry_same_key(proto, &client, &fx.model, &key).await;
            assert!(
                metadata.idempotent_replayed(),
                "{proto:?} {attempt}: Otari-Idempotent-Replayed missing, so the gateway ran it again"
            );
            assert_eq!(
                metadata.request_id(),
                Some(dropped_request_id.as_str()),
                "{proto:?} {attempt}"
            );
            assert_eq!(answer.id, dropped_json["id"].as_str().unwrap(), "{proto:?}");
            if let Some(body) = &answer.body {
                assert_eq!(body, &dropped_json, "{proto:?} {attempt}");
            }
            assert_eq!(
                metadata.cost().cost_usd(),
                dropped_json["usage"]["cost_usd"].as_str(),
                "{proto:?} {attempt}"
            );
        }

        let s2 = fx.state().await;
        assert_eq!(hits(&s2) - hits(&s0), 1, "{proto:?}: provider ran once");
        assert_eq!(fx.usage_rows(&user_id).await, 1, "{proto:?}");
        let spend = fx.spend(&user_id).await;
        assert!(
            (spend - EXPECTED_SPEND).abs() < 1e-12,
            "{proto:?}: spend {spend}"
        );
        println!(
            "case A {proto:?}: lost -> {err}; replayed twice, request_id {dropped_request_id}, \
             id {}, providerHits +1, 1 usage row, spend {spend}",
            dropped_json["id"]
        );
    }
}

#[tokio::test]
async fn case_b_in_flight_409_then_replay() {
    let Some(fx) = Fixture::from_env() else {
        return;
    };
    let _guard = LOCK.lock().await;
    for proto in PROTOS {
        let (user_id, client) = fx.caller("b").await;
        let key = key_for(proto, "b");
        let s0 = fx.state().await;

        fx.control("/gate", json!({"closed": true})).await;
        let first = {
            let client = client.clone();
            let model = fx.model.clone();
            let key = key.clone();
            tokio::spawn(async move {
                proto
                    .call_with_diagnostics(
                        &client,
                        &model,
                        "say hi",
                        RequestOptions::new().idempotency_key(key),
                    )
                    .await
            })
        };
        let mut started = false;
        for _ in 0..100 {
            if hits(&fx.state().await) > hits(&s0) {
                started = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let second = if started {
            Some(
                proto
                    .call(
                        &client,
                        &fx.model,
                        "say hi",
                        RequestOptions::new().idempotency_key(&key),
                    )
                    .await,
            )
        } else {
            None
        };
        fx.control("/gate", json!({"closed": false})).await;
        assert!(
            started,
            "{proto:?}: the first call never reached the provider"
        );

        let err = second.unwrap().unwrap_err();
        let OtariError::IdempotencyInFlight(details) = &err else {
            panic!("{proto:?}: expected IdempotencyInFlight, got {err:?}");
        };
        assert_eq!(details.status, 409, "{proto:?}");
        assert_eq!(details.retry_after_secs(), Some(5), "{proto:?}");
        assert_eq!(hits(&fx.state().await) - hits(&s0), 1, "{proto:?}");

        let (first_answer, first_meta) = first.await.unwrap().unwrap();
        assert!(!first_meta.idempotent_replayed(), "{proto:?}");
        let (third, third_meta) = retry_same_key(proto, &client, &fx.model, &key).await;
        assert!(third_meta.idempotent_replayed(), "{proto:?}");
        assert_eq!(third.id, first_answer.id, "{proto:?}");
        assert_eq!(
            third_meta.request_id(),
            first_meta.request_id(),
            "{proto:?}"
        );

        assert_eq!(hits(&fx.state().await) - hits(&s0), 1, "{proto:?}");
        assert_eq!(fx.usage_rows(&user_id).await, 1, "{proto:?}");
        println!(
            "case B {proto:?}: 409 IdempotencyInFlight retry_after_secs=5, then replayed id {}",
            third.id
        );
    }
}

/// The gateway's reuse 422 carries no `Otari-Error-Code` and no body code (a
/// plain validation 422 does carry `invalid_request`), so the SDK has no
/// independent signal for key reuse and keeps the 422 an `InvalidRequest`.
#[tokio::test]
async fn case_c_key_reuse_is_refused_without_running() {
    let Some(fx) = Fixture::from_env() else {
        return;
    };
    let _guard = LOCK.lock().await;
    for proto in PROTOS {
        let (user_id, client) = fx.caller("c").await;
        let key = key_for(proto, "c");
        proto
            .call(
                &client,
                &fx.model,
                "say hi",
                RequestOptions::new().idempotency_key(&key),
            )
            .await
            .unwrap();
        let s0 = fx.state().await;
        let rows0 = fx.usage_rows(&user_id).await;

        let err = proto
            .call(
                &client,
                &fx.model,
                "say bye",
                RequestOptions::new().idempotency_key(&key),
            )
            .await
            .unwrap_err();
        let OtariError::InvalidRequest { message, .. } = &err else {
            panic!("{proto:?}: expected InvalidRequest, got {err:?}");
        };
        assert!(message.contains("already used"), "{proto:?}: {message}");
        assert_eq!(err.gateway_code(), None, "{proto:?}");

        assert_eq!(hits(&fx.state().await), hits(&s0), "{proto:?}");
        assert_eq!(fx.usage_rows(&user_id).await, rows0, "{proto:?}");
        println!("case C {proto:?}: 422 -> {err}");
    }
}

#[tokio::test]
async fn case_d_unkeyed_calls_run_twice() {
    let Some(fx) = Fixture::from_env() else {
        return;
    };
    let _guard = LOCK.lock().await;
    for proto in PROTOS {
        let (user_id, client) = fx.caller("d").await;
        let s0 = fx.state().await;
        for _ in 0..2 {
            let (_, metadata) = proto
                .call_with_diagnostics(&client, &fx.model, "say hi", RequestOptions::new())
                .await
                .unwrap();
            assert!(!metadata.idempotent_replayed(), "{proto:?}");
        }
        assert_eq!(hits(&fx.state().await) - hits(&s0), 2, "{proto:?}");
        assert_eq!(fx.usage_rows(&user_id).await, 2, "{proto:?}");
        println!("case D {proto:?}: providerHits +2, 2 usage rows");
    }
}
