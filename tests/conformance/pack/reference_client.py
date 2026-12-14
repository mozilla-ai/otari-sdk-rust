#!/usr/bin/env python3
"""Reference (oracle) client for the Otari SDK conformance pack. Stdlib only.

This is NOT an SDK. It is the executable form of the contract every SDK harness
asserts, used by ``selftest.py`` to prove each fixture's ``expect`` block is what
the documented rules produce from the fixture's bytes, over a real socket:

* P0-A code-first HTTP errors (item 1 spec): code precedence header > body
  ``code`` > ``detail.code``; code and request id validation; known code table
  first, status fallback second; unknown code preserved.
* P0-B stream terminal rules (item 2 spec): error frame => stream_error even
  when ``[DONE]`` follows; documented protocol terminals => ok; EOF with no
  terminal => stream_truncated; keepalive comments and ``ping`` ignored.

SDK harnesses do not import this file; they assert ``case.json`` ``expect``
through their own public API and an adapter that maps kinds to native types.
"""

import http.client
import json
import re
import socket
import time
from urllib.parse import urlsplit

CODE_RE = re.compile(r"^[a-z][a-z0-9_]{0,63}$")
REQUEST_ID_RE = re.compile(r"^[\x21-\x7e]{1,128}$")

# Known code table (item 1 spec, contract item 4). Order matters only for docs.
CODE_KINDS = {
    "budget_exceeded": "budget_exceeded",
    "model_not_allowed": "permission_denied",
    "model_not_serving": "permission_denied",
    "user_blocked": "permission_denied",
    "user_mismatch": "permission_denied",
    "private_inference_not_allowed": "permission_denied",
    "country_not_supported": "permission_denied",
    "web_access_disabled": "permission_denied",
    "end_user_budget_not_allowed": "permission_denied",
    "end_user_limit_reached": "permission_denied",
    "guardrail_violation": "permission_denied",
    "provider_not_configured": "provider_setup",
    "provider_credential_rejected": "provider_setup",
    "guardrail_not_configured": "provider_setup",
    "rate_limited": "rate_limit",
    "upstream_rate_limited": "rate_limit",
    "insufficient_funds": "insufficient_funds",
    "pricing_required": "insufficient_funds",
    "model_not_found": "model_not_found",
    "invalid_model": "model_not_found",
    "context_length_exceeded": "context_length",
}

# Status fallback: the SDKs' existing status tables, abstracted. 403 with no or
# unknown code stays authentication (compat, item 1 contract item 5).
STATUS_KINDS = {
    400: "invalid_request",
    401: "authentication",
    402: "insufficient_funds",
    403: "authentication",
    404: "model_not_found",
    408: "timeout",
    422: "invalid_request",
    424: "provider_setup",
    429: "rate_limit",
    502: "provider_error",
    504: "timeout",
}


def header(headers, name):
    lname = name.lower()
    for k, v in headers:
        if k.lower() == lname:
            return v
    return None


def valid_code(value):
    if value is None or not isinstance(value, str):
        return None
    value = value.strip()
    return value if CODE_RE.match(value) else None


def valid_request_id(value):
    if value is None:
        return None
    value = value.strip()
    return value if REQUEST_ID_RE.match(value) else None


def parse_retry_after(value):
    if value is None:
        return None
    value = value.strip()
    if value.isdigit():
        return int(value)
    return None  # HTTP-date: SDK-defined; not used by this pack's assertions


def classify_http_error(status, headers, body):
    try:
        parsed = json.loads(body.decode("utf-8")) if body else None
    except (ValueError, UnicodeDecodeError):
        parsed = None
    code = valid_code(header(headers, "Otari-Error-Code"))
    if code is None and isinstance(parsed, dict):
        code = valid_code(parsed.get("code"))
        if code is None and isinstance(parsed.get("detail"), dict):
            code = valid_code(parsed["detail"].get("code"))
    kind = CODE_KINDS.get(code) if code else None
    if kind is None:
        kind = STATUS_KINDS.get(status) or ("api_error" if status >= 500 else "invalid_request")
    err = {
        "budget_scope": header(headers, "Otari-Budget-Scope"),
        "code": code,
        "kind": kind,
        "request_id": valid_request_id(header(headers, "Otari-Request-ID")),
        "retry_after_s": parse_retry_after(header(headers, "Retry-After")),
        "status": status,
    }
    return {"outcome": "http_error", "error": err, "request_id": err["request_id"]}


