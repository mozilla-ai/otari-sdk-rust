# Changelog

## [0.86.1](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.86.0...otari-0.86.1) (2026-12-31)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#133](https://github.com/mozilla-ai/otari-sdk-rust/issues/133)) ([b1d74ed](https://github.com/mozilla-ai/otari-sdk-rust/commit/b1d74eda7facad12a223252eef43ecac0f0f9e10))

## [0.86.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.85.0...otari-0.86.0) (2026-12-30)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#131](https://github.com/mozilla-ai/otari-sdk-rust/issues/131)) ([0aadc35](https://github.com/mozilla-ai/otari-sdk-rust/commit/0aadc35820807cd8685c571014a8e61dc511c239))

## [0.85.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.84.0...otari-0.85.0) (2026-12-26)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#129](https://github.com/mozilla-ai/otari-sdk-rust/issues/129)) ([40242ee](https://github.com/mozilla-ai/otari-sdk-rust/commit/40242ee39d1a94cd74ddb138e2a7bf26a2a900a6))

## [0.84.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.83.0...otari-0.84.0) (2026-12-23)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#127](https://github.com/mozilla-ai/otari-sdk-rust/issues/127)) ([620d3fe](https://github.com/mozilla-ai/otari-sdk-rust/commit/620d3fedfbba6fdf2f82623f55a73a4c5d17cd03))

## [0.83.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.82.0...otari-0.83.0) (2026-12-22)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#125](https://github.com/mozilla-ai/otari-sdk-rust/issues/125)) ([1133623](https://github.com/mozilla-ai/otari-sdk-rust/commit/11336234de072ba21beaaf39657e08a12b124bea))

## [0.82.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.81.0...otari-0.82.0) (2026-12-22)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#123](https://github.com/mozilla-ai/otari-sdk-rust/issues/123)) ([984b49b](https://github.com/mozilla-ai/otari-sdk-rust/commit/984b49b633081b3a67348057a35acfe614a17223))

## [0.81.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.80.0...otari-0.81.0) (2026-12-21)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#121](https://github.com/mozilla-ai/otari-sdk-rust/issues/121)) ([2612046](https://github.com/mozilla-ai/otari-sdk-rust/commit/2612046a5f1e194272833f09bc653f0fa835455d))

## [0.80.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.79.0...otari-0.80.0) (2026-12-19)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#119](https://github.com/mozilla-ai/otari-sdk-rust/issues/119)) ([cf37595](https://github.com/mozilla-ai/otari-sdk-rust/commit/cf375955d1213e8a93093388bc650af2315a4948))

## [0.79.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.78.0...otari-0.79.0) (2026-12-18)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#117](https://github.com/mozilla-ai/otari-sdk-rust/issues/117)) ([89e1fad](https://github.com/mozilla-ai/otari-sdk-rust/commit/89e1fad32eb98e43608e082ef170b3e9415ea70f))

## [0.78.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.77.0...otari-0.78.0) (2026-12-18)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#115](https://github.com/mozilla-ai/otari-sdk-rust/issues/115)) ([fd66bcc](https://github.com/mozilla-ai/otari-sdk-rust/commit/fd66bcca12c063627c658af25c77f48c89407a2c))

## [0.77.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.76.0...otari-0.77.0) (2026-12-17)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#113](https://github.com/mozilla-ai/otari-sdk-rust/issues/113)) ([e2e8f88](https://github.com/mozilla-ai/otari-sdk-rust/commit/e2e8f889a0d0746ba43ada415a37d084f7496722))

## [0.76.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.75.1...otari-0.76.0) (2026-12-15)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#111](https://github.com/mozilla-ai/otari-sdk-rust/issues/111)) ([dccbaef](https://github.com/mozilla-ai/otari-sdk-rust/commit/dccbaeff1fd7801f7cf335c5c0fccb70b73c94e3))

## [0.75.1](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.75.0...otari-0.75.1) (2026-12-15)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#109](https://github.com/mozilla-ai/otari-sdk-rust/issues/109)) ([8cd9df6](https://github.com/mozilla-ai/otari-sdk-rust/commit/8cd9df66d8e2cc7e3df3b9256a05b25ca077f0a0))

