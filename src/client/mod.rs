//! Otari client implementation.
//!
//! Connects to an [Otari gateway](https://github.com/mozilla-ai/otari-sdk-rust)
//! server, which exposes an OpenAI-compatible API that proxies to multiple
//! upstream LLM providers.
//!
//! # Auth modes
//!
//! - **Platform mode**: uses `Authorization: Bearer <token>`. Activated by
//!   setting the `OTARI_AI_TOKEN` env var, or by passing `platform_token` in `Config::extra`. In
//!   platform mode, if no base URL is configured the hosted gateway
//!   (`https://api.otari.ai`) is used by default.
//! - **Non-platform mode**: uses the `Otari-Key: Bearer <key>` header.
//!   The key is optional (the gateway may allow unauthenticated access).
//!
//! # Environment variables
//!
//! - Platform token: `OTARI_AI_TOKEN`.
//! - API base URL: `OTARI_API_BASE`.
//! - API key: `OTARI_API_KEY`.

use eventsource_stream::Eventsource;
use reqwest::header::{HeaderMap, HeaderValue, InvalidHeaderValue, AUTHORIZATION, CONTENT_TYPE};
use reqwest::redirect::Policy;
use reqwest::Client;

use serde::Deserialize;

use crate::config::Config;
use crate::core::{
    append_attempt, append_retry, make_configuration, map_error, map_keyed, map_known_code,
    map_response, resolve_code, ErrorContext,
};
use crate::error::{OtariError, Result};
use crate::timeout::{Limits, TimeoutPhase, Timeouts};
use crate::types::{
    Batch, BatchResult, ChatCompletion, CompletionParams, CompletionStream, CreateBatchParams,
    ImageGenerationParams, ListBatchesOptions, ModerationParams, ModerationResponse, RerankParams,
    RerankResponse, SpeechParams, TranscriptionParams, TranscriptionResult,
};

use crate::_client::apis::{images_api, models_api};
use crate::_client::models as gen_models;

pub mod models;
mod options;
mod response_metadata;

pub use options::RequestOptions;

pub use response_metadata::{
    InlineCost, OtariResponse, ResponseMetadata, StreamWithMetadata, WithDiagnostics,
    WithResponseMetadata,
};

use models::request::GatewayRequest;
use models::response::GatewayResponse;
use models::stream::{GatewayStream, IdleWatch, RawStreamKind};

const OTARI_HEADER_NAME: &str = "Otari-Key";

/// The redirect policy of every HTTP client the SDK builds: refuse.
///
/// reqwest drops `Authorization` when a redirect leaves the host, but it keeps
/// `Otari-Key` and the request body, so following one would hand both to
/// whatever address the response named. The request fails with an error whose
/// [`reqwest::Error::is_redirect`] is true.
fn refuse_redirects() -> Policy {
    Policy::custom(|attempt| {
        attempt.error(
            "the gateway answered with a redirect, which the SDK does not follow; \
             set the base URL to the address the gateway answers on",
        )
    })
}

/// Response header naming the single provider attempt that served a request,
/// as distinct from the whole resolve call that `Otari-Request-ID` names.
const ATTEMPT_ID_HEADER: &str = "Otari-Attempt-ID";

/// Canonical platform token env var (matches the TS/Python SDKs).
const OTARI_AI_TOKEN_ENV: &str = "OTARI_AI_TOKEN";

/// API base URL env var.
const OTARI_API_BASE_ENV: &str = "OTARI_API_BASE";

/// API key env var.
const OTARI_API_KEY_ENV: &str = "OTARI_API_KEY";

/// Default hosted gateway base URL, used in platform mode when no explicit
/// base URL is configured via `Config::api_base` or env.
const HOSTED_API_BASE: &str = "https://api.otari.ai";

/// Path prefix every Otari gateway route lives under.
///
/// The configured base URL is a bare origin (`https://api.otari.ai`), and every
/// endpoint path is relative to this root.
pub const API_ROOT: &str = "/api/v1";

/// User-Agent sent on every request. The hosted gateway's edge rejects
/// requests with no User-Agent (HTTP 403), so always identify the client.
const USER_AGENT: &str = concat!("otari-rust/", env!("CARGO_PKG_VERSION"));

/// The User-Agent string this SDK sends, for the generated-core configuration.
pub(crate) fn user_agent() -> &'static str {
    USER_AGENT
}

/// A header value carrying a credential, marked sensitive so that the
/// `Debug` output of the header map (and of a `reqwest::Client` holding it as
/// a default header) shows `Sensitive` instead of the value.
fn credential_header(value: &str) -> std::result::Result<HeaderValue, InvalidHeaderValue> {
    let mut header = HeaderValue::from_str(value)?;
    header.set_sensitive(true);
    Ok(header)
}

/// Read a configuration env var. An empty or whitespace-only value counts as
/// unset, as an empty one does in the other Otari SDKs: Compose and CI
/// templates export `VAR=` when the host has no value, and that must not
/// select an auth mode or a base URL. Any other value is kept verbatim.
fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// Read the platform token from env.
fn platform_token_from_env() -> Option<String> {
    non_empty_env(OTARI_AI_TOKEN_ENV)
}

/// Read the API base URL from env.
fn api_base_from_env() -> Option<String> {
    non_empty_env(OTARI_API_BASE_ENV)
}

/// Read the API key from env.
fn api_key_from_env() -> Option<String> {
    non_empty_env(OTARI_API_KEY_ENV)
}

/// Otari gateway client.
///
/// # Examples
///
/// ```rust,no_run
/// use otari::{completion, Message, CompletionOptions};
///
/// # async fn example() -> otari::Result<()> {
/// // Self-hosted gateway: API key + explicit base URL (Otari-Key header).
/// // For the hosted gateway, set OTARI_AI_TOKEN in the environment instead
/// // and omit the api_key/api_base (defaults to https://api.otari.ai).
/// let options = CompletionOptions::with_api_key("my-gateway-key")
///     .api_base("http://localhost:8000");
///
/// let response = completion(
///     "openai:gpt-4o-mini",
///     vec![Message::user("Hello!")],
///     options,
/// ).await?;
///
/// println!("{}", response.content().unwrap_or_default());
/// # Ok(())
/// # }
/// ```
///
/// Cloning is cheap: the clone shares the connection pool. Combined with
/// [`Otari::with_timeouts`] this gives one call its own limits:
///
/// ```rust,no_run
/// # use std::time::Duration;
/// # use otari::{CompletionParams, Message, Otari, Timeouts};
/// # async fn example(client: &Otari) -> otari::Result<()> {
/// let params = CompletionParams::new("openai:gpt-4o-mini", vec![Message::user("Hi")]);
/// let stream = client
///     .clone()
///     .with_timeouts(Timeouts::new().idle(Duration::from_secs(60)))?
///     .completion_stream(params)
///     .await?;
/// # let _ = stream;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct Otari {
    client: Client,
    /// The auth headers baked into `client`, kept so it can be rebuilt.
    headers: HeaderMap,
    api_base: String,
    platform_mode: bool,
    timeouts: Timeouts,
}

