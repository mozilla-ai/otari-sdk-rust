//! Adapter between the shared conformance pack and this SDK's public API.
//!
//! The pack (`tests/conformance/pack/`, vendored byte for byte from
//! `mozilla-ai/otari-sdk-python`) describes each case as the SDK call to make
//! and the abstract outcome to expect. This module spawns the pack's replay
//! server, makes each call through the public `otari` API only, and maps the
//! native result onto the pack's outcome kinds (`kinds.json`).
//!
//! Rust-specific mapping decisions, so a reader can audit them:
//!
//! - Only [`OtariError::PermissionDenied`], [`OtariError::BudgetExceeded`] and
//!   [`OtariError::ProviderSetup`] expose `status`, `code`, `request_id`,
//!   `retry_after` and `budget_scope` (through [`OtariError::gateway_details`]).
//!   The older variants have no such fields, so those expectations are not
//!   compared for them and a note is logged instead.
//! - The SDK has no dedicated variant for HTTP 402 or 504. It reports them as
//!   [`OtariError::Provider`] whose message starts with `Insufficient funds:`
//!   or `Gateway timeout:`, so the adapter maps those prefixes to the
//!   `insufficient_funds` and `timeout` kinds.
//! - A truncated stream and an error frame are both [`OtariError::Streaming`];
//!   the truncation message ends with `the response was truncated`, which the
//!   adapter maps to `stream_truncated`.
//! - Rust enums have no subtyping, so `budget_exceeded` is not also checked
//!   against `permission_denied`.
//! - Stream errors carry only a message, so `error.code` and `error.provider`
//!   are not compared for them.
//! - Chat streams do not surface their terminal (`[DONE]` or a bare EOF after
//!   `finish_reason`), so `stream.terminal` is compared for Responses and
//!   Messages only.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures::StreamExt;
use otari::{CompletionParams, Config, Message, Otari, OtariError};
use serde_json::{json, Value};

/// Root of the vendored pack.
pub const PACK: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/conformance/pack");
/// The repo's strict expected-failure list, kept outside the pack.
pub const XFAIL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/conformance/xfail.json");

/// Upper bound on one case, so a hung stream fails the run instead of stalling it.
const CASE_BOUND: Duration = Duration::from_secs(10);

/// Message suffix the SDK uses for a stream that closed before its terminal.
const TRUNCATED_SUFFIX: &str = "the response was truncated";

// ── Replay server ───────────────────────────────────────────────────

/// The session's replay server.
pub struct ReplayServer {
    pub base_url: String,
    pub manifest_sha256: String,
    pub fixtures_version: u64,
    /// Kept alive for the whole test process: the server exits when this pipe
    /// closes, which happens when the process exits.
    _process: Mutex<(Child, ChildStdin)>,
}

impl ReplayServer {
    /// The SDK base URL for one `<case>@<run>` namespace.
    pub fn case_url(&self, case_id: &str, run: &str) -> String {
        format!("{}/__case/{case_id}@{run}", self.base_url)
    }

    /// What the server recorded for a namespace, long-polling up to `wait_ms`
    /// for a disconnect or a completed response.
    pub async fn observed(&self, case_id: &str, run: &str, wait_ms: u64) -> Value {
        let url = format!(
            "{}/__control/observed/{case_id}@{run}?wait_ms={wait_ms}",
            self.base_url
        );
        reqwest::get(&url)
            .await
            .and_then(reqwest::Response::error_for_status)
            .expect("replay server control route")
            .json()
            .await
            .expect("observed JSON")
    }
}

static SERVER: OnceLock<Option<ReplayServer>> = OnceLock::new();

/// The session's replay server, spawned on first use.
///
/// Returns `None` (the caller skips) when `python3` is missing and `CI` is
/// unset; panics when it is missing under `CI=true`, per the pack's harness
/// contract.
pub fn server() -> Option<&'static ReplayServer> {
    SERVER.get_or_init(spawn).as_ref()
}