## [0.75.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.74.0...otari-0.75.0) (2026-12-15)


### ⚠ BREAKING CHANGES

* Otari::control_plane now returns Result<ControlPlane>; add `?` (or handle the error) at each call site.

### Features

* add opt-in idempotency keys for buffered inference calls ([#100](https://github.com/mozilla-ai/otari-sdk-rust/issues/100)) ([afb494b](https://github.com/mozilla-ai/otari-sdk-rust/commit/afb494bf651a9fb9885b27f9b3b83a0154ec1260))
* add per-call timeouts and distinguish timeout from cancellation ([#99](https://github.com/mozilla-ai/otari-sdk-rust/issues/99)) ([e50513f](https://github.com/mozilla-ai/otari-sdk-rust/commit/e50513f8aa80af61e811e768ac5b67b7e73bb6d8))
* expose Otari request IDs in inference responses ([#94](https://github.com/mozilla-ai/otari-sdk-rust/issues/94)) ([cb32f4c](https://github.com/mozilla-ai/otari-sdk-rust/commit/cb32f4cc3abdbe1570a7202dbf7bd69fd8d67cb2))
* expose per-call response diagnostics and inline cost ([#95](https://github.com/mozilla-ai/otari-sdk-rust/issues/95)) ([1c11bee](https://github.com/mozilla-ai/otari-sdk-rust/commit/1c11bee5b5f5d9de34a8d4991b2dd23e5788c91f))
* map gateway error codes to typed errors ([#96](https://github.com/mozilla-ai/otari-sdk-rust/issues/96)) ([6b804b1](https://github.com/mozilla-ai/otari-sdk-rust/commit/6b804b199037e38c0a1a2004e2fdb05656cb87ee))
* regenerate SDK client core from Otari OpenAPI spec ([#105](https://github.com/mozilla-ai/otari-sdk-rust/issues/105)) ([f908cf3](https://github.com/mozilla-ai/otari-sdk-rust/commit/f908cf3b0b2215fca0aaaebdef68f7026122e5fd))


### Bug Fixes

* enforce stream terminal rules and body cleanup ([#97](https://github.com/mozilla-ai/otari-sdk-rust/issues/97)) ([bcf86cc](https://github.com/mozilla-ai/otari-sdk-rust/commit/bcf86ccb5c4fa0e2e1916c060cd17e0b3c87eb92))
* fail closed when building the control-plane client; add auth/origin matrix ([#104](https://github.com/mozilla-ai/otari-sdk-rust/issues/104)) ([e5222a6](https://github.com/mozilla-ai/otari-sdk-rust/commit/e5222a6bc5b51df9ca71565907dcd29a8eb1823d))
* keep credentials out of Debug output and treat empty OTARI_* env vars as unset ([#101](https://github.com/mozilla-ai/otari-sdk-rust/issues/101)) ([8f9901d](https://github.com/mozilla-ai/otari-sdk-rust/commit/8f9901d7811cef4fe709bb344139662f0ba7719a))
* map unrecognized 400 and 422 to InvalidRequest ([b53fc46](https://github.com/mozilla-ai/otari-sdk-rust/commit/b53fc4602048a6dc658ea8c1eb834d01f025fe5f))

## [0.74.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.73.0...otari-0.74.0) (2026-12-14)


### ⚠ BREAKING CHANGES

* GATEWAY_API_BASE, GATEWAY_API_KEY, GATEWAY_ADMIN_KEY and GATEWAY_PLATFORM_TOKEN are no longer read. Use OTARI_API_BASE, OTARI_API_KEY, OTARI_ADMIN_KEY and OTARI_AI_TOKEN instead.

### Features

* prefix all environment variables with OTARI_ ([#89](https://github.com/mozilla-ai/otari-sdk-rust/issues/89)) ([a91cb6c](https://github.com/mozilla-ai/otari-sdk-rust/commit/a91cb6c62857be7f381f4e3f4923f4f4b68a035a))
* regenerate SDK client core from Otari OpenAPI spec ([#92](https://github.com/mozilla-ai/otari-sdk-rust/issues/92)) ([d8f26e9](https://github.com/mozilla-ai/otari-sdk-rust/commit/d8f26e96729bfea9a5d879639457ec9448f3923a))


### Bug Fixes

* surface the gateway's error event in chat streams ([#77](https://github.com/mozilla-ai/otari-sdk-rust/issues/77)) ([81e8573](https://github.com/mozilla-ai/otari-sdk-rust/commit/81e8573ea8a28c067927bf91170ea4a396fa985e))

## [0.73.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.6.0...otari-0.73.0) (2026-12-14)


### Continuous Integration

* version the SDK with the Otari release it is generated from ([#86](https://github.com/mozilla-ai/otari-sdk-rust/issues/86)) ([31a7728](https://github.com/mozilla-ai/otari-sdk-rust/commit/31a7728e5b7ae7891ca1f0854acb949374f2a68f))

## [0.6.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.5.0...otari-0.6.0) (2026-12-14)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#84](https://github.com/mozilla-ai/otari-sdk-rust/issues/84)) ([a5e567d](https://github.com/mozilla-ai/otari-sdk-rust/commit/a5e567dbb4277ec837fbf4ab52ab68bacac57352))

## [0.5.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.4.0...otari-0.5.0) (2026-12-14)


### Features

* regenerate SDK client core from Otari OpenAPI spec ([#81](https://github.com/mozilla-ai/otari-sdk-rust/issues/81)) ([f396efe](https://github.com/mozilla-ai/otari-sdk-rust/commit/f396efedd607a5f43db8f3060cdfd77679175670))

## [0.4.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.3.0...otari-0.4.0) (2026-12-14)


### ⚠ BREAKING CHANGES

* a chat completion stream that ends without [DONE] and without a finish_reason now ends with an OtariError::Streaming item instead of finishing successfully.
* a dropped stream no longer reconnects on its own, and a non-2xx response to a streaming call now returns a typed error from the call rather than an OtariError::Streaming item from the stream.
* error detail strings say attempt_id= where they said correlation_id=, so code matching on that text needs updating. Reading the attempt ID at all now requires a gateway at 0.12.0 or later.
* requests go to /api/v1 instead of /v1, so this SDK now requires a gateway that serves the /api/v1 prefix.

### Features

* regenerate SDK client core from Otari OpenAPI spec ([#72](https://github.com/mozilla-ai/otari-sdk-rust/issues/72)) ([d69f0dd](https://github.com/mozilla-ai/otari-sdk-rust/commit/d69f0dd0ccdedcb6aec6e0d8af2cc2ac2240f896))
* regenerate SDK client core from Otari OpenAPI spec ([#75](https://github.com/mozilla-ai/otari-sdk-rust/issues/75)) ([3f69a65](https://github.com/mozilla-ai/otari-sdk-rust/commit/3f69a659725320332c5ecc7dcc44565ef784be11))
* regenerate SDK client core from Otari OpenAPI spec ([#76](https://github.com/mozilla-ai/otari-sdk-rust/issues/76)) ([8168c75](https://github.com/mozilla-ai/otari-sdk-rust/commit/8168c75d8b8ebbc263eb9c35364b5ec1c593fb43))
* regenerate SDK client core from Otari OpenAPI spec ([#79](https://github.com/mozilla-ai/otari-sdk-rust/issues/79)) ([7358a16](https://github.com/mozilla-ai/otari-sdk-rust/commit/7358a169b2e758a0682f0302da1f157c986e4de2))
* regenerate SDK client core from Otari OpenAPI spec ([#80](https://github.com/mozilla-ai/otari-sdk-rust/issues/80)) ([b58ed23](https://github.com/mozilla-ai/otari-sdk-rust/commit/b58ed23bd900353fe01027c774ac6ee6dae2e663))
* regenerate the client core and call the gateway at /api/v1 ([#56](https://github.com/mozilla-ai/otari-sdk-rust/issues/56)) ([549464a](https://github.com/mozilla-ai/otari-sdk-rust/commit/549464aea88b42cb0ef1b154e9de13108c785acc))


### Bug Fixes

* adapt the shell to the regenerated client core ([#71](https://github.com/mozilla-ai/otari-sdk-rust/issues/71)) ([2f496fc](https://github.com/mozilla-ai/otari-sdk-rust/commit/2f496fc6b5baa726f1fe8f8d7bc244625eee1594))
* read the renamed Otari-Attempt-ID response header ([#62](https://github.com/mozilla-ai/otari-sdk-rust/issues/62)) ([34bd64f](https://github.com/mozilla-ai/otari-sdk-rust/commit/34bd64f84275772a99335e59904f60d64e02fbde))
* refuse to follow redirects ([5b1905a](https://github.com/mozilla-ai/otari-sdk-rust/commit/5b1905afb796173f6bbed2de9ffcef087059a24c))
* report a chat stream that ends before [DONE] as truncated ([#70](https://github.com/mozilla-ai/otari-sdk-rust/issues/70)) ([60193ab](https://github.com/mozilla-ai/otari-sdk-rust/commit/60193ab5e3fb6e98e16c8d73a6ce94a5fe2cae40))


### Code Refactoring

* decode SSE directly and move to reqwest 0.13 ([#64](https://github.com/mozilla-ai/otari-sdk-rust/issues/64)) ([79d62dd](https://github.com/mozilla-ai/otari-sdk-rust/commit/79d62ddba6b0fce64f8cd7d3c3fa4118ea4dc46b))

## [0.3.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.2.0...otari-0.3.0) (2026-08-06)


### ⚠ BREAKING CHANGES

* **control-plane:** control-plane methods now return `Result<T, OtariError>` instead of `Result<T, Error<SomeEndpointError>>`. Callers matching the old generated error type must update. The generated core stays reachable via `ControlPlane::config()` for callers needing the raw `Error<T>`.

### Bug Fixes

* **ci:** make the endpoint-coverage check offline and deterministic ([#54](https://github.com/mozilla-ai/otari-sdk-rust/issues/54)) ([02d2677](https://github.com/mozilla-ai/otari-sdk-rust/commit/02d26777be28818652aa22ed90c02d468abdcb68))
* **control-plane:** map generated errors to typed OtariError (breaking) ([#47](https://github.com/mozilla-ai/otari-sdk-rust/issues/47)) ([f622f64](https://github.com/mozilla-ai/otari-sdk-rust/commit/f622f6445ca9fe3b3788a3d578e71ea239f31299))

## [0.2.0](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.1.1...otari-0.2.0) (2026-06-16)


### Features

* add image generation and audio (speech/transcription) methods ([#43](https://github.com/mozilla-ai/otari-sdk-rust/issues/43)) ([3372ef6](https://github.com/mozilla-ai/otari-sdk-rust/commit/3372ef65ba76b423c4ca83bb2b50c3cadc7ddcc1))

## [0.1.1](https://github.com/mozilla-ai/otari-sdk-rust/compare/otari-0.1.0...otari-0.1.1) (2026-06-12)


### Features

* add batch API support for gateway provider ([8843730](https://github.com/mozilla-ai/otari-sdk-rust/commit/8843730983ac1eea21725761d1c129e8c4ee1a5c))
* add batch API support for gateway provider ([b9d3c8c](https://github.com/mozilla-ai/otari-sdk-rust/commit/b9d3c8c86e4f0a4f2258b6e663ecca8e1ffd9506))
* add moderation API support to Gateway provider ([42bec35](https://github.com/mozilla-ai/otari-sdk-rust/commit/42bec35d826a97e356c81686d2e8c81ad66e2101))
* add rerank endpoint support ([56a9f5e](https://github.com/mozilla-ai/otari-sdk-rust/commit/56a9f5e91cf57d224d9ef1f534f4a65524572a5f))
* add rerank() free function, RerankOptions, and public re-exports ([8c8b559](https://github.com/mozilla-ai/otari-sdk-rust/commit/8c8b559fb273f7386016ef8468c671b1a7452b57))
* add RerankParams, RerankResult, RerankMeta, RerankUsage, and RerankResponse types ([feacfd0](https://github.com/mozilla-ai/otari-sdk-rust/commit/feacfd0e343bd91ac8b9a28b7402aa29b16fd44c))
* add SUPPORTS_RERANK constant and rerank/rerank_fn methods to Provider trait ([9d3bfef](https://github.com/mozilla-ai/otari-sdk-rust/commit/9d3bfefdc8279509ccf4aed9d8e6514b83edc6d8))
* **gateway:** add gateway provider for any-llm gateway server ([f500878](https://github.com/mozilla-ai/otari-sdk-rust/commit/f500878bb3a15ba4d2ef590f36502166194852eb))
* **gateway:** add gateway provider for any-llm gateway server ([126fae3](https://github.com/mozilla-ai/otari-sdk-rust/commit/126fae3f8cd5817e35b1d3021698425117096e65))
* implement rerank endpoint on gateway provider ([7ea11b4](https://github.com/mozilla-ai/otari-sdk-rust/commit/7ea11b4312f89d03c65bffd7cef3239580e9ef36))
* independent release automation + surface gateway spec version ([#39](https://github.com/mozilla-ai/otari-sdk-rust/issues/39)) ([73d78a5](https://github.com/mozilla-ai/otari-sdk-rust/commit/73d78a567eacd06cb23524b494644a7a7d289c59))
* **refactor:** Strongly typed providers ([fba6b06](https://github.com/mozilla-ai/otari-sdk-rust/commit/fba6b0605d56a1c68ec3f76417df92c2615a394b))
* Strongly Typed Providers ([fba6b06](https://github.com/mozilla-ai/otari-sdk-rust/commit/fba6b0605d56a1c68ec3f76417df92c2615a394b))
* wrap /v1/messages/count_tokens (regenerate core + ergonomic method) ([#35](https://github.com/mozilla-ai/otari-sdk-rust/issues/35)) ([f0c82bd](https://github.com/mozilla-ai/otari-sdk-rust/commit/f0c82bdb80d06d7eb1b116bd96162d14ae84329c))


### Bug Fixes

* address CI clippy failures ([5285b7b](https://github.com/mozilla-ai/otari-sdk-rust/commit/5285b7b2a3dcd36b61e23b3393446a0c4f8a7417))
* address Copilot review feedback ([ea52512](https://github.com/mozilla-ai/otari-sdk-rust/commit/ea525122df66d50aebc72e6c9d5e4e1b2b4120f8))
* **ci:** generate lockfile in MSRV job for compatible dependency resolution ([a92628e](https://github.com/mozilla-ai/otari-sdk-rust/commit/a92628ea35ad30e69eb0f9b228046f4dd51ab253))
* **ci:** make live integration tests skip without a configured gateway ([#36](https://github.com/mozilla-ai/otari-sdk-rust/issues/36)) ([d27855a](https://github.com/mozilla-ai/otari-sdk-rust/commit/d27855a68daf1d949ee46c9c29a9973dc3835597))
* **ci:** use stable resolver fallback to generate MSRV-compatible lockfile ([cbfa151](https://github.com/mozilla-ai/otari-sdk-rust/commit/cbfa1516b3b5f1c31c3c733d4bd21b0045642267))
* inline generated core as a module so the crate publishes to crates.io ([#37](https://github.com/mozilla-ai/otari-sdk-rust/issues/37)) ([1cab254](https://github.com/mozilla-ai/otari-sdk-rust/commit/1cab25495e98649480f834959c232c18d346f438))
* parse batch 409 error using actual gateway message format ([0e2ff33](https://github.com/mozilla-ai/otari-sdk-rust/commit/0e2ff33841004611fc026b45f6d7aaa32a5187e6))
* regenerate SDK client core so message.reasoning is a string ([#41](https://github.com/mozilla-ai/otari-sdk-rust/issues/41)) ([7eb6841](https://github.com/mozilla-ai/otari-sdk-rust/commit/7eb684193a88559f256f44c07b8ad30d59152c46))
* rename gateway auth header from X-AnyLLM-Key to AnyLLM-Key ([e3d2afc](https://github.com/mozilla-ai/otari-sdk-rust/commit/e3d2afc1447ade2519c35bb6563938384d713581))
* resolve clippy float_cmp and assertions_on_constants warnings in rerank tests ([ab2e06a](https://github.com/mozilla-ai/otari-sdk-rust/commit/ab2e06adc50d54a1b7538b1e04946996c984d363))