/// Build a `reqwest::Client` that sends `headers`, refuses redirects, and
/// applies the given connect and whole-request limits.
fn build_client(
    headers: HeaderMap,
    connect: Option<std::time::Duration>,
    total: Option<std::time::Duration>,
) -> Result<Client> {
    let mut builder = Client::builder()
        .user_agent(USER_AGENT)
        .default_headers(headers)
        .redirect(refuse_redirects());
    if let Some(connect) = connect {
        builder = builder.connect_timeout(connect);
    }
    if let Some(total) = total {
        builder = builder.timeout(total);
    }
    builder
        .build()
        .map_err(|e| OtariError::provider_error(format!("Failed to build HTTP client: {e}")))
}

// A few methods here keep an `async` signature with nothing to await, so the
// streaming and non-streaming pairs stay symmetric for callers. Clippy 1.98
// reports those against its trait-implementation lint even though this is an
// inherent impl, so that lint is off for the block.
#[allow(clippy::unused_async_trait_impl)]
impl Otari {
    /// Create a new Otari client from a configuration.
    ///
    /// Auth mode and the base URL are resolved together. In platform mode
    /// (a platform token is available and no explicit API key is set), a
    /// missing base URL defaults to the hosted gateway
    /// (`https://api.otari.ai`). In non-platform mode a base URL is required.
    pub fn from_config(config: Config) -> Result<Self> {
        let platform_token_env = platform_token_from_env();
        let explicit_platform_token = config.extra.get("platform_token").cloned();
        let explicit_platform_mode = config.extra.get("platform_mode").map(|v| v == "true");

        // Resolve auth first so the base-URL decision can agree on whether
        // this is platform mode.
        let (platform_mode, headers) = resolve_auth(
            config.api_key,
            explicit_platform_token,
            explicit_platform_mode,
            platform_token_env,
        )?;

        // Base URL: explicit config, then env. In
        // platform mode, fall back to the hosted gateway default. In
        // non-platform mode, a base URL is required.
        let api_base = config
            .api_base
            .or_else(api_base_from_env)
            .or_else(|| platform_mode.then(|| HOSTED_API_BASE.to_string()))
            .ok_or_else(|| {
                OtariError::provider_error(format!(
                    "api_base is required (set via config or the {OTARI_API_BASE_ENV} env var)"
                ))
            })?
            .trim_end_matches('/')
            .to_string();
        validate_api_base(&api_base)?;

        let client = build_client(headers.clone(), None, None)?;

        Ok(Self {
            client,
            headers,
            api_base,
            platform_mode,
            timeouts: Timeouts::new(),
        })
    }

    /// Return this client with `timeouts` applied over its current ones.
    ///
    /// The merge is field by field: a knob set in `timeouts` replaces the
    /// current value, an unset knob keeps it, and
    /// [`crate::Timeout::Disabled`] turns it off. No knob is set on a new
    /// client, so nothing is bounded unless you call this. See
    /// [`crate::timeout`] for what each knob measures.
    ///
    /// Changing `connect` builds a new connection pool, so the returned client
    /// does not reuse the original's open connections; the other knobs keep
    /// sharing it. To give a single call its own limits, call this on a
    /// [`Clone`] of the client.
    ///
    /// # Errors
    ///
    /// [`OtariError::InvalidRequest`] when a knob is a zero duration.
    pub fn with_timeouts(mut self, timeouts: Timeouts) -> Result<Self> {
        timeouts.validate()?;
        let merged = self.timeouts.merge(timeouts);
        if merged.limits().connect != self.limits().connect {
            self.client = build_client(self.headers.clone(), merged.limits().connect, None)?;
        }
        self.timeouts = merged;
        Ok(self)
    }

    /// The timeouts this client applies.
    pub const fn timeouts(&self) -> &Timeouts {
        &self.timeouts
    }

    pub(crate) fn limits(&self) -> Limits {
        self.timeouts.limits()
    }

    /// Run a buffered call under the `total` limit.
    pub(crate) async fn bounded<T>(
        &self,
        fut: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        let limits = self.limits();
        limits.run(TimeoutPhase::Total, limits.total, fut).await
    }

    /// The idle watch for a stream opened by this client.
    pub(crate) fn idle_watch(&self) -> IdleWatch {
        IdleWatch::new(self.limits().idle)
    }

    /// Returns `true` if the client is using platform mode authentication.
    pub fn is_platform_mode(&self) -> bool {
        self.platform_mode
    }

    /// Returns the resolved base URL (with any trailing slash trimmed).
    ///
    /// In platform mode with no explicit base URL configured, this is the
    /// hosted gateway default (`https://api.otari.ai`).
    pub fn api_base(&self) -> &str {
        &self.api_base
    }

    /// Build a client for the control-plane (management) endpoints
    /// (keys, users, budgets, pricing, usage).
    ///
    /// Those endpoints authenticate with `Authorization: Bearer <admin/master
    /// key>`, distinct from the inference auth. Pass the gateway master key (or
    /// an admin token); call the ergonomic aliases on the returned
    /// [`crate::control_plane::ControlPlane`] (for example
    /// `cp.keys().create(...)`), or reach the generated functions via
    /// [`crate::control_plane::ControlPlane::config`].
    ///
    /// The admin key is only ever taken from this argument: no environment
    /// variable supplies it, and the inference credentials of this client are
    /// not sent to the management endpoints.
    ///
    /// # Errors
    ///
    /// [`OtariError::InvalidRequest`] when `admin_key` is empty, only
    /// whitespace, or not a valid HTTP header value (for example it contains
    /// a line break), or when this client's base URL carries userinfo (which
    /// reqwest would send as Basic auth in place of the admin key). The error
    /// never contains the key or the URL. An error building the
    /// HTTP client is returned as [`OtariError::Provider`].
    pub fn control_plane(
        &self,
        admin_key: impl Into<String>,
    ) -> Result<crate::control_plane::ControlPlane> {
        let admin_key = admin_key.into();
        // reqwest turns URL userinfo into a request-level Basic `Authorization`
        // header that would replace the admin bearer header, so a management
        // client never uses a base URL that carries one.
        if reqwest::Url::parse(&self.api_base)
            .is_ok_and(|url| !url.username().is_empty() || url.password().is_some())
        {
            return Err(OtariError::invalid_request(
                "the control-plane base URL must not contain userinfo",
            ));
        }
        if admin_key.trim().is_empty() {
            return Err(OtariError::invalid_request(
                "the control-plane admin key is empty",
            ));
        }
        // The control-plane endpoints expect `Authorization: Bearer <admin/
        // master key>`. The generated functions read auth from the
        // configuration's `reqwest::Client` default headers (the spec declares
        // no security scheme), so bake the bearer header into a dedicated
        // client rather than relying on `bearer_access_token`.
        let authorization = credential_header(&format!("Bearer {admin_key}")).map_err(|_| {
            OtariError::invalid_request(
                "the control-plane admin key is not a valid HTTP header value",
            )
        })?;
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(AUTHORIZATION, authorization);
        // The generated functions take no per-request options, so the limits
        // go on the client itself, which also bounds raw `config()` callers.
        let limits = self.limits();
        let client = build_client(headers, limits.connect, limits.total)?;

        // Install the configured client directly: `Configuration::new()` would
        // build (and could panic building) a default client of its own.
        let config = make_configuration(&self.api_base, client);
        Ok(crate::control_plane::ControlPlane::with_limits(
            config, limits,
        ))
    }

