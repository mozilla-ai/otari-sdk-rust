<p align="center">
  <img src="assets/otari-logo.svg" width="320" alt="otari logo"/>
</p>

<div align="center">

# Otari Rust Client SDK

[![Crates.io](https://img.shields.io/crates/v/otari.svg)](https://crates.io/crates/otari)
[![License](https://img.shields.io/badge/license-Apache%202.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](https://www.rust-lang.org)
<a href="https://discord.gg/4gf3zXrQUc">
    <img src="https://img.shields.io/static/v1?label=Chat%20on&message=Discord&color=blue&logo=Discord&style=flat-square" alt="Discord">
</a>

**Rust client for [Otari](https://github.com/mozilla-ai/otari), the open-source AI gateway behind [otari.ai](https://otari.ai).**
Call any model provider through one typed, async interface.

[Python SDK](https://github.com/mozilla-ai/otari-sdk-python) | [TypeScript SDK](https://github.com/mozilla-ai/otari-sdk-ts) | [Go SDK](https://github.com/mozilla-ai/otari-sdk-go) | [Otari docs](https://github.com/mozilla-ai/otari/blob/main/docs/index.md) | [otari.ai](https://otari.ai/)

</div>

The `otari` crate talks to an Otari gateway in either of its two deployments:

- **Hosted**: the Otari platform at [otari.ai](https://otari.ai/), authenticated
  with an API key from one of your workspaces.
- **Self-hosted**: an [Otari gateway](https://github.com/mozilla-ai/otari) you
  run yourself, authenticated with an API key that gateway issued.

The same code works against both; only the environment changes.

## Requirements and installation

### Requirements

- Rust 1.85 or newer
- An async runtime; the examples use [tokio](https://tokio.rs)
- An API key for the hosted platform, or a running self-hosted gateway and one
  of its API keys

### Installation

```bash
cargo add otari
cargo add tokio --features macros,rt-multi-thread
```

The examples below also use `futures` (streaming) and `serde_json` (raw JSON
bodies): `cargo add futures serde_json` when you need them.

`cargo add otari` installs the latest release on crates.io, **0.74.0**.
Sections marked **Unreleased** describe APIs on `main` that are not in 0.74.0
and ship in the next release. To try them now, depend on the repository
instead:

```toml
[dependencies]
otari = { git = "https://github.com/mozilla-ai/otari-sdk-rust" }
```

## Quickstart

This sends one chat completion. It reads everything from the environment, so
no credential goes into your source.

1. Create a project and add the dependencies:

   ```bash
   cargo new otari-quickstart
   cd otari-quickstart
   cargo add otari
   cargo add tokio --features macros,rt-multi-thread
   ```

2. Replace `src/main.rs` with:

   ```rust
   use otari::{completion, CompletionOptions, Message};

   #[tokio::main]
   async fn main() -> Result<(), Box<dyn std::error::Error>> {
       let model = std::env::var("OTARI_MODEL")
           .map_err(|_| "set OTARI_MODEL to a model selector from the Models page")?;

       let response = completion(
           &model,
           vec![Message::user("Say hello in one short sentence.")],
           CompletionOptions::default(),
       )
       .await?;

       println!("{}", response.content().unwrap_or_default());
       Ok(())
   }
   ```

3. Set the environment for your deployment and run it.

   **Hosted (otari.ai)**: in [otari.ai](https://otari.ai/dashboard), open your
   workspace, create a key on its **API keys** page (limit it to the models you
   need under **More options**), and copy a model selector from its **Models**
   page with **Use this model**. See the
   [hosted quickstart](https://github.com/mozilla-ai/otari/blob/main/docs/quickstart.md).

   `OTARI_API_BASE` overrides the hosted default even in hosted mode, and the
   SDK sends your key to whatever it names, so the block sets it first:

   ```bash
   unset OTARI_API_BASE                     # United States: https://api.otari.ai
   # export OTARI_API_BASE="https://eu.api.otari.ai"   # European Union instead
   export OTARI_AI_TOKEN="otk_..."          # the workspace API key
   export OTARI_MODEL="..."                 # the selector you copied
   cargo run
   ```

   The SDK sends the key as `Authorization: Bearer` to that origin.

   **Self-hosted**: start a gateway with the
   [self-hosted quickstart](https://github.com/mozilla-ai/otari/blob/main/docs/self-hosted-quickstart.md),
   create a key on its dashboard's **API keys** page, and copy a model from its
   **Models** page (selectors look like `openai:gpt-4o-mini`).

   `OTARI_AI_TOKEN` wins over `OTARI_API_KEY` when both are set, so the block
   unsets it first:

   ```bash
   unset OTARI_AI_TOKEN                        # otherwise it takes precedence
   export OTARI_API_BASE="http://localhost:8000"
   export OTARI_API_KEY="..."                  # the gateway API key
   export OTARI_MODEL="openai:gpt-4o-mini"
   cargo run
   ```

## Authentication

The SDK picks an auth mode when it builds a client, from the code first and
then the environment:

| Mode | Set | Sent as | Base URL default |
|---|---|---|---|
| Hosted | `OTARI_AI_TOKEN` | `Authorization: Bearer <key>` | `https://api.otari.ai` |
| Self-hosted | `OTARI_API_KEY` and `OTARI_API_BASE` | `Otari-Key: Bearer <key>` | none; the base URL is required |

| Variable | Purpose |
|---|---|
| `OTARI_AI_TOKEN` | API key for the hosted platform (`otk_...`), from a workspace's **API keys** page |
| `OTARI_API_KEY` | API key for a self-hosted gateway |
| `OTARI_API_BASE` | Gateway base URL (origin only, see below) |

Resolution order:

1. An API key passed in code (`CompletionOptions::with_api_key`,
   `RerankOptions { api_key, .. }` or `Config::new`) selects self-hosted mode,
   even when `OTARI_AI_TOKEN` is set.
2. Otherwise `OTARI_AI_TOKEN` selects hosted mode. It wins over
   `OTARI_API_KEY`, so unset it when you target a self-hosted gateway.
3. Otherwise `OTARI_API_KEY` is sent as `Otari-Key`.

The base URL comes from the code (`.api_base(...)`, `Config::with_api_base`),
then `OTARI_API_BASE`, then `https://api.otari.ai` in hosted mode. A base URL
from the code or `OTARI_API_BASE` replaces the hosted default in either mode.
In self-hosted mode with no base URL, building the client fails with
`api_base is required`.

Any origin works, which is how a self-hosted gateway or a test server is
reached. The SDK sends your key to whatever origin is configured, so point it
only at a gateway you trust.

To configure a self-hosted gateway in code instead:

```rust
use otari::{completion, CompletionOptions, Message};

let options = CompletionOptions::with_api_key(std::env::var("OTARI_API_KEY")?)
    .api_base("http://localhost:8000");
let response = completion("openai:gpt-4o-mini", vec![Message::user("Hi")], options).await?;
```

For the `Otari` client, pass `Config::new(key).with_api_base(base)` to
`Otari::from_config`, or `Config::default()` to read the environment.

### Base URL

Set the base URL to the gateway's **origin**: scheme, host and port, such as
`https://api.otari.ai`, `https://eu.api.otari.ai` or `http://localhost:8000`.
The SDK appends `/api/v1/...` to every request itself, and trims a trailing
slash.

Do not append `/api` or `/api/v1`. The gateway docs give
`https://api.otari.ai/api/v1` as the base URL for OpenAI clients, but this SDK
adds that path itself: with `OTARI_API_BASE=https://api.otari.ai/api/v1`,
requests go to `/api/v1/api/v1/...` and every call gets a 404. On the
completion routes that 404 surfaces as `OtariError::ModelNotFound`; other
routes map it differently (the batch routes report it as
`OtariError::Provider`).

## Usage

Every example reads credentials from the environment (`Config::default()`,
`CompletionOptions::default()`), so it runs in either mode. Model selectors
such as `openai:gpt-4o-mini` are self-hosted examples; use one your
deployment's **Models** page or `list_models` returns.

The free functions (`completion`, `completion_stream`, `rerank`) build a
client per call. For everything else, build an `Otari` client once with
`Otari::from_config` and call its methods.

| Endpoint | Rust API | Availability |
|---|---|---|
| `POST /api/v1/chat/completions` | `completion`, `completion_stream`, `Otari::completion`, `Otari::completion_stream`, `Otari::chat` | Published |
| `POST /api/v1/responses` | `Otari::response`, `Otari::response_stream` | Published |
| `POST /api/v1/messages` | `Otari::message`, `Otari::message_stream`, `Otari::count_tokens` | Published |
| `POST /api/v1/embeddings` | `Otari::embedding` | Published |
| `GET /api/v1/models` | `Otari::list_models` | Published |
| `POST /api/v1/moderations` | `Otari::moderation` | Published |
| `POST /api/v1/rerank` | `rerank`, `Otari::rerank` | Published |
| `POST /api/v1/images/generations` | `Otari::image_generation` | Published |
| `POST /api/v1/audio/speech`, `/audio/transcriptions` | `Otari::speech`, `Otari::transcription` | Published |
| `/api/v1/batches` | `Otari::create_batch`, `retrieve_batch`, `cancel_batch`, `list_batches`, `retrieve_batch_results` | Published |
| Keys, users, budgets, pricing, usage | `Otari::control_plane(master_key)` | Published; self-hosted only: these routes take the gateway's master key, which a hosted workspace does not have |
| Response metadata, diagnostics, idempotency keys, timeouts | see the sections below | Unreleased |

**Published** means in the latest crates.io release (0.74.0); **Unreleased**
means on `main` only. Hosted and self-hosted gateways serve the same inference routes. Whether a
model supports a route depends on its provider; check the **Models** page.

### Chat completions

```rust
use otari::{completion, CompletionOptions, Message};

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

To route to another provider, change the model selector, for example
`anthropic:claude-3-5-sonnet`; the rest of the call stays the same.

### Streaming

```rust
use futures::StreamExt;
use otari::{completion_stream, ChunkAccumulator, CompletionOptions, Message};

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
        print!("{content}");
    }
    accumulator.add(&chunk);
}

println!("\nTotal tokens: {:?}", accumulator.usage);
```

Dropping the stream ends its local handling; see
[Timeouts and cancellation](#timeouts-and-cancellation) for what that does
and does not stop. A chat stream ends cleanly on `[DONE]`, or when the body
ends after a choice reported its `finish_reason`. A gateway error event, or a
body that ends before either, ends the stream with one
`OtariError::Streaming` item, and nothing is yielded after it.

`response_stream` and `message_stream` yield raw JSON events. In 0.74.0 they
end on `[DONE]` or at the end of the body: an event that does not decode, or
a transport failure, yields an `OtariError::Streaming` item, but an `error`
event arrives as an ordinary item and a body cut short ends silently.

> **Unreleased.** On `main`, the raw streams know their endings:
>
> | Stream | Ends cleanly on |
> |---|---|
> | `response_stream` | `response.completed`, `response.incomplete` or `response.failed`, or `[DONE]` |
> | `message_stream` | `message_stop`, or `[DONE]` |
>
> An error event, or a body that ends before one of these, ends the stream
> with one `OtariError::Streaming` item, and nothing is yielded after it.
> Messages `ping` events are skipped. `main` also yields the final usage-only
> chunk (`choices: []`) of a chat stream, which 0.74.0 drops.

### Responses API

The OpenAI-style Responses API returns the raw `serde_json::Value`, since the
gateway's responses payload has no single typed model. Use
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

The Anthropic-style `/messages` endpoint requires `max_tokens` and returns a
raw `serde_json::Value`. Use `client.message_stream(...)` for streaming and
`client.count_tokens(...)` for `/messages/count_tokens`.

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

### Embeddings

`client.embedding(...)` returns the generated typed `CreateEmbeddingResponse`.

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

`client.list_models(...)` lists the models the key can route to. Pass
`Some(provider)` to scope it to one provider, or `None` for all. Every key can
read the model list, whatever its scopes.

```rust
use otari::{Config, Otari};

let client = Otari::from_config(Config::default())?;

let models = client.list_models(None).await?;
for model in models {
    println!("{}", model.id);
}
```

### Moderation

`client.moderation(...)` calls `POST /api/v1/moderations` and returns an
OpenAI-compatible response:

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

Only providers with moderation support succeed; others return
`OtariError::Unsupported { provider, operation: "moderation" }` (or
`"multimodal_moderation"` when the request used image parts).

### Reranking

`rerank` returns results sorted by `relevance_score`, highest first.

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

`client.image_generation(...)` calls `POST /api/v1/images/generations` and
returns the generated core's typed `ImagesResponse` (`created` plus
`data: Option<Option<Vec<ImgImage>>>`, where each `ImgImage` carries `url`,
`b64_json` and `revised_prompt`):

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

`client.speech(...)` synthesizes speech (`POST /api/v1/audio/speech`) and
returns the raw audio as `bytes::Bytes`:

```rust
use otari::{Config, Otari, SpeechParams};

let client = Otari::from_config(Config::default())?;

let audio = client
    .speech(SpeechParams::new("openai:tts-1", "Hello there!", "alloy"))
    .await?;
std::fs::write("speech.mp3", &audio)?;
```

`client.transcription(...)` uploads audio as multipart form data
(`POST /api/v1/audio/transcriptions`). The `TranscriptionResult` has exactly
one field set, chosen by the response content type: `json` for the default
`json` and `verbose_json` formats, or `text` for `text`, `srt` and `vtt`.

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

### Tool calling

```rust
use otari::{completion, CompletionOptions, Message, Tool, ToolChoice};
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
use otari::{completion, CompletionOptions, Message, ReasoningEffort};

let messages = vec![Message::user("Solve this step by step: What is 15% of 240?")];

let options = CompletionOptions::default()
    .reasoning_effort(ReasoningEffort::Medium)
    .max_tokens(16000);

let response = completion(
    "anthropic:claude-3-5-sonnet",
    messages,
    options,
).await?;

if let Some(reasoning) = &response.choices[0].message.reasoning {
    println!("Thinking: {}", reasoning.content);
}
println!("Answer: {}", response.content().unwrap_or_default());
```

### Response metadata

> **Unreleased.** Not in 0.74.0.

`with_response_metadata()` on the `Otari` client returns the gateway's
`Otari-Request-ID` with successful Chat, Messages, and Responses calls, in both
hosted and self-hosted deployments.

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

> **Unreleased.** Not in 0.74.0.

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
| `idempotent_replayed()` | `Otari-Idempotent-Replayed` | A `bool`: `true` when the gateway replayed a stored answer for the call's idempotency key, `false` when the header is absent or holds anything else; see [Retrying safely](#retrying-safely). |

Every other header field is an `Option`. A missing or malformed header makes only
that field `None`, and **absent is not zero**. Cost amounts are the gateway's
six-decimal USD strings, kept verbatim; `"0.000000"` is a reported zero.

`InlineCost::NotReported` means the gateway did not attach a cost to this
response. **It is not the same as unpriced**: it also covers a fixed-amount
estimate, missing provider usage, a stream that errored or was closed early,
and a gateway that does not report cost inline. To recover the settled cost
of a request, for example after an error, look it up with
`GET /api/v1/usage/requests/{request_id}` (the generated
`control_plane::apis::usage_api::usage_get_request_settlement`). It needs the
`usage:read` scope when called with an API key, and an API key can look up
only its own requests; the master key can look up any. A 404 means the request has not settled yet, is unknown,
belongs to another key, or wrote no usage row.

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

### Retrying safely

> **Unreleased.** Not in 0.74.0.

A call can fail after the gateway has already run and billed it: the connection
drops on the way back, or an SDK timeout expires first. Retrying blindly could
run and bill the request twice. An idempotency key lets the gateway recognize
the retry and answer it with the stored response instead.

```rust
use std::time::Duration;
use otari::{CompletionParams, Config, Message, Otari, OtariError, RequestOptions};

let client = Otari::from_config(Config::default())?;
let params = CompletionParams::new("openai:gpt-4o-mini", vec![Message::user("Hello")]);

// Create one key per logical operation, once, before the first attempt, and
// reuse it for every retry of that operation. The SDK never makes one up. Use
// `uuid::Uuid::new_v4().to_string()` (the uuid crate) or an ID your
// application already has for the operation.
let order_id = 4217;
let key = format!("order-{order_id}-summary");

const MAX_ATTEMPTS: u32 = 3;
const MAX_WAIT: Duration = Duration::from_secs(30); // cap on any single wait
const RETRY_BUDGET: Duration = Duration::from_secs(60); // cap on all waits together
let mut attempt = 0;
let mut waited = Duration::ZERO;
let (completion, metadata) = loop {
    attempt += 1;
    let options = RequestOptions::new().idempotency_key(key.clone());
    let error = match client.with_diagnostics().completion_with_options(params.clone(), options).await {
        Ok(answer) => break answer,
        Err(error) => error,
    };
    let backoff = Duration::from_secs(1 << attempt); // 2 s, then 4 s
    let wait = match &error {
        // The first request with this key is still running. The gateway's
        // Retry-After is the minimum; add the growing backoff on top of it.
        OtariError::IdempotencyInFlight(details) => {
            Duration::from_secs(details.retry_after_secs().unwrap_or(0)).saturating_add(backoff)
        }
        // Outcome unknown: the gateway may have run it. Retry with the same key.
        OtariError::Http(_) | OtariError::Timeout { .. } => backoff,
        _ => return Err(error),
    };
    // Give up rather than retry early: never shorten a wait to fit a limit.
    if attempt == MAX_ATTEMPTS || wait > MAX_WAIT || waited + wait > RETRY_BUDGET {
        return Err(error);
    }
    tokio::time::sleep(wait).await;
    waited += wait;
};
println!("replayed: {}", metadata.idempotent_replayed());
```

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
- **A 422 may mean the key was used for a different request.** The gateway
  answers 422 both for a key reused with a different request and for a plain
  validation error, with no error code that tells them apart, so a 422 alone
  does not prove a key mismatch. The SDK reports both as
  `OtariError::InvalidRequest` with the gateway's message. Once you know the
  request changed, use a new key.
- **Replays are free.** A replay calls no provider, reserves no budget and
  writes no usage row; it returns the original body (with its
  `usage.cost_usd`) and the original `request_id()`.
  `ResponseMetadata::idempotent_replayed()` reports it.
- **The gateway must have it turned on.** It needs `OTARI_SECRET_KEY` (SQLite
  deployments generate one) and a retention above zero; otherwise the header
  is silently ignored and every retry runs again. A keyed retry with
  `idempotent_replayed()` false leaves the replay unconfirmed: the call may
  have run again, and a fresh run is billed again. It does not prove
  idempotency is off either: the marker may be missing or malformed, the
  stored answer may have expired or not been kept, or the first attempt may
  have failed (see below).
- **Stored answers expire.** Retention defaults to 24 hours. A keyed retry also
  runs and bills again when the response was over 8 MiB, when
  `OTARI_SECRET_KEY` was rotated, when the gateway died after the provider
  answered but before it stored the result, or when its database was
  unreachable for about a lease. Only a success is stored; after a failure the
  same key runs fresh.

### Timeouts and cancellation

> **Unreleased.** `Otari::with_timeouts` and `OtariError::Timeout` are not in
> 0.74.0. Cancelling by dropping a future or a stream works in both.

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
use otari::{CompletionParams, Config, Message, Otari, Timeout, Timeouts};

let client = Otari::from_config(Config::default())?.with_timeouts(
    Timeouts::new()
        .connect(Duration::from_secs(5))
        .total(Duration::from_secs(120))
        .idle(Duration::from_secs(60)),
)?;

// Per call: clone the client (cheap, it shares the connection pool) and
// override field by field. Unset knobs inherit; `Timeout::Disabled` turns one off.
let params = CompletionParams::new("openai:gpt-4o-mini", vec![Message::user("Hello")]);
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

Cancellation is Rust's own: dropping a call's future or a stream ends its
local handling and surfaces no error. The SDK stops reading the response,
and normally the HTTP client then closes or discards the connection, but
neither that nor the provider stopping its generation is guaranteed. A caller deadline from
`tokio::time::timeout` yields that call's own `Elapsed`, never an `OtariError`.

| Source | Surfaced as |
|---|---|
| An SDK limit expired | `OtariError::Timeout { phase, after }`, where `phase` is a `TimeoutPhase` (`Connect`, `Headers`, `Total` or `Idle`) and `after` is the configured limit. An `idle` expiry mid-stream is an `Err` item, never a clean end. |
| The caller dropped the future or stream | nothing; local handling ends |
| The caller's `tokio::time::timeout` | `tokio::time::error::Elapsed` |
| A gateway HTTP 504 | `OtariError::Provider` ("Gateway timeout: ..."), unchanged |
| The connection dropped before the answer arrived | `OtariError::Http(e)`; on a keyed call, the outcome is unknown, so retry with the same key |
| A timeout the SDK did not set (for example on a `reqwest::Client` given to `ControlPlane::new`) | `OtariError::Http(e)` with `e.is_timeout()` true, unchanged |

Calls made directly through `ControlPlane::config()` are bounded by `connect`
and `total` too, and report expiry as the generated core's `reqwest::Error`.

A cancelled or timed-out call may still be charged: the gateway bills the
tokens the provider reported, and by default an estimate of output already
streamed. See
[Cost of a failed or interrupted request](https://github.com/mozilla-ai/otari/blob/main/docs/api-reference.md#cost-of-a-failed-or-interrupted-request).

## Errors

Every call returns `otari::Result<T>`, whose error is `OtariError`. Gateway
HTTP errors map to these variants:

| Variant | On `main` | In 0.74.0 |
|---|---|---|
| `Authentication` | 401 or 403 without a recognized error code | 401 or 403 |
| `PermissionDenied` | Unreleased. Policy refusals: `model_not_allowed`, `model_not_serving`, `user_blocked`, `user_mismatch`, `private_inference_not_allowed`, `country_not_supported`, `web_access_disabled`, `end_user_budget_not_allowed`, `end_user_limit_reached`, `guardrail_violation` | `Authentication` (403) |
| `BudgetExceeded` | Unreleased. `budget_exceeded` (403), with `Otari-Budget-Scope` and `Retry-After` | `Authentication` (403) |
| `ProviderSetup` | Unreleased. Any 424, such as `provider_not_configured`, `provider_credential_rejected` or `guardrail_not_configured`: an operator must fix the gateway; do not retry | `Provider` (`HTTP 424: ...`) |
| `RateLimit` | 429, or `rate_limited` / `upstream_rate_limited` | 429 |
| `ModelNotFound` | 404, or `model_not_found` / `invalid_model` | 404 |
| `ContextLengthExceeded` | `context_length_exceeded` | `Provider` (`HTTP 400: ...`) |
| `InvalidRequest` | A request the SDK cannot serialize (tools, `tool_choice`, `logit_bias`). Unreleased: any other gateway 400 or 422, an invalid idempotency key and a zero timeout (the last two before anything is sent) | Only the serialization failures; a gateway 400 or 422 is `Provider` (`HTTP 400: ...` or `HTTP 422: ...`) |
| `IdempotencyInFlight` | Unreleased. 409 on a chat, messages or responses call sent with an idempotency key | not applicable |
| `BatchNotComplete` | 409 from a batch-results lookup, or from `chat`, `message` or `response` without a key | same |
| `Provider` | 402 and `insufficient_funds` or `pricing_required` ("Insufficient funds"), 5xx, a gateway 504 ("Gateway timeout"), and any other status | same |
| `Streaming` | An error event in a stream, or a stream cut short (Chat, Responses and Messages) | Chat: an error event or a stream cut short. Responses and Messages: only an event that does not decode or a transport failure. See [Streaming](#streaming) |
| `Unsupported` | A provider without moderation support | same |
| `Timeout` | Unreleased. An SDK limit set with `with_timeouts` expired | not applicable |
| `Http` | Transport failures, a redirect (`e.is_redirect()`), and a response body that does not decode on routes read through reqwest, such as `completion` and batches (`e.is_decode()`) | Transport failures and redirects; which routes decode through reqwest may differ |
| `MissingApiKey`, `Serialization` | No token in explicit platform mode; a body that does not decode where the SDK or generated core parses it with `serde_json` (for example `chat`, `message`, `response`, embeddings, moderation and control-plane calls) | Same variants; which routes use `serde_json` may differ |

On `main` (Unreleased), the SDK classifies a failed response in this order:

1. A 400 whose message says the provider does not support moderation is
   `Unsupported` (0.74.0 does this too).
2. A recognized gateway code (the `Otari-Error-Code` header, or `code` in the
   body) decides the variant, whatever the status. It also wins over the
   any-424-is-`ProviderSetup` rule, which applies only when no recognized code
   is present.
3. A 409 on a call sent with an idempotency key is `IdempotencyInFlight`.
4. Otherwise the status decides, as in the table.

Calls that go through the generated core (`list_models`, `image_generation`
and the control plane) see only the response body: they read `code` from it,
but not the `Otari-Error-Code`, `Otari-Request-ID`, `Retry-After` or
`Otari-Budget-Scope` headers, so `request_id()` and the retry and budget
details are `None` for their errors. 0.74.0 maps by status only, after the
moderation check.

This handling works on 0.74.0 and on `main`:

```rust
use otari::{completion, CompletionOptions, Message, OtariError};

let model = std::env::var("OTARI_MODEL").unwrap_or_default();
match completion(&model, vec![Message::user("Hello!")], CompletionOptions::default()).await {
    Ok(response) => println!("{}", response.content().unwrap_or_default()),
    Err(OtariError::Authentication { message, .. }) => {
        eprintln!("Check OTARI_AI_TOKEN, or OTARI_API_KEY and OTARI_API_BASE: {message}");
    }
    Err(OtariError::RateLimit { message, .. }) => eprintln!("Rate limited, retry later: {message}"),
    Err(e @ OtariError::ModelNotFound { .. }) => {
        eprintln!("{e}. Pick a model from the Models page or list_models.");
    }
    Err(e) => eprintln!("Error: {e}"),
}
```

> **Unreleased.** On `main`, the typed variants carry a `GatewayErrorDetails`
> (status, code, message, `Otari-Request-ID`, `Retry-After`,
> `Otari-Budget-Scope`), and `status()`, `gateway_code()` and `request_id()`
> read them from any error (`None` for the older variants):

```rust
use otari::{completion, CompletionOptions, Message, OtariError};

let model = std::env::var("OTARI_MODEL").unwrap_or_default();
match completion(&model, vec![Message::user("Hello!")], CompletionOptions::default()).await {
    Ok(response) => println!("{}", response.content().unwrap_or_default()),
    Err(OtariError::BudgetExceeded(details)) => eprintln!(
        "Budget exceeded ({:?}), retry after {:?} s",
        details.budget_scope,
        details.retry_after_secs()
    ),
    Err(OtariError::PermissionDenied(details)) => {
        eprintln!("Refused by policy ({:?}): {}", details.code, details.message);
    }
    Err(OtariError::ProviderSetup(details)) => {
        eprintln!("The gateway needs setup, do not retry: {}", details.message);
    }
    Err(e) => eprintln!(
        "Error: {e} (status {:?}, code {:?}, request ID {:?})",
        e.status(),
        e.gateway_code(),
        e.request_id()
    ),
}
```

Calls made with an idempotency key (Unreleased) map as follows; see
[Retrying safely](#retrying-safely):

| Response or failure | Variant |
|---|---|
| 409 on a keyed chat, messages or responses call | `OtariError::IdempotencyInFlight`, with `retry_after_secs()` (the gateway sends `5`) |
| 409 without a key | unchanged (`BatchNotComplete` for `chat`, `message` and `response`; `Provider` for `completion`) |
| 422 for a key reused with a different request | `OtariError::InvalidRequest`, unchanged |
| Connection lost before the answer arrived | `OtariError::Http`: outcome unknown |
| An SDK timeout expired | `OtariError::Timeout`: outcome unknown |

The HTTP clients the SDK builds never follow a redirect, because the request
carries credentials and a redirect may name another host. A redirect from the
gateway fails with `OtariError::Http(e)` where `e.is_redirect()` is true; set
the base URL to the address the gateway answers on. A `reqwest::Client` you
supply yourself, in the `Configuration` passed to `ControlPlane::new`, keeps its
own redirect policy.

## Reference and contributing

### Otari documentation

- [Otari docs](https://github.com/mozilla-ai/otari/blob/main/docs/index.md): the gateway, the platform and its concepts
- [Hosted quickstart](https://github.com/mozilla-ai/otari/blob/main/docs/quickstart.md) and [self-hosted quickstart](https://github.com/mozilla-ai/otari/blob/main/docs/self-hosted-quickstart.md)
- [API reference](https://github.com/mozilla-ai/otari/blob/main/docs/api-reference.md): base URLs, authentication and error codes
- [Models](https://github.com/mozilla-ai/otari/blob/main/docs/models.md) and [model providers](https://github.com/mozilla-ai/otari/blob/main/docs/model-providers.md)

### SDK reference

- [API documentation for this crate](https://docs.rs/otari) on docs.rs (0.74.0)
- [Python SDK](https://github.com/mozilla-ai/otari-sdk-python), [TypeScript SDK](https://github.com/mozilla-ai/otari-sdk-ts) and [Go SDK](https://github.com/mozilla-ai/otari-sdk-go)

### Development

```bash
# Build
cargo build --all-features

# Run all checks
cargo fmt --all -- --check && cargo clippy --all-features --all-targets -- -D warnings

# Run tests
cargo test --all-features

# Run the example against a gateway (reads OTARI_* from the environment)
cargo run --example gateway_completion

# Build docs
cargo doc --all-features --no-deps --open
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the full test matrix.

### Contributing

We welcome contributions from developers of all skill levels! Please see our [Contributing Guide](CONTRIBUTING.md) or open an issue to discuss changes.

### License

This project is licensed under the Apache License 2.0. See the [LICENSE](LICENSE) file for details.
