# Otari SDK conformance pack (tier 1: mocked replay)

`pack_version` 0.1.0, `fixtures_version` 1. Stdlib-only Python ≥ 3.8 (tested on 3.9.6). Test-only: nothing here ships in an SDK package.

This pack holds byte fixtures and a loopback replay server. It is one contract that the Python, TypeScript, Go and Rust SDKs all run through their **public API**. It covers:

- both auth modes
- code-first and legacy gateway HTTP errors (P0-A, item 1)
- normal, error and truncated streams for Chat, Responses and Messages (P0-B, item 2), including an error frame followed by `[DONE]`
- per-call request IDs
- a real socket cancellation handshake

## Coverage boundary

| Covered here (T1, mocked, offline, every PR) | Not covered here (T2, later: live gateway and clean-project smoke) |
|---|---|
| The SDK's parsing and classification of the exact bytes the gateway at `5984c344d` emits: HTTP errors, SSE frames, terminals, request-ID headers | Whether a real gateway build *still* emits those bytes. The drift check is `record.py` against `live_gateway.py`, owned by the canonical repo's item-3 follow-up. |
| The auth headers each mode puts on the wire, with explicit credentials | Environment-variable precedence (`OTARI_API_KEY` vs `OTARI_AI_TOKEN`). Owners have not agreed a truth table, so it is out of scope. |
| Client-side cancellation closing the socket, observed by the server | Gateway-to-upstream cancel propagation (gateway behaviour) |
| Request ID taken from *this* call's header | Looking a trace up with `GET /api/v1/requests/{id}` on a live gateway |
| Nothing about packaging | Clean-project install of the built artifact, and the quickstarts in both auth modes |

A green T1 run therefore **does not** claim live-gateway or clean-install correctness. Keep reporting the two tiers separately.

## Files

| Path | Purpose |
|---|---|
| `cases/<id>/case.json` + `body.{json,sse,txt}` | 41 cases. Each holds a request matcher, response head and body, the SDK call to make (`call`) and the expected result (`expect`). |
| `CASES.md` | Generated index: every case, the call, the bytes sent, the expected outcome and the allowances |
| `kinds.json` | Abstract outcome kinds that each SDK adapter maps to native types, plus the code-first rules |
| `replay_server.py` | The T1 server |
| `reference_client.py` | Executable oracle of the P0-A and P0-B rules. Only the self-test uses it; SDKs never import it. |
| `pack.py` | `check [--source]`, `digest`, `manifest`, `index` |
| `selftest.py` | Unit tests covering the manifest, schema, parser, every case over a socket, auth mismatch, per-call IDs, namespaces and cancellation |
| `MANIFEST.json` | sha256 of every other file. **Pack digest = sha256(MANIFEST.json).** |
| `PROVENANCE.md`, `LICENSE`, `.gitattributes` | Provenance and license; `* -text` keeps bytes identical on every OS |

## Run it

```sh
python3 selftest.py                      # 16 tests, ~1.5 s; must pass before vendoring
python3 pack.py check                    # byte integrity + schema + CASES.md current
python3 replay_server.py --exit-on-stdin-eof
# stdout line 1: {"base_url": "http://127.0.0.1:N", "fixtures_version": 1, "manifest_sha256": "...", "port": N}
```

**SDK base URL** (the gateway origin; the SDK appends `/api/v1/...`):

```
http://127.0.0.1:<port>/__case/<case-id>@<run>
```

`<run>` is any token without `/`, such as a uuid or the test name. Counters, request IDs and disconnect records are per `<case-id>@<run>`, so tests may run in parallel and repeat safely. Use a fresh `<run>` per test.

**Control routes**

| Route | Returns |
|---|---|
| `GET /__control/observed/<case-id>@<run>?wait_ms=2000` | `{"requests", "request_ids", "completed", "disconnected", "disconnected_after_ms", "mismatches"}`. With `wait_ms` it long-polls until a disconnect or completion, so you never sleep. |
| `POST /__control/reset/<case-id>@<run>` | Clears that namespace |
| `GET /__control/cases` | All case IDs |
| `GET /__control/health` | Health check |
| `POST /__control/shutdown` | Stops the server |