    /// Build a generated-core [`Configuration`] for the typed inference and
    /// management endpoints, reusing this client's already-authenticated
    /// `reqwest::Client` (per-mode auth header baked into its default headers).
    fn gen_config(&self) -> crate::_client::apis::configuration::Configuration {
        make_configuration(&self.api_base, self.client.clone())
    }

    /// Build the absolute URL of a gateway route.
    ///
    /// `route` is the path below [`API_ROOT`], with a leading slash and any
    /// query string (for example `/chat/completions`).
    fn api_url(&self, route: &str) -> String {
        format!("{}{API_ROOT}{route}", self.api_base)
    }

    // ----- Completion operations -----

    /// Opt in to the gateway's request ID on successful inference responses.
    pub fn with_response_metadata(&self) -> WithResponseMetadata<'_> {
        WithResponseMetadata::new(self)
    }

    /// Opt in to per-call diagnostics on successful inference responses: the
    /// request ID, the served-by headers, and the cost reported inline.
    pub const fn with_diagnostics(&self) -> WithDiagnostics<'_> {
        WithDiagnostics::new(self)
    }

    /// Create a chat completion.
    pub async fn completion(&self, params: CompletionParams) -> Result<ChatCompletion> {
        self.completion_with_options(params, RequestOptions::new())
            .await
    }

    /// Create a chat completion with per-call [`RequestOptions`], such as an
    /// idempotency key.
    ///
    /// # Errors
    ///
    /// [`OtariError::InvalidRequest`] before any request is sent when the key
    /// breaks the rules on [`RequestOptions::idempotency_key`], and
    /// [`OtariError::IdempotencyInFlight`] when the gateway is still running
    /// the first request with the same key. The SDK never retries.
    pub async fn completion_with_options(
        &self,
        params: CompletionParams,
        options: RequestOptions,
    ) -> Result<ChatCompletion> {
        self.bounded(async {
            let response = self.post_completion(params, &options).await?;
            decode_completion(response).await
        })
        .await
    }

    async fn post_completion(
        &self,
        params: CompletionParams,
        options: &RequestOptions,
    ) -> Result<reqwest::Response> {
        let body: GatewayRequest = params.try_into()?;
        let request = self.client.post(self.api_url("/chat/completions"));
        let (request, keyed) = options.apply(request)?;

        let response = request.json(&body).send().await?;

        let status = response.status().as_u16();
        if status != 200 {
            return Err(convert_error_keyed(response, keyed).await);
        }

        Ok(response)
    }

    /// Create a streaming chat completion.
    ///
    /// If the connection closes cleanly before the `[DONE]` sentinel and no
    /// choice has reported a `finish_reason`, the stream ends with an
    /// [`OtariError::Streaming`] item, because the completion was truncated.
    /// A gateway error event also ends the stream with one
    /// [`OtariError::Streaming`] item, and with `include_usage` the final
    /// chunk carries the token usage and no choices.
    pub async fn completion_stream(&self, params: CompletionParams) -> Result<CompletionStream> {
        let (response, model) = self.open_completion_stream(params).await?;
        let idle = self.idle_watch();
        let stream = GatewayStream::new(decode_events(response, &idle), model).try_into()?;
        Ok(idle.wrap(stream))
    }

    async fn open_completion_stream(
        &self,
        params: CompletionParams,
    ) -> Result<(reqwest::Response, String)> {
        let model = params.model_id.clone();
        let body = TryInto::<GatewayRequest>::try_into(params)?.stream();

        let request = self
            .client
            .post(self.api_url("/chat/completions"))
            .json(&body);

        let response = self.open_event_stream(request).await?;

        Ok((response, model))
    }

    // ----- Rerank operations -----

    /// Rerank documents by relevance to a query.
    pub async fn rerank(&self, params: RerankParams) -> Result<RerankResponse> {
        self.bounded(async {
            let body = models::rerank::GatewayRerankRequest::from(params);

            let response = self
                .client
                .post(self.api_url("/rerank"))
                .json(&body)
                .send()
                .await
                .map_err(OtariError::from)?;

            let status = response.status().as_u16();
            if status != 200 {
                return Err(convert_error(response).await);
            }

            response
                .json::<RerankResponse>()
                .await
                .map_err(OtariError::from)
        })
        .await
    }

    // ----- Batch operations -----

    /// Create a batch job.
    pub async fn create_batch(&self, params: CreateBatchParams) -> Result<Batch> {
        self.bounded(async {
            let route = "/batches";
            let response = self
                .client
                .post(self.api_url(route))
                .json(&params)
                .send()
                .await?;
            if response.status().as_u16() != 200 {
                return Err(convert_batch_error(response, route).await);
            }
            Ok(response.json::<Batch>().await?)
        })
        .await
    }

    /// Retrieve the status of a batch job.
    pub async fn retrieve_batch(&self, batch_id: &str, provider: &str) -> Result<Batch> {
        self.bounded(async {
            let route = format!("/batches/{batch_id}");
            let response = self
                .client
                .get(self.api_url(&route))
                .query(&[("provider", provider)])
                .send()
                .await?;
            if response.status().as_u16() != 200 {
                return Err(convert_batch_error(response, &route).await);
            }
            Ok(response.json::<Batch>().await?)
        })
        .await
    }

    /// Cancel a batch job.
    pub async fn cancel_batch(&self, batch_id: &str, provider: &str) -> Result<Batch> {
        self.bounded(async {
            let route = format!("/batches/{batch_id}/cancel");
            let response = self
                .client
                .post(self.api_url(&route))
                .query(&[("provider", provider)])
                .send()
                .await?;
            if response.status().as_u16() != 200 {
                return Err(convert_batch_error(response, &route).await);
            }
            Ok(response.json::<Batch>().await?)
        })
        .await
    }

    /// List batch jobs for a provider.
    pub async fn list_batches(
        &self,
        provider: &str,
        options: ListBatchesOptions,
    ) -> Result<Vec<Batch>> {
        self.bounded(async {
            let route = "/batches";
            let mut query: Vec<(&str, String)> = vec![("provider", provider.to_string())];
            if let Some(after) = &options.after {
                query.push(("after", after.clone()));
            }
            if let Some(limit) = options.limit {
                query.push(("limit", limit.to_string()));
            }
            let response = self
                .client
                .get(self.api_url(route))
                .query(&query)
                .send()
                .await?;
            if response.status().as_u16() != 200 {
                return Err(convert_batch_error(response, route).await);
            }
            #[derive(Deserialize)]
            struct ListResponse {
                data: Vec<Batch>,
            }
            let list_resp: ListResponse = response.json().await?;
            Ok(list_resp.data)
        })
        .await
    }

    /// Retrieve the results of a completed batch job.
    pub async fn retrieve_batch_results(
        &self,
        batch_id: &str,
        provider: &str,
    ) -> Result<BatchResult> {
        self.bounded(async {
            let route = format!("/batches/{batch_id}/results");
            let response = self
                .client
                .get(self.api_url(&route))
                .query(&[("provider", provider)])
                .send()
                .await?;
            if response.status().as_u16() != 200 {
                return Err(convert_batch_error(response, &route).await);
            }
            Ok(response.json::<BatchResult>().await?)
        })
        .await
    }

    // ----- Moderation -----

    /// Call `POST /api/v1/moderations` on the gateway.
    ///
    /// Auth headers (`Authorization` / `Otari-Key`) are already injected
    /// as default headers on the inner HTTP client.
    ///
    /// When `params.include_raw` is `true`, `?include_raw=true` is appended
    /// to the URL instead of being sent in the JSON body.
    ///
    /// # Errors
    ///
    /// - [`OtariError::Unsupported`] if the gateway reports the chosen
    ///   upstream provider does not support moderation (or multimodal
    ///   moderation input).
    /// - Other [`OtariError`] variants for standard HTTP error mapping,
    ///   transport failures, and deserialization errors.
    pub async fn moderation(&self, params: ModerationParams) -> Result<ModerationResponse> {
        self.bounded(async {
            let mut url = self.api_url("/moderations");
            if params.include_raw {
                url.push_str("?include_raw=true");
            }

            let body = serde_json::to_value(&params)?;
            let response = self.client.post(&url).json(&body).send().await?;

            if !response.status().is_success() {
                return Err(convert_error(response).await);
            }

            let body_bytes = response.bytes().await?;
            serde_json::from_slice::<ModerationResponse>(&body_bytes).map_err(OtariError::from)
        })
        .await
    }

    // ----- Images -----

    /// Generate images from a text prompt (`POST /api/v1/images/generations`).
    ///
    /// Returns the generated typed [`gen_models::ImagesResponse`]
    /// (`created`, `data: Option<Option<Vec<ImgImage>>>`, plus the optional
    /// `background` / `output_format` / `quality` / `size` / `usage` fields).
    /// Each [`gen_models::ImgImage`] carries `url` / `b64_json` /
    /// `revised_prompt`. The regenerated core now types this response, so the
    /// parsed JSON is deserialized into the model rather than returned as a raw
    /// [`serde_json::Value`]. This goes through the generated [`images_api`]
    /// function, reusing this client's already-authenticated `reqwest::Client`
    /// (auth headers apply in both modes).
    pub async fn image_generation(
        &self,
        params: ImageGenerationParams,
    ) -> Result<gen_models::ImagesResponse> {
        self.bounded(async {
            let mut request = gen_models::ImageGenerationRequest::new(
                params.model.clone(),
                params.prompt.clone(),
            );
            request.n = params.n.map(Some);
            request.quality = params.quality.map(Some);
            request.response_format = params.response_format.map(Some);
            request.size = params.size.map(Some);
            request.style = params.style.map(Some);
            request.user = params.user.map(Some);

            images_api::images_create_image(&self.gen_config(), request)
                .await
                .map_err(map_error)
        })
        .await
    }

    // ----- Audio -----

    /// Synthesize speech (text-to-speech), returning raw audio bytes
    /// (`POST /api/v1/audio/speech`).
    ///
    /// The gateway returns binary audio (`audio/mpeg` by default) with no JSON
    /// response model, so the generated core (which only decodes JSON) cannot
    /// handle it. This posts over the same raw `reqwest::Client` used by the
    /// streaming path, with the per-mode auth header already baked in, and
    /// returns the response body bytes. Non-2xx responses map through the shared
    /// error table.
    pub async fn speech(&self, params: SpeechParams) -> Result<bytes::Bytes> {
        self.bounded(async {
            let mut body = serde_json::json!({
                "model": params.model,
                "input": params.input,
                "voice": params.voice,
            });
            let obj = body.as_object_mut().expect("body is an object");
            if let Some(response_format) = params.response_format {
                obj.insert("response_format".to_string(), response_format.into());
            }
            if let Some(speed) = params.speed {
                obj.insert("speed".to_string(), speed.into());
            }
            if let Some(instructions) = params.instructions {
                obj.insert("instructions".to_string(), instructions.into());
            }
            if let Some(user) = params.user {
                obj.insert("user".to_string(), user.into());
            }

            let request = self.client.post(self.api_url("/audio/speech")).json(&body);
            let response = self.send_raw(request).await?;
            response.bytes().await.map_err(OtariError::from)
        })
        .await
    }

    /// Transcribe audio to text (`POST /api/v1/audio/transcriptions`).
    ///
    /// `params.file` is uploaded as multipart form data (the `file` part); the
    /// model and other parameters are sent as form fields. The generated core
    /// types the file as a `String`, so it cannot perform this upload; instead
    /// this posts a `reqwest::multipart::Form` over the same authenticated raw
    /// client used by the streaming path.
    ///
    /// Returns a [`TranscriptionResult`] whose populated field is chosen by the
    /// response content type: `json` for JSON response formats (the default
    /// `json` / `verbose_json`), or `text` for the plain `text` / `srt` / `vtt`
    /// formats (the gateway returns those as `text/plain`).
    pub async fn transcription(&self, params: TranscriptionParams) -> Result<TranscriptionResult> {
        self.bounded(async {
            let file_part = reqwest::multipart::Part::bytes(params.file).file_name(params.filename);
            let mut form = reqwest::multipart::Form::new()
                .text("model", params.model)
                .part("file", file_part);
            if let Some(language) = params.language {
                form = form.text("language", language);
            }
            if let Some(prompt) = params.prompt {
                form = form.text("prompt", prompt);
            }
            if let Some(response_format) = params.response_format {
                form = form.text("response_format", response_format);
            }
            if let Some(temperature) = params.temperature {
                form = form.text("temperature", temperature.to_string());
            }
            if let Some(user) = params.user {
                form = form.text("user", user);
            }

            let request = self
                .client
                .post(self.api_url("/audio/transcriptions"))
                .multipart(form);
            let response = self.send_raw(request).await?;

            let is_json = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|ct| ct.contains("application/json"));

            let bytes = response.bytes().await?;
            if is_json {
                let json = serde_json::from_slice::<serde_json::Value>(&bytes)
                    .map_err(OtariError::from)?;
                Ok(TranscriptionResult {
                    json: Some(json),
                    text: None,
                })
            } else {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                Ok(TranscriptionResult {
                    json: None,
                    text: Some(text),
                })
            }
        })
        .await
    }

    /// Send a pre-built raw request, mapping non-2xx responses through the
    /// shared error table (`otari-attempt-id` / `retry-after` honored).
    ///
    /// Used by the audio endpoints (binary speech, multipart transcription),
    /// which do not fit the generated JSON core but still reuse the same
    /// authenticated `reqwest::Client` and error mapping as the rest of the SDK.
    async fn send_raw(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        let response = request.send().await?;

        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(response);
        }

        let ctx = ErrorContext::from_headers(response.headers());
        let text = response.text().await.unwrap_or_default();
        Err(map_response(status, &text, &ctx))
    }

    // ----- Generated-core typed endpoints -----
    //
    // These ergonomic methods mirror the Python reference: shape a JSON body,
    // POST it to the gateway, deserialize the response into the OpenAPI-
    // generated typed response model, and map non-2xx responses to a typed
    // `OtariError`. `list_models` (no request body) goes through the generated
    // GET function directly.
    //
    // NOTE (divergence from the Python reference): the Rust generator collapses
    // the inference *request* unions destructively (e.g. `ChatMessageInput.role`
    // accepts only `function`, `EmbeddingRequest.input` / `ModerationRequest.
    // input` become structs that reject a plain string). So unlike Python's
    // `Model.from_dict`, the generated Rust *request* models cannot be built
    // from a natural JSON body. We therefore send the caller's JSON straight to
    // the wire (the gateway is the source of truth for request validation) and
    // only use the generated models for the typed *responses*, which
    // deserialize correctly (verified for chat / embedding / rerank /
    // moderation / models). `/messages` and `/responses` have no usable typed
    // response model, so they return a raw `serde_json::Value`.

    /// Create a chat completion through the generated typed core.
    ///
    /// Returns the generated [`gen_models::ChatCompletion`]. Use
    /// [`Self::completion`] for the hand-written ergonomic response type, or
    /// [`Self::completion_stream`] for streaming.
    ///
    /// `body` is the request payload (`model`, `messages`, and any optional
    /// fields such as `temperature`, `tools`, `guardrails`).
    pub async fn chat(&self, body: serde_json::Value) -> Result<gen_models::ChatCompletion> {
        self.post_typed("/chat/completions", &body).await
    }

    /// [`Self::chat`] with per-call [`RequestOptions`], such as an idempotency
    /// key. See [`Self::completion_with_options`] for the errors.
    pub async fn chat_with_options(
        &self,
        body: serde_json::Value,
        options: RequestOptions,
    ) -> Result<gen_models::ChatCompletion> {
        self.post_typed_with("/chat/completions", &body, &options)
            .await
    }

    /// Create a response via the OpenAI-style Responses API.
    ///
    /// The gateway's responses payload has no single typed model, so this
    /// returns the raw [`serde_json::Value`]. For streaming responses, use
    /// [`Self::response_stream`].
    pub async fn response(&self, body: serde_json::Value) -> Result<serde_json::Value> {
        self.post_typed("/responses", &body).await
    }

    /// [`Self::response`] with per-call [`RequestOptions`], such as an
    /// idempotency key. See [`Self::completion_with_options`] for the errors.
    pub async fn response_with_options(
        &self,
        body: serde_json::Value,
        options: RequestOptions,
    ) -> Result<serde_json::Value> {
        self.post_typed_with("/responses", &body, &options).await
    }

    /// Create an Anthropic-style message via the gateway `/messages` endpoint.
    ///
    /// This endpoint has no OpenAI-SDK seam and was previously missing from the
    /// SDK. Returns the raw [`serde_json::Value`] response. For streaming, use
    /// [`Self::message_stream`].
    ///
    /// `body` must include `model`, `messages`, and `max_tokens` (required by
    /// `/messages`), plus any optional fields (`system`, `temperature`,
    /// `tools`, `thinking`, ...).
    ///
    /// Returns a raw `Value`: the generated `MessageResponse` model collapses
    /// the Anthropic content-block union into a single over-constrained struct
    /// that cannot deserialize a real response (it requires `text`,
    /// `signature`, `thinking`, `data`, ... all at once, and types `model` as
    /// an empty struct rather than a string).
    pub async fn message(&self, body: serde_json::Value) -> Result<serde_json::Value> {
        self.post_typed("/messages", &body).await
    }

    /// [`Self::message`] with per-call [`RequestOptions`], such as an
    /// idempotency key. See [`Self::completion_with_options`] for the errors.
    pub async fn message_with_options(
        &self,
        body: serde_json::Value,
        options: RequestOptions,
    ) -> Result<serde_json::Value> {
        self.post_typed_with("/messages", &body, &options).await
    }

    /// Count input tokens for an Anthropic-style message request via the
    /// gateway `/api/v1/messages/count_tokens` endpoint.
    ///
    /// Counts the tokens a `/messages` request would consume without generating
    /// a response, so `max_tokens` is not part of the body. Returns the
    /// generated typed [`gen_models::CountTokensResponse`], whose
    /// `input_tokens` field deserializes cleanly (unlike the `/messages`
    /// response).
    ///
    /// `body` must include `model` and `messages`, plus any optional fields
    /// (`system`, `tools`, `tool_choice`, `thinking`, ...).
    pub async fn count_tokens(
        &self,
        body: serde_json::Value,
    ) -> Result<gen_models::CountTokensResponse> {
        self.post_typed("/messages/count_tokens", &body).await
    }

    /// Create embeddings for the given input through the generated typed core.
    pub async fn embedding(
        &self,
        body: serde_json::Value,
    ) -> Result<gen_models::CreateEmbeddingResponse> {
        self.post_typed("/embeddings", &body).await
    }

    /// Classify text against the gateway moderation endpoint, returning the
    /// generated typed [`gen_models::ModerationResponse`].
    ///
    /// This is the generated-core counterpart to [`Self::moderation`] (which
    /// returns the hand-written response type). `include_raw` maps to the
    /// `?include_raw=true` query parameter.
    pub async fn moderate(
        &self,
        body: serde_json::Value,
        include_raw: bool,
    ) -> Result<gen_models::ModerationResponse> {
        let route = if include_raw {
            "/moderations?include_raw=true"
        } else {
            "/moderations"
        };
        self.post_typed(route, &body).await
    }

    /// Rerank documents by relevance, returning the generated typed
    /// [`gen_models::RerankResponse`].
    ///
    /// This is the generated-core counterpart to [`Self::rerank`] (which
    /// returns the hand-written response type).
    pub async fn rerank_typed(
        &self,
        body: serde_json::Value,
    ) -> Result<gen_models::RerankResponse> {
        self.post_typed("/rerank", &body).await
    }

    /// List available models from the gateway.
    ///
    /// Pass `provider` to scope the list to one provider. This goes through the
    /// generated GET function (no request body to shape).
    pub async fn list_models(
        &self,
        provider: Option<&str>,
    ) -> Result<Vec<gen_models::ModelObject>> {
        self.bounded(async {
            models_api::models_list_models(&self.gen_config(), provider, None)
                .await
                .map(|resp| resp.data)
                .map_err(map_error)
        })
        .await
    }

    /// Deserialize the successful JSON response as `R`. Use `serde_json::Value`
    /// for endpoints without a usable typed model.
    async fn post_typed<R: serde::de::DeserializeOwned>(
        &self,
        route: &str,
        body: &serde_json::Value,
    ) -> Result<R> {
        self.post_typed_with(route, body, &RequestOptions::new())
            .await
    }

    async fn post_typed_with<R: serde::de::DeserializeOwned>(
        &self,
        route: &str,
        body: &serde_json::Value,
        options: &RequestOptions,
    ) -> Result<R> {
        self.bounded(async {
            let response = self.post_json(route, body, options).await?;
            decode_typed(response).await
        })
        .await
    }

    /// POST JSON and map non-2xx responses through the shared error table.
    async fn post_json(
        &self,
        route: &str,
        body: &serde_json::Value,
        options: &RequestOptions,
    ) -> Result<reqwest::Response> {
        let request = self.client.post(self.api_url(route));
        let (request, keyed) = options.apply(request)?;
        let response = request.json(body).send().await?;

        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let ctx = ErrorContext::from_headers(response.headers()).keyed(keyed);
            let text = response.text().await.unwrap_or_default();
            return Err(map_response(status, &text, &ctx));
        }

        Ok(response)
    }

    /// Stream a Responses-API response as raw JSON events.
    ///
    /// The generated core can't stream, so this uses the same hand-written
    /// `eventsource-stream` shim as [`Self::completion_stream`], yielding the
    /// raw parsed event values (the responses event stream has no single typed
    /// chunk model). `body` should NOT set `stream`; it is forced on here.
    ///
    /// The stream ends after `response.completed`, `response.incomplete` or
    /// `response.failed` (which is yielded like any other event) or on
    /// `[DONE]`. An error event ends it with one [`OtariError::Streaming`]
    /// item, and so does a body that closes before a terminal event.
    pub async fn response_stream(
        &self,
        body: serde_json::Value,
    ) -> Result<crate::types::RawValueStream> {
        self.raw_stream("/responses", body, RawStreamKind::Responses)
            .await
    }

    /// Stream an Anthropic-style `/messages` response as raw JSON events.
    ///
    /// Like [`Self::response_stream`], this uses the `eventsource-stream` shim
    /// and yields raw parsed event values (the messages event stream has no
    /// single typed chunk model). `body` must include `max_tokens`.
    ///
    /// The stream ends after `message_stop`; `ping` keepalives are skipped. An
    /// error event ends it with one [`OtariError::Streaming`] item, and so
    /// does a body that closes before `message_stop`.
    pub async fn message_stream(
        &self,
        body: serde_json::Value,
    ) -> Result<crate::types::RawValueStream> {
        self.raw_stream("/messages", body, RawStreamKind::Messages)
            .await
    }

    /// Open a raw SSE stream against the gateway route `route` (a path below
    /// [`API_ROOT`]), forcing `stream: true`.
    async fn raw_stream(
        &self,
        route: &str,
        body: serde_json::Value,
        kind: RawStreamKind,
    ) -> Result<crate::types::RawValueStream> {
        let response = self.open_raw_stream(route, body).await?;
        let idle = self.idle_watch();
        let stream = models::stream::raw_value_stream_for(decode_events(response, &idle), kind);
        Ok(idle.wrap(stream))
    }

    async fn open_raw_stream(
        &self,
        route: &str,
        mut body: serde_json::Value,
    ) -> Result<reqwest::Response> {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("stream".to_string(), serde_json::Value::Bool(true));
        }
        let request = self.client.post(self.api_url(route)).json(&body);

        self.open_event_stream(request).await
    }

    /// Open an SSE response, mapping a non-2xx response through the shared
    /// error table and checking the media type before the body is read.
    ///
    /// The gateway streams only when the request asks for it, so the `Accept`
    /// header is set here rather than at each call site.
    async fn open_event_stream(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response> {
        let limits = self.limits();
        limits
            .run(TimeoutPhase::Headers, limits.headers, async {
                let response = request.header("Accept", "text/event-stream").send().await?;
                check_event_stream(response).await
            })
            .await
    }
}