def iter_sse(body):
    """Yield (event_name, data_string) per SSE event; comments are dropped."""
    for raw in body.replace(b"\r\n", b"\n").split(b"\n\n"):
        if not raw.strip():
            continue
        event, data = None, []
        for line in raw.decode("utf-8").split("\n"):
            if line.startswith(":"):
                continue
            name, _, value = line.partition(":")
            if value.startswith(" "):
                value = value[1:]
            if name == "event":
                event = value
            elif name == "data":
                data.append(value)
        if event is None and not data:
            continue  # comment-only event (keepalive)
        yield event, "\n".join(data)


def _stream_error(error_obj, request_id, text):
    pf = error_obj.get("provider_failure") if isinstance(error_obj, dict) else None
    return {
        "outcome": "stream_error",
        "request_id": request_id,
        "error": {
            "code": valid_code(error_obj.get("code")) if isinstance(error_obj, dict) else None,
            "kind": "stream_error",
            "message": error_obj.get("message") if isinstance(error_obj, dict) else None,
            "provider": pf.get("provider") if isinstance(pf, dict) else None,
            "request_id": request_id,
        },
        "stream": {"text": "".join(text)},
    }


def classify_stream(protocol, body, request_id):
    """Apply the P0-B terminal rules to the full SSE body."""
    text, events, finish_seen, usage = [], 0, False, None
    for event, data in iter_sse(body):
        if data == "[DONE]":
            return _ok(text, events, "[DONE]", usage, request_id)
        payload = json.loads(data) if data else {}
        ptype = payload.get("type") if isinstance(payload, dict) else None
        if event == "ping" or ptype == "ping":
            continue
        if isinstance(payload, dict) and isinstance(payload.get("error"), dict):
            return _stream_error(payload["error"], request_id, text)
        if event == "error" or ptype == "error":
            # Responses passthrough: OpenAI-style {"type":"error","code","message"}
            return _stream_error(payload, request_id, text)
        if protocol == "chat":
            events += 1
            for choice in payload.get("choices") or []:
                delta = choice.get("delta") or {}
                if delta.get("content"):
                    text.append(delta["content"])
                if choice.get("finish_reason") is not None:
                    finish_seen = True
            if payload.get("usage"):
                usage = payload["usage"]
        elif protocol == "responses":
            name = event or ptype
            if name == "response.output_text.delta":
                text.append(payload.get("delta", ""))
            if name in ("response.completed", "response.incomplete", "response.failed"):
                usage = (payload.get("response") or {}).get("usage")
                return _ok(text, events, name, usage, request_id)
            events += 1
        elif protocol == "messages":
            name = event or ptype
            if name == "content_block_delta":
                text.append((payload.get("delta") or {}).get("text", ""))
            if name == "message_delta" and payload.get("usage"):
                usage = payload["usage"]
            if name == "message_stop":
                return _ok(text, events, "message_stop", usage, request_id)
            events += 1
    if protocol == "chat" and finish_seen:
        return _ok(text, events, "eof_after_finish_reason", usage, request_id)
    return {"outcome": "stream_truncated", "error": {"kind": "stream_truncated", "request_id": request_id},
            "request_id": request_id,
            "stream": {"text": "".join(text)}}


def _ok(text, events, terminal, usage, request_id):
    return {"outcome": "ok", "request_id": request_id,
            "stream": {"terminal": terminal, "text": "".join(text), "usage": usage}}