**Mismatch.** If the request does not satisfy `case.request` (path regex, header regex, absent headers, JSON body subset), the server answers `400` with header `Otari-Conformance-Mismatch: 1` and body `{"conformance_mismatch": [...]}`. Header values are redacted in that body. A harness should fail with that body in the message.

**`{{call}}`.** In `Otari-Request-ID` values (and in `expect`), `{{call}}` is the 1-based call number inside the namespace. Replace it with `1` for a single call, or compare against `observed.request_ids[-1]`.

## Harness contract (identical for all four SDKs)

1. **Spawn one server per test session.** Use `python3 -I <pack>/replay_server.py --exit-on-stdin-eof`, keep stdin as a pipe so the server dies with the test process, and read stdout line 1.
   - Without `python3`, skip with a message when `CI` is unset, and **fail** when `CI=true`.
2. **Enumerate `cases/*/case.json`.** Every case must run or appear in your repo's `xfail.json` (kept *outside* the pack dir):
   ```json
   {"<case id>": {"reason": "unsupported | p0-pending", "issue": "<url>"}}
   ```
   An unknown case fails the run. An xfail case that passes also fails the run (strict).
3. **Build the client from `case.call` only.**
   - Base URL as above. Use `call.credential` as the explicit API key when `call.auth == "api_key"`, or as the explicit platform token when `call.auth == "platform"`.
   - Set `max_retries=0` (or equivalent). Otherwise 429/5xx cases are retried and the request count changes.
   - **Clear** `OTARI_API_KEY`, `OTARI_AI_TOKEN` and `OTARI_API_BASE` in the test process.
   - Model `call.model`, user message `call.input`. Messages calls need a `max_tokens` (any value).
4. **Make the call** `call.api` (`chat` → completion, `responses`, `messages`) with `stream = call.stream`, and consume it fully unless `call.cancel` is set.
5. **Assert `expect`**:
   - `outcome`:
     - `ok`: no exception, with `text` (non-stream) or `stream.text` concatenated from deltas.
     - `http_error`: a typed error, raised before any chunk for stream calls.
     - `stream_error`: exactly one error, raised after the deltas in `stream.text`. Nothing is yielded after it, and a trailing `[DONE]` does **not** turn it into success.
     - `stream_truncated`: an error, never silent success.
     - `cancelled`: see step 7.
   - `error.kind`: map it to your native type through your adapter, using `kinds.json` (P0-A table). `budget_exceeded` must also satisfy `permission_denied` where the language has subtyping or `errors.Is`.
   - `error.code`, `error.status`, `error.request_id`, `error.retry_after_s`, `error.budget_scope`: compare where the SDK exposes them after P0-A. `null` means absent (`None`, `undefined`, `""` or `Option::None`), and a value must never be fabricated.
   - `error.provider` (stream errors): `provider_failure.provider`, where exposed.
   - `request_id`: read it through the SDK's existing response-metadata API. For streams, it must be available once the stream opens.
   - `stream.terminal` and `stream.usage`: assert them where the SDK surfaces terminal events or usage (for example, the final `choices: []` usage chunk must not be dropped).
6. **`also_acceptable`** lists documented compatibility allowances. Each has a `reason`. A result matching one passes, and should be logged.
   - `stream.responses.failed`: P0-B yields `response.failed` as a terminal event. An SDK that raises a stream error instead is tolerated.
   - `err.400.context_length_exceeded`: `invalid_request` is accepted where the SDK has no context-length type.
   - `cancel.before_headers`: `timeout` is accepted.
   - The pack also fixes these documented terminals as legitimate success, **not** truncation:
     - Chat: EOF after a non-null `finish_reason` with no `[DONE]` (`stream.chat.eof_after_finish_reason`)
     - Responses: EOF straight after `response.completed` (`stream.responses.eof_after_completed`), and `response.incomplete`
     - Messages: `message_stop` with no `[DONE]`, with `ping` events and `: keepalive` comments ignored