/// Map a non-2xx stream response through the shared error table and check
/// the media type before the body is read.
async fn check_event_stream(response: reqwest::Response) -> Result<reqwest::Response> {
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(convert_error(response).await);
    }

    // A success status is not enough. A proxy or a misrouted gateway can
    // answer 200 with JSON or HTML, which decodes to an event stream that
    // never yields a frame, so the caller would see an empty completion
    // rather than a failure.
    let media_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .unwrap_or_default();
    if !media_type.eq_ignore_ascii_case("text/event-stream") {
        return Err(OtariError::Streaming {
            provider: "otari".into(),
            message: format!("Expected a text/event-stream response, got '{media_type}'").into(),
        });
    }

    Ok(response)
}

async fn decode_completion(response: reqwest::Response) -> Result<ChatCompletion> {
    Ok(response.json::<GatewayResponse>().await?.into())
}

async fn decode_typed<R: serde::de::DeserializeOwned>(response: reqwest::Response) -> Result<R> {
    let bytes = response.bytes().await?;
    serde_json::from_slice(&bytes).map_err(OtariError::from)
}

/// Decode a response body as SSE events, under the idle limit of `idle`.
fn decode_events(response: reqwest::Response, idle: &IdleWatch) -> models::stream::EventStream {
    Box::pin(idle.body(response.bytes_stream()).eventsource())
}