fn spawn() -> Option<ReplayServer> {
    // The harness contract: no ambient credentials or base URL. Done here,
    // before any client is built, because every test reaches the server first.
    for var in ["OTARI_API_KEY", "OTARI_AI_TOKEN", "OTARI_API_BASE"] {
        std::env::remove_var(var);
    }

    let spawned = Command::new("python3")
        .args([
            "-I",
            &format!("{PACK}/replay_server.py"),
            "--exit-on-stdin-eof",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            assert!(
                std::env::var("CI").as_deref() != Ok("true"),
                "python3 is required for the conformance suite under CI: {e}"
            );
            eprintln!("skipping conformance suite: python3 not available ({e})");
            return None;
        }
    };
    let stdin = child.stdin.take().expect("piped stdin");
    let mut line = String::new();
    BufReader::new(child.stdout.take().expect("piped stdout"))
        .read_line(&mut line)
        .expect("replay server announcement");
    let hello: Value = serde_json::from_str(&line).expect("announcement JSON");
    Some(ReplayServer {
        base_url: hello["base_url"].as_str().expect("base_url").to_string(),
        manifest_sha256: hello["manifest_sha256"]
            .as_str()
            .expect("digest")
            .to_string(),
        fixtures_version: hello["fixtures_version"]
            .as_u64()
            .expect("fixtures_version"),
        _process: Mutex::new((child, stdin)),
    })
}

/// A fresh `<run>` token, unique within this process.
pub fn run_id(label: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("rust-{}-{label}-{n}", std::process::id())
}

// ── Pack files ──────────────────────────────────────────────────────