7. **Cancellation, with no sleeps.**
   - `cancel.stream_mid`: read one delta, then cancel with the SDK idiom:
     - py: leave the `with` block or call `close()`; async: `aclose()`
     - ts: `AbortController.abort()` or `break`
     - go: cancel `ctx` and call `Close()`
     - rust: `drop(stream)`

     The call must return within 2000 ms. Then `GET /__control/observed/cancel.stream_mid@<run>?wait_ms=2000` must show `"disconnected": true` and `"completed": 0`. The outcome must not be `ok` or `stream_error`.
   - `cancel.before_headers`: headers are withheld for 5 s. Set a 300 ms client deadline (timeout option, `AbortSignal.timeout`, `context.WithTimeout`, or `tokio::time::timeout`). The call must return within 1500 ms, and the observed endpoint must show the disconnect.
   - The server polls the socket every 50 ms, so the bounds hold a large margin. A flake is a harness bug; do not raise the bound.
8. **Per-call request ID.** Call `rid.nonstream.ok` twice in one namespace. The SDK must report `req_conf_rid_nonstream_ok_1`, then `_2`.
9. **Budget**: the whole T1 suite runs within 30 s per repo. It rides the existing unit-test command, so it needs no new CI job and no new dependency.

## Per-SDK placement and invocation

| SDK | Vendored pack path | T1 tests (inside the existing test command) | Spawn snippet |
|---|---|---|---|
| Python (canonical) | `tests/conformance/pack/` | `tests/conformance/{conftest.py,adapter.py,test_replay.py,test_pack_integrity.py}`, run by `uv run pytest` | session fixture: `subprocess.Popen([sys.executable, "-I", PACK/"replay_server.py", "--exit-on-stdin-eof"], stdin=PIPE, stdout=PIPE)`, then `json.loads(proc.stdout.readline())` |
| TypeScript | `tests/conformance/pack/` | `tests/unit/conformance/*.test.ts` (under `tests/unit` so `npm run test:unit` collects it), plus `adapter.ts` | `child_process.spawn("python3", ["-I", pack + "/replay_server.py", "--exit-on-stdin-eof"], {stdio: ["pipe", "pipe", "inherit"]})`, read the first line with `readline` in a `beforeAll` or `globalSetup` |
| Go | `conformance/pack/` at the repo root (non-Go dir) | `otari/conformance_test.go` (`package otari_test`), run by `go test ./...` | `exec.Command("python3", "-I", filepath.Join("..", "conformance", "pack", "replay_server.py"), "--exit-on-stdin-eof")` in `TestMain`, with `StdinPipe` + `bufio.Reader.ReadString('\n')` |
| Rust | `tests/conformance/pack/` | `tests/conformance.rs` (+ `tests/conformance/adapter.rs`), run by `cargo test --all-features`. **No `#[ignore]`.** | `std::process::Command::new("python3").args(["-I", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/conformance/pack/replay_server.py"), "--exit-on-stdin-eof"]).stdin(Stdio::piped()).stdout(Stdio::piped())` in a `OnceLock`, then `BufReader::read_line` |

Each repo also adds:

- an integrity test that runs `python3 <pack>/pack.py check --source` (or reimplements it: sha256 of each file against `MANIFEST.json`, and `SOURCE.manifest_sha256 == sha256(MANIFEST.json)`)
- an `xfail.json` next to the harness

## Expected gaps on current `main` (before P0 merges)

These are expected failures, which are why SDK harness PRs land after P0-A and P0-B merge in that repo. Python results were observed against `otari-sdk-python` `2648556e`. The other three are predicted from the item 1 and item 2 audits.

- **`err.403.budget_exceeded*`, `err.424.*`**: they map to Authentication or the generic error, and expose no `code` or `request_id`. P0-A fixes this.
  - Python observed: `AuthenticationError 403`, `OtariError 424`, `code=None`, `request_id=None`.