/// Reject base URLs whose shape could carry a credential outside the userinfo
/// that reqwest handles: a query string or fragment, or an `@` in a value that
/// is not an absolute URL with a host (for example `user:password@host` with
/// no scheme). Well-formed bases, including path prefixes and an `@` inside a
/// path, are accepted. The error message is fixed and never repeats the value,
/// since it may hold a secret.
fn validate_api_base(api_base: &str) -> Result<()> {
    if api_base.contains(['?', '#']) {
        return Err(OtariError::invalid_request(
            "api_base must not contain a query string or fragment",
        ));
    }
    if api_base.contains('@') && !reqwest::Url::parse(api_base).is_ok_and(|url| url.has_host()) {
        return Err(OtariError::invalid_request(
            "api_base contains an '@' but is not an absolute URL with a host",
        ));
    }
    Ok(())
}

/// Resolve auth mode and build the appropriate HTTP headers.
///
/// 1. Explicit `platform_mode=true` -> platform mode, needs a token
/// 2. Platform token env set (`OTARI_AI_TOKEN`) and
///    no explicit api_key -> auto-detect platform mode
/// 3. Otherwise -> non-platform mode with optional Otari-Key header
fn resolve_auth(
    api_key: Option<String>,
    platform_token: Option<String>,
    platform_mode: Option<bool>,
    platform_token_env: Option<String>,
) -> Result<(bool, HeaderMap)> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));

    // Explicit platform_mode=true
    if platform_mode == Some(true) {
        let token = platform_token
            .or(api_key)
            .or(platform_token_env)
            .ok_or_else(|| OtariError::MissingApiKey {
                provider: "otari".into(),
                env_var: OTARI_AI_TOKEN_ENV.into(),
            })?;

        let val = format!("Bearer {token}");
        headers.insert(
            AUTHORIZATION,
            credential_header(&val)
                .map_err(|e| OtariError::provider_error(format!("Invalid platform token: {e}")))?,
        );
        return Ok((true, headers));
    }

    // Auto-detect: OTARI_AI_TOKEN set and no explicit api_key
    if platform_mode.is_none() && api_key.is_none() {
        if let Some(token) = platform_token.or(platform_token_env) {
            let val = format!("Bearer {token}");
            headers.insert(
                AUTHORIZATION,
                credential_header(&val).map_err(|e| {
                    OtariError::provider_error(format!("Invalid platform token: {e}"))
                })?,
            );
            return Ok((true, headers));
        }
    }

    // Non-platform mode
    let key = api_key.or_else(api_key_from_env).unwrap_or_default();

    if !key.is_empty() {
        let val = format!("Bearer {key}");
        headers.insert(
            OTARI_HEADER_NAME,
            credential_header(&val)
                .map_err(|e| OtariError::provider_error(format!("Invalid API key: {e}")))?,
        );
    }

    Ok((false, headers))
}