def classify_response(case, status, headers, body):
    rid = valid_request_id(header(headers, "Otari-Request-ID"))
    if header(headers, "Otari-Conformance-Mismatch"):
        return {"outcome": "conformance_mismatch", "detail": json.loads(body.decode("utf-8"))}
    if status >= 300:
        return classify_http_error(status, headers, body)
    if case["call"]["stream"]:
        out = classify_stream(case["protocol"], body, rid)
        out["request_id"] = rid  # available once the stream opens, on every outcome
        return out
    parsed = json.loads(body.decode("utf-8"))
    return {"outcome": "ok", "request_id": rid,
            "text": parsed["choices"][0]["message"]["content"]}


# --- canonical request a harness's SDK call should produce --------------------
API_PATHS = {"chat": "/api/v1/chat/completions", "responses": "/api/v1/responses",
             "messages": "/api/v1/messages"}


def canonical_request(case):
    call = case["call"]
    body = {"model": call["model"]}
    if call["api"] == "responses":
        body["input"] = call["input"]
    else:
        body["messages"] = [{"role": "user", "content": call["input"]}]
    if call["api"] == "messages":
        body["max_tokens"] = 16
    if call["stream"]:
        body["stream"] = True
    headers = {"Content-Type": "application/json"}
    if call["auth"] == "platform":
        headers["Authorization"] = "Bearer " + call["credential"]
    else:
        headers["Otari-Key"] = "Bearer " + call["credential"]
    if call["stream"]:
        headers["Accept"] = "text/event-stream"
    return API_PATHS[call["api"]], headers, json.dumps(body).encode("utf-8")


def send_case(base_url, case, run, timeout=10.0):
    """POST the canonical request for ``case``; return the connection (response unread)."""
    u = urlsplit(base_url)
    conn = http.client.HTTPConnection(u.hostname, u.port, timeout=timeout)
    path, headers, body = canonical_request(case)
    conn.request(case["request"]["method"], "/__case/%s@%s%s" % (case["id"], run, path), body, headers)
    return conn


def open_case(base_url, case, run, timeout=10.0):
    conn = send_case(base_url, case, run, timeout)
    return conn, conn.getresponse()


def run_case(base_url, case, run):
    conn, resp = open_case(base_url, case, run)
    try:
        body = resp.read()
        return classify_response(case, resp.status, resp.getheaders(), body)
    finally:
        conn.close()


def run_cancel_case(base_url, case, run):
    """Cancellation handshake: read until the cancel point, then close the socket.

    Returns (seconds_until_cancel_returned, outcome). The caller then long-polls
    ``/__control/observed/<id>@<run>?wait_ms=2000`` to confirm the server saw the
    disconnect; no sleeps, so there is no fixture timing flake.
    """
    cancel = case["call"]["cancel"]
    if "deadline_ms" in cancel:
        t0 = time.monotonic()
        conn = send_case(base_url, case, run, timeout=cancel["deadline_ms"] / 1000.0)
        try:
            conn.getresponse()
            return time.monotonic() - t0, "ok"
        except (socket.timeout, TimeoutError):
            return time.monotonic() - t0, "timeout"
        finally:
            conn.close()
    conn = send_case(base_url, case, run)
    sock = conn.sock  # http.client drops conn.sock once a Connection: close response starts
    resp = conn.getresponse()
    seen = 0
    buf = b""
    while seen < cancel["after_events"]:
        chunk = resp.read1(65536) if hasattr(resp, "read1") else resp.read(1)
        if not chunk:
            break
        buf += chunk
        seen = sum(1 for e, d in iter_sse(buf.rsplit(b"\n\n", 1)[0] + b"\n\n") if d)
    t0 = time.monotonic()
    try:
        sock.shutdown(socket.SHUT_RDWR)
    except OSError:
        pass
    resp.close()
    sock.close()
    conn.close()
    return time.monotonic() - t0, "cancelled" if seen >= cancel["after_events"] else "stream_truncated"