- **`stream.chat.error_then_done`**: Python raises a pydantic `ValidationError` that embeds the payload (P0-B rule 5). Go and Rust are already fixed (#46 and #77).
- **`stream.chat.eof_no_done`**: Python silently succeeds with `"Hel"`. TS has a Chat-only check. Rust is fixed.
- **`stream.*.eof_*` and `*.error_event` for Responses and Messages**: silent success, or the error is yielded as a dict, in all four SDKs. P0-B fixes this.
- **`stream.chat.ok_with_usage`**: Rust drops the usage-only chunk (`stream.rs` `choices.is_empty()` → `continue`).
- **`auth.*` and `cancel.stream_mid`**: these already pass in Python (observed). The cancel disconnect is seen by the server about 2 ms after `close()`.

At merge, `xfail.json` may hold only `unsupported` entries, each with an issue link. It must hold no `p0-pending` entries. A `cancel.*` failure gets an issue and is **not** silently xfailed.

## Version pinning plan

1. **Canonical owner.** The `otari-sdk-python` item-3 PR adds this directory verbatim as `tests/conformance/pack/`, together with the Python harness.
   - Its merge commit SHA, plus `python3 tests/conformance/pack/pack.py digest`, form the pin.
   - Changes to the pack land only there.
2. **Vendoring (TS, Go, Rust).** Each repo opens one PR that copies the pack byte-for-byte and writes `SOURCE`:
   ```sh
   SHA=<python merge sha>; DEST=tests/conformance/pack   # go: conformance/pack
   mkdir -p "$DEST" && git -C <otari-sdk-python checkout> archive "$SHA" tests/conformance/pack \
     | tar -x --strip-components=3 -C "$DEST"
   printf 'canonical_repo=mozilla-ai/otari-sdk-python\ncanonical_commit=%s\nmanifest_sha256=%s\nfixtures_version=%s\n' \
     "$SHA" "$(python3 "$DEST/pack.py" digest)" "$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["fixtures_version"])' "$DEST/MANIFEST.json")" > "$DEST/SOURCE"
   python3 "$DEST/pack.py" check --source && python3 "$DEST/selftest.py"
   ```
   The PR description records the canonical SHA and the digest. The reviewer verifies the digest against the canonical repo at that SHA.
3. **Drift.** The integrity test fails on any local edit (byte mismatch, unlisted file, a stale `SOURCE`, or CRLF). There is no bot and no cross-repo workflow.
4. **Bump.** A Python PR changes `cases/`, bumps `FIXTURES_VERSION` in `pack.py`, then runs `pack.py index && pack.py manifest`. Each other SDK re-vendors in its own PR, in its own time. Different SDKs may sit on different `fixtures_version` values; `SOURCE` makes that visible.
5. **Before the canonical PR merges.** Workers may vendor from this scratch copy, but they must record:
   ```
   canonical_commit=scratch-unmerged
   ```
   and re-vendor from the merged SHA before their own PR merges.

## Authoring a case

1. Add `cases/<id>/case.json` (canonical JSON: sorted keys, 2-space indent, LF) and its body file.
2. Run `python3 pack.py index && python3 pack.py manifest && python3 selftest.py`.
3. The self-test fails unless the reference client derives exactly your `expect` from the bytes. Keep the reference client in step with the P0 specs.
4. Mark `source: "recorded"` only for bytes captured from a real gateway (T2 recorder, future work).

## Deviations from the item-3 spec draft (deliberate)

- **Canonical home** is the Python SDK, not the gateway repo, per the root decision.
- **`err.403.unknown_future_code`** expects `authentication`, with the code preserved. That is the item 1 rule (403 with no or unknown code stays authentication for compat), which overrides the draft's `permission`.
- **`stream.responses.failed`** expects `ok`, with terminal `response.failed` (P0-B yields it). `stream_error` is allowed.
- **`stream.messages.error_event`** expects `code: null`. At `5984c344d`, the gateway's Messages error frame carries no code.
- **Cases added from the item 1 fixture list**: header-wins, body-only, Messages envelope, malformed code and request ID, 424 `provider_not_configured`, and unknown code on 400.
- **Cases left out** because they don't sharpen the contract: `err.429.http_date` (Retry-After date parsing is SDK-defined), `upstream_rate_limited`, 422, 502 and 500 non-JSON. The 504 HTML proxy case covers the non-JSON path.
- **Folded into other cases**:
  - `cancel.early_break` into `cancel.stream_mid`
  - `rid.stream.ok` and `rid.stream_error` into every stream case's `request_id`
  - `rid.error` into every `err.*` case
- **Dropped**: the `auth.env_precedence.*` informational rows.
- **Not built here** (T2): `mock_provider.py`, `live_gateway.py` and `record.py`.