/// Convert an HTTP error response to a typed `OtariError`.
///
/// Extracts `otari-attempt-id` and `retry-after` headers and includes
/// them in the error message for debugging. A recognized gateway error code
/// (`Otari-Error-Code` header or body `code`) takes precedence over the status
/// table; see [`crate::core::map_known_code`].
async fn convert_error(response: reqwest::Response) -> OtariError {
    convert_error_keyed(response, false).await
}

/// [`convert_error`] for a request that may have sent an `Idempotency-Key`.
async fn convert_error_keyed(response: reqwest::Response, keyed: bool) -> OtariError {
    let status = response.status().as_u16();
    let ctx = ErrorContext::from_headers(response.headers()).keyed(keyed);

    let body = response.text().await.unwrap_or_default();

    let message = extract_error_message(&body).unwrap_or_else(|| {
        if body.is_empty() {
            format!("HTTP {status}")
        } else {
            body.clone()
        }
    });

    let detail = append_attempt(message, ctx.attempt_id.as_deref());

    // Detect the locked "unsupported moderation" phrasing emitted by the
    // gateway and map it to a typed `Unsupported` error. The substring
    // check is the real signal; provider-name extraction is best-effort.
    //
    // Accepted phrasings (from the gateway's locked copy):
    //   - "Provider <name> does not support moderation"
    //   - "Provider <name> does not support multimodal moderation input"
    if status == 400 && detail.contains("does not support") && detail.contains("moderation") {
        let provider = parse_unsupported_provider(&detail).unwrap_or_else(|| "unknown".to_string());
        let operation = if detail.contains("multimodal") {
            "multimodal_moderation"
        } else {
            "moderation"
        };
        return OtariError::unsupported_dynamic(provider, operation);
    }

    let code = resolve_code(ctx.error_code.as_deref(), &body);
    if let Some(error) = map_known_code(status, code.as_deref(), &detail, &ctx) {
        return error;
    }
    if let Some(error) = map_keyed(status, code.as_deref(), &detail, &ctx) {
        return error;
    }

    let detail_with_retry = append_retry(&detail, ctx.retry_after.as_deref());

    match status {
        400 | 422 => OtariError::invalid_request(detail_with_retry),
        401 | 403 => OtariError::authentication(detail_with_retry),
        402 => OtariError::provider_error(format!("Insufficient funds: {detail_with_retry}")),
        404 => OtariError::model_not_found(detail_with_retry),
        429 => OtariError::rate_limit(detail_with_retry),
        502 => OtariError::provider_error(format!("Upstream provider error: {detail_with_retry}")),
        504 => OtariError::provider_error(format!("Gateway timeout: {detail_with_retry}")),
        _ => OtariError::provider_error(format!("HTTP {status}: {detail_with_retry}")),
    }
}

