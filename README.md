<p align="center">
  <img src="assets/otari-logo.svg" width="320" alt="otari logo"/>
</p>

<div align="center">

# Otari Rust Client SDK

[![License](https://img.shields.io/badge/license-Apache%202.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](https://www.rust-lang.org)
<a href="https://discord.gg/4gf3zXrQUc">
    <img src="https://img.shields.io/static/v1?label=Chat%20on&message=Discord&color=blue&logo=Discord&style=flat-square" alt="Discord">
</a>

**Rust client for [otari](https://github.com/mozilla-ai/otari), the open-source core that powers [otari.ai](https://otari.ai).**
Communicate with any LLM provider through otari using a single, typed interface.

[Python SDK](https://github.com/mozilla-ai/otari-sdk-python) | [TypeScript SDK](https://github.com/mozilla-ai/otari-sdk-ts) | [Go SDK](https://github.com/mozilla-ai/otari-sdk-go) | [Documentation](https://mozilla-ai.github.io/otari/) | [Platform (Beta)](https://otari.ai/)

</div>

> New to otari? The [otari repo](https://github.com/mozilla-ai/otari) explains what it is and why you’d use it.

## Quickstart

The fastest way to start is the **hosted gateway**. Grab a platform token from
[otari.ai](https://otari.ai/), set it in your environment, and the SDK targets
`https://api.otari.ai` automatically, no API key or base URL needed in code.

```bash
export OTARI_AI_TOKEN="your-platform-token"
```

```rust
use otari::{completion, Message, CompletionOptions};

#[tokio::main]
async fn main() -> otari::Result<()> {
    let messages = vec![Message::user("Hello!")];

    // No api_key / api_base: platform mode uses OTARI_AI_TOKEN against the
    // hosted gateway (https://api.otari.ai).
    let response = completion(
        "openai:gpt-4o-mini",
        messages,
        CompletionOptions::default(),
    ).await?;

    println!("{}", response.content().unwrap_or_default());
    Ok(())
}
```

## Installation

### Requirements

- Rust 1.85 or newer
- Either a platform token for the hosted gateway, or a running
  [otari](https://github.com/mozilla-ai/otari) instance for self-hosting

### Install

This crate is not yet published to crates.io (publishing is tracked
separately). Until then, depend on it directly from git:

```toml
[dependencies]
otari = { git = "https://github.com/mozilla-ai/otari-sdk-rust" }
```

## Authentication

There are two ways to authenticate, depending on where the gateway runs.

**Platform mode (recommended)**: uses `Authorization: Bearer` platform-mode
auth against the hosted gateway. Set the platform token in your environment and
leave `api_key` / `api_base` unset; the base URL defaults to
`https://api.otari.ai`:

```bash
export OTARI_AI_TOKEN="your-platform-token"
```

**Self-hosted gateway**: point the SDK at your own gateway with an API key
(sent as the `Otari-Key` header) and an explicit base URL:

```rust
let options = CompletionOptions::with_api_key("your-gateway-key")
    .api_base("http://localhost:8000");
```

Or via environment variables:

```bash
export OTARI_API_KEY="your-gateway-key"
export OTARI_API_BASE="http://localhost:8000"
```

| Variable         | Purpose                                  |
|------------------|------------------------------------------|
| `OTARI_AI_TOKEN` | Platform token for the hosted gateway    |
| `OTARI_API_KEY`  | API key for a self-hosted gateway        |
| `OTARI_API_BASE` | Gateway base URL                         |

## Usage

The high-level free functions (`completion`, `completion_stream`, `rerank`)
build a client per call from `CompletionOptions` / `RerankOptions`. For the
remaining endpoints, build an `Otari` client once with `Otari::from_config` and
call its methods. In every example below, credentials come from the environment
(`Config::default()` / `CompletionOptions::default()`); swap in
`CompletionOptions::with_api_key(...).api_base(...)` or an explicit `Config` for
a self-hosted gateway.

### Chat completions

```rust
use otari::{completion, Message, CompletionOptions};

let messages = vec![
    Message::system("You are a helpful assistant."),
    Message::user("What is the capital of France?"),
];

let response = completion(
    "openai:gpt-4o-mini",
    messages,
    CompletionOptions::default(),
).await?;

println!("{}", response.content().unwrap_or_default());
```

### Streaming

```rust
use otari::{completion_stream, Message, CompletionOptions, ChunkAccumulator};
use futures::StreamExt;

let messages = vec![Message::user("Tell me a story")];

let mut stream = completion_stream(
    "openai:gpt-4o-mini",
    messages,
    CompletionOptions::default(),
).await?;

let mut accumulator = ChunkAccumulator::new();
while let Some(chunk) = stream.next().await {
    let chunk = chunk?;
    if let Some(content) = chunk.content() {
        print!("{}", content);
    }
    accumulator.add(&chunk);
}

println!("\nTotal tokens: {:?}", accumulator.usage);
```

### Responses API

The OpenAI-style Responses API is available on the `Otari` client via
`client.response(...)`. The gateway's responses payload has no single typed
model, so this returns the raw `serde_json::Value`. Use
`client.response_stream(...)` for the streamed form.

```rust
use otari::{Config, Otari};
use serde_json::json;

let client = Otari::from_config(Config::default())?;

let resp = client
    .response(json!({
        "model": "openai:gpt-4o-mini",
        "input": "Write a haiku about the sea.",
    }))
    .await?;

println!("{}", resp["id"]);
```

### Messages API

The Anthropic-style `/messages` endpoint is available via
`client.message(...)`. The request must include `max_tokens`, and the response
is returned as a raw `serde_json::Value`. Use `client.message_stream(...)` for
streaming.

```rust
use otari::{Config, Otari};
use serde_json::json;

let client = Otari::from_config(Config::default())?;

let resp = client
    .message(json!({
        "model": "anthropic:claude-3-5-sonnet",
        "messages": [{"role": "user", "content": "Hello!"}],
        "max_tokens": 256,
    }))
    .await?;

println!("{}", resp["id"]);
```

### Response metadata

Use `with_response_metadata()` on the `Otari` client to read the gateway's
`Otari-Request-ID` from successful Chat, Messages, and Responses calls. The
ID is available in both hosted and standalone deployments.

```rust
use otari::{Config, Otari};
use serde_json::json;

let client = Otari::from_config(Config::default())?;
let response = client
    .with_response_metadata()
    .response(json!({"model": "openai:gpt-4o-mini", "input": "Hello"}))
    .await?;

println!("{:?} {}", response.request_id, response.data["id"]);
```

For streaming calls, read `request_id` as soon as the method returns and poll
the stream in `data`. The ID is `None` if the response omits the header.

#### Per-call diagnostics

`with_diagnostics()` returns a `ResponseMetadata` with every successful Chat,
Messages, and Responses call. It comes only from that call's HTTP response; the
client keeps no "last response" state, so concurrent calls never share it.

```rust
use otari::{Config, InlineCost, Otari};
use serde_json::json;

let client = Otari::from_config(Config::default())?;
let (response, metadata) = client
    .with_diagnostics()
    .response(json!({"model": "openai:gpt-4o-mini", "input": "Hello"}))
    .await?;

println!("{:?} via {:?}", metadata.request_id(), metadata.provider());
if let InlineCost::Reported { cost_usd, pricing_source, .. } = metadata.cost() {
    println!("cost {cost_usd} USD ({pricing_source})");
}
```

| Getter | Source | Meaning |
|---|---|---|
| `request_id()` | `Otari-Request-ID` | The gateway's request ID. |
| `provider()` | `Otari-Provider` | The configured provider instance name (`openai`, `azure-eu`), not necessarily the provider type. |
| `model()` | `Otari-Model` | The model the provider was sent. Omitted for non-ASCII model names, and never inferred from the body. |
| `attempt_count()` | `Otari-Attempt-Count` | How many candidates the request was sent to. |
| `fallback()` | `Otari-Fallback` | Whether a fallback candidate served the call. |
| `deployment_paid()` | `Otari-Deployment-Paid` | Whether the serving deployment is paid. |
| `duration_ms()` | `Otari-Response-Duration-Ms` | Gateway time in milliseconds; for a stream, the time until it opened. |
| `cost()` | Body `usage` | `InlineCost::Reported { cost_usd, pricing_source, tool_cost_usd }` or `InlineCost::NotReported`. |
| `idempotent_replayed()` | `Otari-Idempotent-Replayed` | `true` when the gateway replayed a stored answer for the call's idempotency key; see [Retrying safely](#retrying-safely). |

Every header field is an `Option`. A missing or malformed header makes only
that field `None`, and **absent is not zero**. Cost amounts are the gateway's
six-decimal USD strings, kept verbatim; `"0.000000"` is a reported zero.

`InlineCost::NotReported` means the gateway did not attach a cost to this
response. **It is not the same as unpriced**: it also covers a fixed-amount
estimate, missing provider usage, a stream that errored or was closed early,
and a gateway that does not report cost inline. To recover the settled cost
of a request, for example after an error, look it up with
`GET /api/v1/usage/requests/{request_id}` (the generated
`control_plane::apis::usage_api::usage_get_request_settlement`). It needs the
`usage:read` scope, and a 404 means the request has not settled yet, is
unknown, or is not visible to your key.

Streaming methods return a `StreamWithMetadata`, which yields the same items as
the plain stream. Its header fields are readable as soon as the method returns.
Its cost stays `NotReported` until the terminal usage event (the Chat chunk
with `usage`, Messages `message_delta`, or Responses `response.completed`), so
read `cost()` or `metadata()` after draining the stream. If the stream yields an
error (an error event, a transport failure or a truncated body), the cost goes
back to `NotReported`, and a stream dropped early never reports one.

`with_response_metadata()` and `OtariResponse` are unchanged; `with_diagnostics()`
is a separate view so that existing code that builds or destructures
`OtariResponse` keeps compiling.

### Embeddings

Create embeddings via `client.embedding(...)`, which returns the generated
typed `CreateEmbeddingResponse`.

```rust
use otari::{Config, Otari};
use serde_json::json;

let client = Otari::from_config(Config::default())?;

let resp = client
    .embedding(json!({
        "model": "openai:text-embedding-3-small",
        "input": "The quick brown fox",
    }))
    .await?;

println!("vector length: {}", resp.data[0].embedding.len());
```

### Listing models

List the models the gateway can route to with `client.list_models(...)`. Pass
`Some(provider)` to scope the list to one provider, or `None` for all.

```rust
use otari::{Config, Otari};

let client = Otari::from_config(Config::default())?;

let models = client.list_models(None).await?;
for model in models {
    println!("{}", model.id);
}
```

### Moderation

The `Otari` client exposes a `moderation` method that calls
`POST /api/v1/moderations` and returns an OpenAI-compatible response:

```rust
use otari::{Config, ModerationInput, ModerationParams, Otari};

let client = Otari::from_config(Config::default())?;

let resp = client
    .moderation(
        ModerationParams::new(
            "openai:omni-moderation-latest",
            ModerationInput::Text("hurt someone".into()),
        )
        .with_user("user_123"),
    )
    .await?;

if resp.results[0].flagged {
    println!("unsafe input");
}
```

Only upstream providers with moderation support will succeed; others
return `OtariError::Unsupported { provider, operation: "moderation" }`
(or `"multimodal_moderation"` when the request used image parts).

### Reranking

Rerank documents by relevance to a query with the `rerank` free function.
Results come back sorted by `relevance_score` descending.

```rust
use otari::{rerank, RerankOptions};

let documents = vec![
    "The capital of France is Paris.".to_string(),
    "Bananas are a good source of potassium.".to_string(),
];

let response = rerank(
    "cohere:rerank-v3.5",
    "What is the capital of France?",
    documents,
    RerankOptions::default(),
).await?;

for result in &response.results {
    println!("doc {} scored {}", result.index, result.relevance_score);
}
```

### Image generation

Generate images with `client.image_generation(...)`, which calls
`POST /api/v1/images/generations` and returns the typed `ImagesResponse` from the
generated core (`created` plus `data: Option<Option<Vec<ImgImage>>>`, where each
`ImgImage` carries `url` / `b64_json` / `revised_prompt`):

```rust
use otari::{Config, ImageGenerationParams, Otari};

let client = Otari::from_config(Config::default())?;

let result = client
    .image_generation(
        ImageGenerationParams::new("openai:dall-e-3", "a red bicycle")
            .with_size("1024x1024"),
    )
    .await?;

if let Some(image) = result.data.flatten().and_then(|data| data.into_iter().next()) {
    if let Some(url) = image.url.flatten() {
        println!("{url}");
    }
}
```

### Audio (speech and transcription)

`client.speech(...)` synthesizes text to speech (`POST /api/v1/audio/speech`) and
returns the raw audio as `bytes::Bytes`, since the gateway responds with binary
audio rather than JSON:

```rust
use otari::{Config, Otari, SpeechParams};

let client = Otari::from_config(Config::default())?;

let audio = client
    .speech(SpeechParams::new("openai:tts-1", "Hello there!", "alloy"))
    .await?;
std::fs::write("speech.mp3", &audio)?;
```

`client.transcription(...)` transcribes audio (`POST /api/v1/audio/transcriptions`).
The audio bytes are uploaded as multipart form data, and the result is returned
as a `TranscriptionResult` with exactly one field populated, chosen by the
response content type: `json` (parsed JSON) for the default `json` /
`verbose_json` formats, or `text` (a string) for the `text` / `srt` / `vtt`
formats.

```rust
use otari::{Config, Otari, TranscriptionParams};

let client = Otari::from_config(Config::default())?;
let audio = std::fs::read("speech.mp3")?;

let result = client
    .transcription(
        TranscriptionParams::new("openai:whisper-1", audio).with_filename("speech.mp3"),
    )
    .await?;

if let Some(json) = result.json {
    println!("{}", json["text"]);
} else if let Some(text) = result.text {
    println!("{text}");
}
```

### Batch operations

```rust
use otari::{BatchRequestItem, BatchStatus, Config, CreateBatchParams, Otari};
use serde_json::json;

let client = Otari::from_config(Config::default())?;

let params = CreateBatchParams::new(
    "openai:gpt-4o-mini",
    vec![
        BatchRequestItem {
            custom_id: "req-1".to_string(),
            body: json!({
                "messages": [{"role": "user", "content": "Hello"}],
                "max_tokens": 50,
            }),
        },
    ],
)
.completion_window("24h");

let batch = client.create_batch(params).await?;
println!("Batch ID: {}", batch.id);

// Poll status, fetch results, or cancel (provider scopes the lookup):
let provider = batch.provider.as_deref().unwrap_or("openai");
let batch = client.retrieve_batch(&batch.id, provider).await?;
if batch.status == BatchStatus::Completed {
    let results = client.retrieve_batch_results(&batch.id, provider).await?;
    println!("results: {}", results.results.len());
}
```

### Error handling

```rust
use otari::{completion, OtariError};

match completion(model, messages, options).await {
    Ok(response) => println!("{}", response.content().unwrap_or_default()),
    Err(OtariError::RateLimit { provider, message }) => {
        eprintln!("Rate limited by {}: {}", provider, message);
    }
    Err(OtariError::Authentication { provider, message }) => {
        eprintln!("Auth failed for {}: {}", provider, message);
    }
    Err(OtariError::BudgetExceeded(details)) => {
        eprintln!(
            "Budget exceeded ({:?}), retry after {:?}",
            details.budget_scope, details.retry_after
        );
    }
    Err(e) => eprintln!("Error: {} (request ID {:?})", e, e.request_id()),
}
```

When the gateway sends a machine-readable error code (the `Otari-Error-Code`
header or a `code` field in the body), the SDK classifies the error by that code
before falling back to the HTTP status:

- `OtariError::BudgetExceeded`: `budget_exceeded`.
- `OtariError::PermissionDenied`: policy refusals such as `model_not_allowed`,
  `user_blocked` or `guardrail_violation`. These are not authentication failures.
- `OtariError::ProviderSetup`: setup the operator must fix, such as
  `provider_not_configured` or `provider_credential_rejected`, and any HTTP 424.
- `rate_limited`, `insufficient_funds`, `invalid_model` and
  `context_length_exceeded` map to the existing `RateLimit`, `Provider`,
  `ModelNotFound` and `ContextLengthExceeded` variants.

A 401 or 403 without a recognized code is still `OtariError::Authentication`.
Calls made with an idempotency key map as follows; see
[Retrying safely](#retrying-safely):

| Response or failure | Variant |
|---|---|
| 409 on a keyed chat, messages or responses call | `OtariError::IdempotencyInFlight`, with `retry_after_secs()` (the gateway sends `5`) |
| 409 without a key | unchanged (`BatchNotComplete` for `chat`, `message` and `response`; `Provider` for `completion`) |
| 422 for a key reused with a different request | `OtariError::InvalidRequest`, unchanged |
| Connection lost before the answer arrived | `OtariError::Http`: outcome unknown |
| An SDK timeout expired | `OtariError::Timeout`: outcome unknown |

`PermissionDenied`, `BudgetExceeded`, `ProviderSetup` and `IdempotencyInFlight`
carry a `GatewayErrorDetails` with the status, code,
message, `Otari-Request-ID`, `Retry-After` and `Otari-Budget-Scope` values. The
`status()`, `gateway_code()` and `request_id()` accessors return them; they
return `None` for the older variants, whose fields are unchanged for
compatibility.

The SDK never follows a redirect, because the request carries credentials and a
redirect may name another host. A redirect from the gateway fails with
`OtariError::Http(e)` where `e.is_redirect()` is true; set the base URL to the
address the gateway answers on.

### Retrying safely

A call can fail after the gateway has already run and billed it: the connection
drops on the way back, or an SDK timeout expires first. Retrying blindly could
run and bill the request twice. An idempotency key lets the gateway recognize
the retry and answer it with the stored response instead.

```rust
use otari::{OtariError, RequestOptions};

// Pick the key yourself (a UUIDv4 is a good choice) and keep it for every
// retry of this request. The SDK never makes one up.
let key = "6f1c9a52-6a8e-4c39-9a57-0d1f0b0f1f4e";

let (completion, metadata) = loop {
    let options = RequestOptions::new().idempotency_key(key);
    match client.with_diagnostics().completion_with_options(params.clone(), options).await {
        Ok(answer) => break answer,
        // The first request with this key is still running: wait, then ask again.
        Err(OtariError::IdempotencyInFlight(details)) => {
            let wait = details.retry_after_secs().unwrap_or(5);
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        }
        // Outcome unknown: the gateway may have run it. Retry with the same key.
        Err(OtariError::Http(_) | OtariError::Timeout { .. }) => continue,
        Err(other) => return Err(other),
    }
};
println!("replayed: {}", metadata.idempotent_replayed());
```

Use a real backoff and an attempt limit in place of the bare `continue`.

- **Opt in per call.** The key goes only in the `Idempotency-Key` header, never
  in the body. Pass it through `RequestOptions` to `completion_with_options`,
  `chat_with_options`, `response_with_options` or `message_with_options`, on
  `Otari`, `with_diagnostics()` or `with_response_metadata()`.
- **Buffered calls only.** The gateway ignores the key on streams, embeddings,
  moderation, rerank, images, audio, files, batches, `count_tokens`, models and
  the control plane, so those methods take no `RequestOptions`.
- **Same request, same key.** A retry must send the same body and the same
  values of the headers that shape the request (such as `Otari-Tags`, set
  through default headers). The SDK serializes the same parameters to the same
  bytes. Any change to the request needs a new key.
- **The key is checked locally.** It must be 1 to 255 printable ASCII
  characters with no leading or trailing space, or the call fails with
  `OtariError::InvalidRequest` before anything is sent.
- **The SDK never retries.** Not on a lost connection, a timeout, a 409, a 429
  or a 5xx. You decide when to retry.
- **409 means in progress.** `OtariError::IdempotencyInFlight` means the first
  request with this key has not finished. Wait `retry_after_secs()`, then resend
  with the same key, backing off. Do not switch keys while it is running: a new
  key runs and bills the request again.
- **422 means the key was used for a different request.** The gateway sends no
  error code for this, and plain validation errors are also 422, so the SDK
  reports it as `OtariError::InvalidRequest` with the gateway's message. Use a
  new key.
- **Replays are free.** A replay calls no provider, reserves no budget and
  writes no usage row; it returns the original body (with its
  `usage.cost_usd`) and the original `request_id()`.
  `ResponseMetadata::idempotent_replayed()` reports it.
- **The gateway must have it turned on.** It needs `OTARI_SECRET_KEY` (SQLite
  deployments generate one) and a retention above zero; otherwise the header
  is silently ignored and every retry runs again. A keyed retry with
  `idempotent_replayed()` false tells you that happened.
- **Stored answers expire.** Retention defaults to 24 hours. A keyed retry also
  runs and bills again when the response was over 8 MiB, when
  `OTARI_SECRET_KEY` was rotated, when the gateway died after the provider
  answered but before it stored the result, or when its database was
  unreachable for about a lease. Only a success is stored; after a failure the
  same key runs fresh.

### Timeouts and cancellation

The SDK sets no timeouts by default. `Otari::with_timeouts` adds any of four
independent limits:

| Knob | Applies to | Measured from, to |
|---|---|---|
| `connect` | every request | dial start, to TCP and TLS established |
| `total` | buffered (non-streaming) calls, including `list_models` and the control-plane aliases | request start, to the body read and decoded |
| `headers` | streaming calls | request start, to the status and headers received; defaults to `total` |
| `idle` | stream bodies | last received byte, to the next received byte |

```rust
use std::time::Duration;
use otari::{Otari, Timeout, Timeouts};

let client = Otari::from_config(config)?.with_timeouts(
    Timeouts::new()
        .connect(Duration::from_secs(5))
        .total(Duration::from_secs(120))
        .idle(Duration::from_secs(60)),
)?;

// Per call: clone the client (cheap, it shares the connection pool) and
// override field by field. Unset knobs inherit; `Timeout::Disabled` turns one off.
let stream = client
    .clone()
    .with_timeouts(Timeouts::new().idle(Timeout::Disabled))?
    .completion_stream(params)
    .await?;
```

- `total` never bounds a stream body. For a wall-clock limit on a whole stream,
  wrap its consumption in `tokio::time::timeout`.
- A zero duration is rejected with `OtariError::InvalidRequest`.
- Changing `connect` builds a new connection pool, so the returned client does
  not reuse the original's open connections. The other knobs share the pool.
- The gateway sends a keepalive on idle streams (every 15 s by default), and
  keepalive comments and `ping` events reset `idle`. Set `idle` to at least
  twice the keepalive interval (30 s or more; 60 s is a good default), or a
  slow first token is reported as a stall.

Cancellation is Rust's own: dropping a call's future or a stream closes the
connection and surfaces no error. A caller deadline from
`tokio::time::timeout` yields that call's own `Elapsed`, never an `OtariError`.

| Source | Surfaced as |
|---|---|
| An SDK limit expired | `OtariError::Timeout { phase, after }`, where `phase` is a `TimeoutPhase` (`Connect`, `Headers`, `Total` or `Idle`) and `after` is the configured limit. An `idle` expiry mid-stream is an `Err` item, never a clean end. |
| The caller dropped the future or stream | nothing; the connection is closed |
| The caller's `tokio::time::timeout` | `tokio::time::error::Elapsed` |
| A gateway HTTP 504 | `OtariError::Provider` ("Gateway timeout: ..."), unchanged |
| The connection dropped before the answer arrived | `OtariError::Http(e)`; on a keyed call, the outcome is unknown, so retry with the same key |
| A timeout the SDK did not set (for example on a `reqwest::Client` given to `ControlPlane::new`) | `OtariError::Http(e)` with `e.is_timeout()` true, unchanged |

Calls made directly through `ControlPlane::config()` are bounded by `connect`
and `total` too, and report expiry as the generated core's `reqwest::Error`.

Cancelling a request stops further generation, but the gateway still settles
the work already done, so a cancelled or timed-out call may still be charged.

### Tool calling

```rust
use otari::{completion, Message, CompletionOptions, Tool, ToolChoice};
use serde_json::json;

let weather_tool = Tool::function("get_weather", "Get the current weather")
    .parameters(json!({
        "type": "object",
        "properties": {
            "location": {
                "type": "string",
                "description": "City name"
            }
        },
        "required": ["location"]
    }))
    .build();

let messages = vec![Message::user("What's the weather in Paris?")];
let options = CompletionOptions::default()
    .tools(vec![weather_tool])
    .tool_choice(ToolChoice::auto());

let response = completion("openai:gpt-4o-mini", messages, options).await?;

if let Some(tool_calls) = &response.choices[0].message.tool_calls {
    for call in tool_calls {
        println!("Function: {}", call.function.name);
        println!("Arguments: {}", call.function.arguments);
    }
}
```

### Extended thinking

For models that support extended thinking (reasoning):

```rust
use otari::{completion, Message, CompletionOptions, ReasoningEffort};

let messages = vec![Message::user("Solve this step by step: What is 15% of 240?")];

let options = CompletionOptions::default()
    .reasoning_effort(ReasoningEffort::Medium)
    .max_tokens(16000);

let response = completion(
    "anthropic:claude-3-5-sonnet",
    messages,
    options,
).await?;

// Access reasoning content
if let Some(reasoning) = &response.choices[0].message.reasoning {
    println!("Thinking: {}", reasoning.content);
}
println!("Answer: {}", response.content().unwrap_or_default());
```

### Switching models

Change the model string to route to different upstream providers through the gateway:

```rust
// OpenAI via gateway
let response = completion(
    "openai:gpt-4o", messages.clone(), options.clone()
).await?;

// Anthropic via gateway
let response = completion(
    "anthropic:claude-3-5-sonnet", messages, options
).await?;
```

## Development

```bash
# Build
cargo build --all-features

# Run all checks
cargo fmt --check && cargo clippy --all-features -- -D warnings

# Run tests
cargo test --all-features

# Run the gateway example
cargo run --example gateway_completion

# Build docs
cargo doc --all-features --no-deps --open
```

## Documentation

- **[Full Documentation](https://mozilla-ai.github.io/otari/)** - Complete guides and API reference
- **[Gateway Documentation](https://mozilla-ai.github.io/otari/gateway/overview/)** - Gateway setup and deployment
- **[Python SDK](https://github.com/mozilla-ai/otari-sdk-python)** - The Python SDK
- **[TypeScript SDK](https://github.com/mozilla-ai/otari-sdk-ts)** - The TypeScript SDK for Node.js applications
- **[Go SDK](https://github.com/mozilla-ai/otari-sdk-go)** - The Go SDK
- **[Otari Platform (Beta)](https://otari.ai/)** - Hosted control plane for key management, usage tracking, and cost visibility

## Contributing

We welcome contributions from developers of all skill levels! Please see our [Contributing Guide](CONTRIBUTING.md) or open an issue to discuss changes.

## License

This project is licensed under the Apache License 2.0 - see the [LICENSE](LICENSE) file for details.