fn read_json(path: &Path) -> Value {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

/// Every `cases/*/case.json`, by case id.
pub fn load_cases() -> BTreeMap<String, Value> {
    let dir = PathBuf::from(PACK).join("cases");
    let mut cases = BTreeMap::new();
    for entry in std::fs::read_dir(&dir).expect("cases dir") {
        let path = entry.expect("cases entry").path().join("case.json");
        if path.is_file() {
            let case = read_json(&path);
            let id = case["id"].as_str().expect("case id").to_string();
            cases.insert(id, case);
        }
    }
    cases
}

/// The pack's outcome kinds table.
pub fn load_kinds() -> Value {
    read_json(&PathBuf::from(PACK).join("kinds.json"))["kinds"].clone()
}

/// The repo's `xfail.json`.
pub fn load_xfail() -> BTreeMap<String, Value> {
    serde_json::from_value(read_json(Path::new(XFAIL))).expect("xfail.json is an object")
}

/// Replace `{{call}}` with the 1-based call number.
pub fn expand(value: &Value, call: usize) -> Value {
    match value {
        Value::String(s) => Value::String(s.replace("{{call}}", &call.to_string())),
        other => other.clone(),
    }
}

// ── Running a case ──────────────────────────────────────────────────

/// The request ID a call reported.
#[derive(Debug, Default, PartialEq, Eq)]
pub enum RequestId {
    /// This result type (an older error variant) has no request ID to read.
    #[default]
    NotExposed,
    /// Read through the SDK; `None` when the gateway sent none.
    Reported(Option<String>),
}

/// What one SDK call did, in pack terms.
#[derive(Debug, Default)]
pub struct CallResult {
    /// `ok`, `http_error`, `stream_error`, `cancelled` or `timeout`.
    pub outcome: &'static str,
    pub error: Option<OtariError>,
    /// Items yielded before the error (or in total).
    pub events: usize,
    pub text: String,
    pub request_id: RequestId,
    pub terminal: Option<String>,
    pub usage: Option<Value>,
    pub yielded_after_error: bool,
    pub elapsed_ms: u128,
}

impl CallResult {
    fn failed(error: OtariError, outcome: &'static str) -> Self {
        let request_id = error.gateway_details().map_or(RequestId::NotExposed, |d| {
            RequestId::Reported(d.request_id.clone())
        });
        Self {
            outcome,
            error: Some(error),
            request_id,
            ..Self::default()
        }
    }
}

/// Build the client from `case.call` only: explicit credential, explicit base URL.
pub fn client(call: &Value, base_url: &str) -> Otari {
    let credential = call["credential"].as_str().expect("credential").to_string();
    let config = match call["auth"].as_str() {
        Some("api_key") => Config::new(credential).with_api_base(base_url),
        Some("platform") => Config::default()
            .with_api_base(base_url)
            .with_extra("platform_mode", "true")
            .with_extra("platform_token", credential),
        other => panic!("unknown call.auth {other:?}"),
    };
    Otari::from_config(config).expect("client builds")
}

/// Make `case.call` through the public API and classify the result.
pub async fn run_case(case: &Value, base_url: &str) -> CallResult {
    let call = &case["call"];
    let started = Instant::now();
    let mut outcome = tokio::time::timeout(CASE_BOUND, async {
        if call["stream"].as_bool() == Some(true) {
            run_stream(call, base_url).await
        } else {
            run_unary(call, base_url).await
        }
    })
    .await
    .unwrap_or_else(|_| CallResult {
        outcome: "hung",
        ..CallResult::default()
    });
    if outcome.elapsed_ms == 0 {
        outcome.elapsed_ms = started.elapsed().as_millis();
    }
    outcome
}

fn model(call: &Value) -> &str {
    call["model"].as_str().expect("call.model")
}

fn input(call: &Value) -> &str {
    call["input"].as_str().expect("call.input")
}

fn messages_body(call: &Value) -> Value {
    json!({
        "model": model(call),
        "messages": [{"role": "user", "content": input(call)}],
        "max_tokens": 16,
    })
}

fn responses_body(call: &Value) -> Value {
    json!({"model": model(call), "input": input(call)})
}

fn chat_params(call: &Value) -> CompletionParams {
    CompletionParams::new(model(call), vec![Message::user(input(call))])
}

async fn run_unary(call: &Value, base_url: &str) -> CallResult {
    let client = client(call, base_url);
    let meta = client.with_response_metadata();
    let result = match call["api"].as_str() {
        Some("chat") => meta.completion(chat_params(call)).await.map(|r| {
            let text = r.data.content().unwrap_or_default().to_string();
            (text, r.request_id)
        }),
        Some("messages") => meta.message(messages_body(call)).await.map(|r| {
            let text = r.data["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            (text, r.request_id)
        }),
        Some("responses") => meta.response(responses_body(call)).await.map(|r| {
            let text = r.data["output"][0]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            (text, r.request_id)
        }),
        other => panic!("unknown call.api {other:?}"),
    };
    match result {
        Ok((text, request_id)) => CallResult {
            outcome: "ok",
            text,
            request_id: RequestId::Reported(request_id),
            ..CallResult::default()
        },
        Err(e) => CallResult::failed(e, "http_error"),
    }
}

/// One stream item, normalized across the three protocols.
enum Item {
    Chat(otari::ChatCompletionChunk),
    Raw(Value),
}

type ItemStream =
    std::pin::Pin<Box<dyn futures::Stream<Item = Result<Item, OtariError>> + Send + 'static>>;

async fn open_stream(
    call: &Value,
    client: &Otari,
) -> Result<(ItemStream, Option<String>), OtariError> {
    let meta = client.with_response_metadata();
    match call["api"].as_str() {
        Some("chat") => {
            let r = meta.completion_stream(chat_params(call)).await?;
            Ok((Box::pin(r.data.map(|i| i.map(Item::Chat))), r.request_id))
        }
        Some("responses") => {
            let r = meta.response_stream(responses_body(call)).await?;
            Ok((Box::pin(r.data.map(|i| i.map(Item::Raw))), r.request_id))
        }
        Some("messages") => {
            let r = meta.message_stream(messages_body(call)).await?;
            Ok((Box::pin(r.data.map(|i| i.map(Item::Raw))), r.request_id))
        }
        other => panic!("unknown call.api {other:?}"),
    }
}

async fn run_stream(call: &Value, base_url: &str) -> CallResult {
    let client = client(call, base_url);
    let cancel = &call["cancel"];

    let opened = if let Some(deadline) = cancel["deadline_ms"].as_u64() {
        // Rust's deadline idiom: the timed-out future (and its connection) is
        // dropped, which is the caller cancelling the call.
        let started = Instant::now();
        match tokio::time::timeout(Duration::from_millis(deadline), open_stream(call, &client))
            .await
        {
            Ok(opened) => opened,
            Err(_) => {
                return CallResult {
                    outcome: "cancelled",
                    request_id: RequestId::Reported(None),
                    elapsed_ms: started.elapsed().as_millis(),
                    ..CallResult::default()
                }
            }
        }
    } else {
        open_stream(call, &client).await
    };
    let (mut stream, request_id) = match opened {
        Ok(opened) => opened,
        Err(e) => return CallResult::failed(e, "http_error"),
    };

    let mut out = CallResult {
        outcome: "ok",
        request_id: RequestId::Reported(request_id),
        ..CallResult::default()
    };
    let api = call["api"].as_str().unwrap_or_default();
    let cancel_after = cancel["after_events"].as_u64();

    while let Some(item) = stream.next().await {
        match item {
            Ok(item) => {
                out.events += 1;
                absorb(api, item, &mut out);
                if cancel_after.is_some_and(|n| out.events as u64 >= n) {
                    let started = Instant::now();
                    drop(stream);
                    out.outcome = "cancelled";
                    out.elapsed_ms = started.elapsed().as_millis();
                    return out;
                }
            }
            Err(e) => {
                out.outcome = "stream_error";
                out.error = Some(e);
                out.yielded_after_error = stream.next().await.is_some();
                return out;
            }
        }
    }
    out
}

/// Fold one stream item into the text, terminal and usage seen so far.
fn absorb(api: &str, item: Item, out: &mut CallResult) {
    match item {
        Item::Chat(chunk) => {
            for choice in &chunk.choices {
                if let Some(content) = &choice.delta.content {
                    out.text.push_str(content);
                }
            }
            if let Some(usage) = chunk.usage {
                out.usage = Some(json!({
                    "prompt_tokens": usage.prompt_tokens,
                    "completion_tokens": usage.completion_tokens,
                    "total_tokens": usage.total_tokens,
                }));
            }
        }
        Item::Raw(event) => {
            let kind = event["type"].as_str().unwrap_or_default();
            match (api, kind) {
                ("responses", "response.output_text.delta")
                | ("messages", "content_block_delta") => {
                    let delta = if api == "responses" {
                        &event["delta"]
                    } else {
                        &event["delta"]["text"]
                    };
                    out.text.push_str(delta.as_str().unwrap_or_default());
                }
                ("responses", "response.completed" | "response.incomplete" | "response.failed") => {
                    out.terminal = Some(kind.to_string());
                    let usage = &event["response"]["usage"];
                    if !usage.is_null() {
                        out.usage = Some(usage.clone());
                    }
                }
                ("messages", "message_delta") => {
                    if !event["usage"].is_null() {
                        out.usage = Some(event["usage"].clone());
                    }
                }
                ("messages", "message_stop") => out.terminal = Some(kind.to_string()),
                _ => {}
            }
        }
    }
}

// ── Native error kinds ──────────────────────────────────────────────

/// The pack kind a native error maps to.
pub fn native_kind(error: &OtariError) -> &'static str {
    match error {
        OtariError::RateLimit { .. } => "rate_limit",
        OtariError::Authentication { .. } | OtariError::MissingApiKey { .. } => "authentication",
        OtariError::InvalidRequest { .. } => "invalid_request",
        OtariError::ModelNotFound { .. } => "model_not_found",
        OtariError::ContextLengthExceeded { .. } => "context_length",
        OtariError::PermissionDenied(_) => "permission_denied",
        OtariError::BudgetExceeded(_) => "budget_exceeded",
        OtariError::ProviderSetup(_) => "provider_setup",
        OtariError::Streaming { message, .. } if message.ends_with(TRUNCATED_SUFFIX) => {
            "stream_truncated"
        }
        OtariError::Streaming { .. } => "stream_error",
        OtariError::Provider { message, .. } if message.starts_with("Insufficient funds:") => {
            "insufficient_funds"
        }
        OtariError::Provider { message, .. } if message.starts_with("Gateway timeout:") => {
            "timeout"
        }
        OtariError::Provider { message, .. } if message.starts_with("Upstream provider error:") => {
            "provider_error"
        }
        OtariError::Http(e) if e.is_timeout() => "timeout",
        _ => "api_error",
    }
}

// ── Checking ────────────────────────────────────────────────────────

/// Every way `out` and the server's `observed` record differ from `expect`.
/// `notes` collects expectations this SDK cannot be compared on.
pub fn check(
    case: &Value,
    expect: &Value,
    out: &CallResult,
    observed: &Value,
    calls: usize,
    notes: &mut Vec<String>,
) -> Vec<String> {
    let mut problems = Vec::new();
    if observed["mismatches"]
        .as_array()
        .is_some_and(|m| !m.is_empty())
    {
        problems.push(format!(
            "server conformance_mismatch: {}",
            observed["mismatches"]
        ));
    }
    if observed["requests"].as_u64() != Some(calls as u64) {
        problems.push(format!(
            "server saw {} requests, want {calls} (no retries)",
            observed["requests"]
        ));
    }

    let want = expect["outcome"].as_str().expect("expect.outcome");
    let outcome_ok = match want {
        // For a stream, the typed error must come before any chunk.
        "http_error" => out.outcome == "http_error" && out.events == 0,
        // Truncation is reported with the same variant as an error frame.
        "stream_truncated" => out.outcome == "stream_error",
        other => out.outcome == other,
    };
    if !outcome_ok {
        problems.push(format!(
            "outcome: want {want}, got {} (error={:?}, events={}, text={:?})",
            out.outcome, out.error, out.events, out.text
        ));
        return problems;
    }

    if let Some(want_rid) = expect.get("request_id") {
        // Only older error variants lack it; `check_error` notes which fields.
        if let RequestId::Reported(got) = &out.request_id {
            let want_rid = expand(want_rid, calls);
            if want_rid.as_str() != got.as_deref() {
                problems.push(format!("request_id: want {want_rid}, got {got:?}"));
            }
        }
    }
    if let Some(text) = expect.get("text").and_then(Value::as_str) {
        if text != out.text {
            problems.push(format!("text: want {text:?}, got {:?}", out.text));
        }
    }
    if let Some(stream) = expect.get("stream") {
        check_stream(
            stream,
            out,
            case["call"]["api"].as_str().unwrap_or_default(),
            &mut problems,
            notes,
        );
    }
    if matches!(
        want,
        "http_error" | "stream_error" | "stream_truncated" | "timeout"
    ) {
        if let Some(error) = expect.get("error") {
            check_error(error, out, calls, &mut problems, notes);
        }
    }
    if matches!(want, "stream_error" | "stream_truncated") && out.yielded_after_error {
        problems.push("stream yielded an item after its error".into());
    }

    if case["contract"] == "cancellation" {
        if let Some(within) = expect["client_returns_within_ms"].as_u64() {
            if out.elapsed_ms > u128::from(within) {
                problems.push(format!(
                    "cancel took {} ms, bound {within} ms",
                    out.elapsed_ms
                ));
            }
        }
        if let Some(within) = case["call"]["cancel"]["within_ms"].as_u64() {
            if out.elapsed_ms > u128::from(within) {
                problems.push(format!(
                    "call returned after {} ms, bound {within} ms",
                    out.elapsed_ms
                ));
            }
        }
        if observed["disconnected"] != Value::Bool(true) {
            problems.push("server did not observe the client disconnect".into());
        }
        if observed["completed"].as_u64().unwrap_or(0) != 0 {
            problems.push(format!(
                "server completed the response {} times; want 0",
                observed["completed"]
            ));
        }
    }
    problems
}

fn check_stream(
    expect: &Value,
    out: &CallResult,
    api: &str,
    problems: &mut Vec<String>,
    notes: &mut Vec<String>,
) {
    if let Some(text) = expect.get("text").and_then(Value::as_str) {
        if text != out.text {
            problems.push(format!("stream.text: want {text:?}, got {:?}", out.text));
        }
    }
    if let Some(terminal) = expect.get("terminal") {
        if api == "chat" {
            notes.push("stream.terminal not surfaced for chat; not compared".into());
        } else if terminal.as_str() != out.terminal.as_deref() {
            problems.push(format!(
                "stream.terminal: want {terminal}, got {:?}",
                out.terminal
            ));
        }
    }
    if let Some(usage) = expect.get("usage") {
        let got = out.usage.clone().unwrap_or(Value::Null);
        if *usage != got {
            problems.push(format!("stream.usage: want {usage}, got {got}"));
        }
    }
}

fn check_error(
    expect: &Value,
    out: &CallResult,
    calls: usize,
    problems: &mut Vec<String>,
    notes: &mut Vec<String>,
) {
    let Some(error) = &out.error else {
        // The deadline idiom cancels the future; there is no error value.
        if let Some(kind) = expect.get("kind").and_then(Value::as_str) {
            if kind != out.outcome {
                problems.push(format!(
                    "error.kind: want {kind}, got outcome {}",
                    out.outcome
                ));
            }
        }
        return;
    };
    if let Some(kind) = expect.get("kind").and_then(Value::as_str) {
        let got = native_kind(error);
        if got != kind {
            problems.push(format!("error.kind: want {kind}, got {got} ({error:?})"));
        }
    }

    let Some(details) = error.gateway_details() else {
        let fields: Vec<&str> = [
            "code",
            "status",
            "request_id",
            "retry_after_s",
            "budget_scope",
            "provider",
        ]
        .into_iter()
        .filter(|f| expect.get(*f).is_some())
        .collect();
        if !fields.is_empty() {
            notes.push(format!(
                "{} not exposed on {}; not compared",
                fields.join(", "),
                native_kind(error)
            ));
        }
        return;
    };
    let compare = |name: &str, got: Value, problems: &mut Vec<String>| {
        if let Some(want) = expect.get(name) {
            let want = expand(want, calls);
            if want != got {
                problems.push(format!("error.{name}: want {want}, got {got}"));
            }
        }
    };
    compare("code", json!(details.code), problems);
    compare("status", json!(details.status), problems);
    compare("request_id", json!(details.request_id), problems);
    compare("budget_scope", json!(details.budget_scope), problems);
    let retry = details.retry_after.as_deref().map(|raw| {
        raw.trim()
            .parse::<u64>()
            .map_or_else(|_| json!(raw), |n| json!(n))
    });
    compare("retry_after_s", json!(retry), problems);
}

/// Check `case.expect`, then each `also_acceptable` allowance in turn.
///
/// Returns the primary problems (empty on a match or an allowed match) and the
/// reason of the allowance that matched, if one did.
pub fn evaluate(
    case: &Value,
    out: &CallResult,
    observed: &Value,
    calls: usize,
    notes: &mut Vec<String>,
) -> (Vec<String>, Option<String>) {
    let expect = &case["expect"];
    let problems = check(case, expect, out, observed, calls, notes);
    if problems.is_empty() {
        return (problems, None);
    }
    for allowance in expect["also_acceptable"].as_array().into_iter().flatten() {
        let alt = with_allowance(expect, allowance);
        if check(case, &alt, out, observed, calls, &mut Vec::new()).is_empty() {
            let reason = allowance["reason"].as_str().unwrap_or_default().to_string();
            return (Vec::new(), Some(reason));
        }
    }
    (problems, None)
}

/// `expect` with an allowance's dotted keys applied.
fn with_allowance(expect: &Value, allowance: &Value) -> Value {
    let mut alt = expect.clone();
    if let Some(obj) = alt.as_object_mut() {
        obj.remove("also_acceptable");
    }
    for (key, value) in allowance.as_object().into_iter().flatten() {
        if key == "reason" {
            continue;
        }
        let mut target = &mut alt;
        let mut parts = key.split('.').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                target[part] = value.clone();
            } else {
                if target.get(part).is_none() {
                    target[part] = json!({});
                }
                target = &mut target[part];
            }
        }
    }
    alt
}