/// Extract a message from an OpenAI-style or FastAPI-style error body.
///
/// Recognizes three shapes:
/// - `{"error": {"message": "..."}}` (OpenAI)
/// - `{"error": "..."}`
/// - `{"detail": "..."}` (FastAPI / gateway)
fn extract_error_message(body: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(body).ok()?;
    if let Some(err) = val.get("error") {
        if let Some(msg) = err.get("message").and_then(|m| m.as_str()) {
            return Some(msg.to_string());
        }
        if let Some(s) = err.as_str() {
            return Some(s.to_string());
        }
    }
    if let Some(detail) = val.get("detail").and_then(|d| d.as_str()) {
        return Some(detail.to_string());
    }
    None
}

/// Parse `"Provider <name> does not support [multimodal] moderation..."`
/// into just `<name>`. Returns `None` if the phrasing does not start with
/// `"Provider "`.
fn parse_unsupported_provider(detail: &str) -> Option<String> {
    let after = detail.strip_prefix("Provider ")?;
    let before_does = after.split(" does not").next()?;
    if before_does.is_empty() {
        None
    } else {
        Some(before_does.to_string())
    }
}

/// Convert an HTTP error response from a batch endpoint to a typed `OtariError`.
///
/// `route` is the batch route the response came from, relative to the API
/// root. Handles batch-specific status codes (409, 404 on batch routes) before
/// falling through to the generic `convert_error` logic.
async fn convert_batch_error(response: reqwest::Response, route: &str) -> OtariError {
    let status = response.status().as_u16();

    // For 409 and batch-404 we need the body *before* delegating, because
    // `convert_error` consumes the response.
    if status == 409 || (status == 404 && route.contains("/batches")) {
        let attempt_id = response
            .headers()
            .get(ATTEMPT_ID_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(String::from);

        let body = response.text().await.unwrap_or_default();
        let message = extract_error_message(&body).unwrap_or_else(|| {
            if body.is_empty() {
                format!("HTTP {status}")
            } else {
                body.clone()
            }
        });

        let detail = match &attempt_id {
            Some(id) => format!("{message} (attempt_id={id})"),
            None => message,
        };

        return match status {
            409 => {
                let batch_id = extract_batch_id_from_detail(&detail)
                    .unwrap_or_default();
                let batch_status =
                    extract_batch_status_from_detail(&detail).unwrap_or("unknown".to_string());
                OtariError::BatchNotComplete {
                    batch_id: batch_id.into(),
                    status: batch_status.into(),
                    provider: "otari".into(),
                }
            }
            404 => OtariError::Provider {
                message: format!(
                    "This gateway does not support batch operations. Upgrade your gateway. ({detail})"
                )
                .into(),
                provider: "otari".into(),
            },
            _ => unreachable!(),
        };
    }

    // Fall through to the generic error converter for all other status codes.
    convert_error(response).await
}

/// Extract the batch ID from a gateway 409 error detail string.
///
/// The gateway sends messages like:
/// `"Batch 'batch_abc123' is not yet complete (status: in_progress). ..."`
///
/// This function looks for the pattern `Batch '<id>'` (case-insensitive on
/// the leading `B`) and returns the quoted value.
fn extract_batch_id_from_detail(detail: &str) -> Option<String> {
    // Look for "atch '" which covers both "Batch '" and "batch '"
    let marker = "atch '";
    let start = detail.find(marker)?;
    let value_start = start + marker.len();
    let rest = &detail[value_start..];
    let end = rest.find('\'')?;
    let value = &rest[..end];
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// Extract the batch status from a gateway 409 error detail string.
///
/// The gateway sends messages like:
/// `"Batch 'batch_abc123' is not yet complete (status: in_progress). ..."`
///
/// This function looks for the pattern `status: <word>` and returns the
/// status value.
fn extract_batch_status_from_detail(detail: &str) -> Option<String> {
    let marker = "status: ";
    let start = detail.find(marker)?;
    let value_start = start + marker.len();
    let rest = &detail[value_start..];
    let end = rest
        .find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(rest.len());
    let value = &rest[..end];
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

#[cfg(test)]
mod env_tests {
    use super::*;
    use std::sync::Mutex;

    // Env-var tests mutate global process state, so they must not run
    // concurrently. This SDK has no `serial_test` dependency, so we
    // serialize with a module-local mutex instead.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// All env vars that can influence client construction. Cleared before
    /// and after each test so cases never leak into one another.
    const ALL_ENV_VARS: &[&str] = &[OTARI_AI_TOKEN_ENV, OTARI_API_BASE_ENV, OTARI_API_KEY_ENV];

    fn clear_env() {
        for var in ALL_ENV_VARS {
            std::env::remove_var(var);
        }
    }

    /// Run `body` with a clean env under the serialization lock, restoring a
    /// clean env afterward even on panic.
    fn with_clean_env<T>(body: impl FnOnce() -> T) -> T {
        let guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        clear_env();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
        clear_env();
        drop(guard);
        match result {
            Ok(v) => v,
            Err(p) => std::panic::resume_unwind(p),
        }
    }

    #[test]
    fn platform_token_env_defaults_to_hosted_base() {
        with_clean_env(|| {
            std::env::set_var(OTARI_AI_TOKEN_ENV, "tk_hosted");
            let gw = Otari::from_config(Config::default()).unwrap();
            assert!(gw.is_platform_mode());
            assert_eq!(gw.api_base(), HOSTED_API_BASE);
            // The base is a bare origin; the API root comes from `api_url`.
            assert_eq!(
                gw.api_url("/chat/completions"),
                "https://api.otari.ai/api/v1/chat/completions"
            );
        });
    }

    #[test]
    fn configured_base_is_a_bare_origin() {
        with_clean_env(|| {
            let gw = Otari::from_config(Config::new("k").with_api_base("http://localhost:8000/"))
                .unwrap();
            // A trailing slash is trimmed and no API root is folded into the
            // base, so `api_url` never doubles or drops the prefix.
            assert_eq!(gw.api_base(), "http://localhost:8000");
            assert_eq!(gw.api_url("/models"), "http://localhost:8000/api/v1/models");
        });
    }

    #[test]
    fn non_platform_no_credentials_no_base_errors() {
        with_clean_env(|| {
            let result = Otari::from_config(Config::default());
            assert!(result.is_err());
        });
    }

    #[test]
    fn otari_api_base_is_read() {
        with_clean_env(|| {
            std::env::set_var(OTARI_API_BASE_ENV, "http://env-base:8000");
            // Non-platform mode, but base resolved from the env var.
            let gw = Otari::from_config(Config::default()).unwrap();
            assert!(!gw.is_platform_mode());
            assert_eq!(gw.api_base(), "http://env-base:8000");
        });
    }

    #[test]
    fn otari_api_key_is_read() {
        with_clean_env(|| {
            std::env::set_var(OTARI_API_KEY_ENV, "env-key");
            assert_eq!(api_key_from_env().as_deref(), Some("env-key"));
            // API key present -> non-platform mode; base from config.
            let config = Config {
                api_key: None,
                api_base: Some("http://example.com".to_string()),
                extra: Default::default(),
            };
            let gw = Otari::from_config(config).unwrap();
            assert!(!gw.is_platform_mode());
        });
    }

    #[test]
    fn explicit_base_overrides_hosted_default() {
        with_clean_env(|| {
            std::env::set_var(OTARI_AI_TOKEN_ENV, "tk_hosted");
            let config = Config {
                api_key: None,
                api_base: Some("http://explicit:9000".to_string()),
                extra: Default::default(),
            };
            let gw = Otari::from_config(config).unwrap();
            assert!(gw.is_platform_mode());
            assert_eq!(gw.api_base(), "http://explicit:9000");
        });
    }

    #[test]
    fn empty_platform_token_env_is_unset() {
        with_clean_env(|| {
            // `OTARI_AI_TOKEN: ${OTARI_AI_TOKEN}` in a Compose file exports an
            // empty value when the host has none. It must not force platform
            // mode with a blank Bearer token over the configured API key.
            std::env::set_var(OTARI_AI_TOKEN_ENV, "");
            std::env::set_var(OTARI_API_KEY_ENV, "env-key");
            std::env::set_var(OTARI_API_BASE_ENV, "http://env-base:8000");
            let gw = Otari::from_config(Config::default()).unwrap();
            assert!(!gw.is_platform_mode());
            assert!(gw.headers.get(AUTHORIZATION).is_none());
            assert_eq!(gw.headers.get(OTARI_HEADER_NAME).unwrap(), "Bearer env-key");
        });
    }

    #[test]
    fn empty_platform_token_env_without_other_credentials_errors() {
        with_clean_env(|| {
            std::env::set_var(OTARI_AI_TOKEN_ENV, "");
            assert!(Otari::from_config(Config::default()).is_err());
        });
    }

    #[test]
    fn whitespace_only_env_values_are_unset() {
        with_clean_env(|| {
            std::env::set_var(OTARI_AI_TOKEN_ENV, "  ");
            std::env::set_var(OTARI_API_KEY_ENV, "env-key");
            std::env::set_var(OTARI_API_BASE_ENV, "\t\n");
            let gw = Otari::from_config(Config::default().with_api_base("http://explicit:9000"))
                .unwrap();
            assert!(!gw.is_platform_mode());
            assert!(gw.headers.get(AUTHORIZATION).is_none());

            std::env::remove_var(OTARI_AI_TOKEN_ENV);
            std::env::set_var(OTARI_API_KEY_ENV, " \t");
            // A whitespace-only key is no credential, so no blank `Otari-Key`
            // header is sent.
            let gw = Otari::from_config(Config::default().with_api_base("http://explicit:9000"))
                .unwrap();
            assert!(gw.headers.get(OTARI_HEADER_NAME).is_none());

            std::env::remove_var(OTARI_API_KEY_ENV);
            std::env::set_var(OTARI_AI_TOKEN_ENV, "tk_hosted");
            let gw = Otari::from_config(Config::default()).unwrap();
            assert_eq!(gw.api_base(), HOSTED_API_BASE);
        });
    }

    #[test]
    fn env_values_with_spaces_are_kept_verbatim() {
        with_clean_env(|| {
            std::env::set_var(OTARI_API_KEY_ENV, " env-key ");
            assert_eq!(api_key_from_env().as_deref(), Some(" env-key "));
        });
    }

    #[test]
    fn empty_api_base_env_is_unset() {
        with_clean_env(|| {
            std::env::set_var(OTARI_AI_TOKEN_ENV, "tk_hosted");
            std::env::set_var(OTARI_API_BASE_ENV, "");
            let gw = Otari::from_config(Config::default()).unwrap();
            assert!(gw.is_platform_mode());
            assert_eq!(gw.api_base(), HOSTED_API_BASE);
        });
    }

    #[test]
    fn config_extra_platform_token_defaults_to_hosted_base() {
        with_clean_env(|| {
            let config = Config {
                api_key: None,
                api_base: None,
                extra: [("platform_token".to_string(), "tk_extra".to_string())].into(),
            };
            let gw = Otari::from_config(config).unwrap();
            assert!(gw.is_platform_mode());
            assert_eq!(gw.api_base(), HOSTED_API_BASE);
        });
    }
}
