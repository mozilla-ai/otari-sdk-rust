#!/usr/bin/env python3
"""Otari SDK conformance replay server (tier 1, mocked). Stdlib only, Python >= 3.8.

Serves the byte fixtures under ``cases/`` on a real loopback socket so an SDK's
public API can be driven against them with no gateway, no credentials and no
network beyond 127.0.0.1.

    python3 replay_server.py [--pack DIR] [--port 0] [--exit-on-stdin-eof]

Line 1 of stdout is one JSON object: {"port": N, "base_url": ..., "fixtures_version": ...,
"manifest_sha256": ...}. Everything after that goes to stderr.

Routing
  /__case/<case-id>[@<run>]/<rest>   replay case <case-id>; <rest> must match case.request.path.
                                     <run> is an optional namespace token (e.g. a test name or
                                     uuid) so parallel or repeated tests never share counters.
  GET  /__control/health             {"ok": true}
  GET  /__control/cases              {"cases": [ids...]}
  GET  /__control/observed/<case-id>[@<run>][?wait_ms=N]
                                     what the server saw for that namespace; with wait_ms it
                                     long-polls until a disconnect or completion is recorded
                                     (the cancellation handshake), returning early.
  POST /__control/reset/<case-id>[@<run>]
  POST /__control/shutdown

An SDK harness sets the SDK base URL (gateway origin) to
``http://127.0.0.1:<port>/__case/<case-id>@<run>``; the SDK appends ``/api/v1/...``.
"""

import argparse
import hashlib
import json
import os
import re
import select
import socket
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlsplit

HERE = os.path.dirname(os.path.abspath(__file__))
CALL_TOKEN = "{{call}}"
CASE_PREFIX = "/__case/"
CONTROL_PREFIX = "/__control/"
# after_body: "close" | "keepalive:<interval_ms>x<count>[:comment|:ping]"
AFTER_BODY_RE = r"^keepalive:(\d+)x(\d+)(?::(comment|ping))?$"
# The gateway's own keepalive frames (src/gateway/streaming.py @ 5984c344d).
KEEPALIVE_FRAMES = {
    "comment": b": keepalive\n\n",
    "ping": b'event: ping\ndata: {"type": "ping"}\n\n',
}


def load_cases(pack_dir):
    cases = {}
    root = os.path.join(pack_dir, "cases")
    for name in sorted(os.listdir(root)):
        case_path = os.path.join(root, name, "case.json")
        if not os.path.isfile(case_path):
            continue
        with open(case_path, "rb") as fh:
            case = json.loads(fh.read().decode("utf-8"))
        body_file = case["response"].get("body_file")
        body = b""
        if body_file:
            with open(os.path.join(root, name, body_file), "rb") as fh:
                body = fh.read()
        case["_body"] = body
        cases[case["id"]] = case
    return cases


def split_sse_events(body):
    """Split SSE bytes into events (each ending in a blank line) so each is flushed alone."""
    events = []
    for part in body.split(b"\n\n"):
        if part:
            events.append(part + b"\n\n")
    return events


def json_subset(expected, actual):
    if isinstance(expected, dict):
        if not isinstance(actual, dict):
            return False
        return all(k in actual and json_subset(v, actual[k]) for k, v in expected.items())
    return expected == actual


class Observed(object):
    def __init__(self):
        self.requests = 0
        self.request_ids = []
        self.mismatches = []
        self.disconnected = False
        self.disconnected_after_ms = None
        self.completed = 0
        self.cond = threading.Condition()

    def as_json(self):
        return {
            "completed": self.completed,
            "disconnected": self.disconnected,
            "disconnected_after_ms": self.disconnected_after_ms,
            "mismatches": self.mismatches,
            "request_ids": self.request_ids,
            "requests": self.requests,
        }


class State(object):
    def __init__(self, cases, manifest_sha256, fixtures_version):
        self.cases = cases
        self.manifest_sha256 = manifest_sha256
        self.fixtures_version = fixtures_version
        self.lock = threading.Lock()
        self.observed = {}

    def obs(self, key):
        with self.lock:
            if key not in self.observed:
                self.observed[key] = Observed()
            return self.observed[key]

    def reset(self, key):
        with self.lock:
            self.observed.pop(key, None)


class PeerGone(Exception):
    pass


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "otari-conformance-replay"
    sys_version = ""

    def log_message(self, fmt, *args):  # keep stdout clean; quiet stderr unless asked
        if os.environ.get("OTARI_CONFORMANCE_VERBOSE"):
            sys.stderr.write("replay: " + (fmt % args) + "\n")

    # --- plumbing ---------------------------------------------------------
    def _read_body(self):
        length = int(self.headers.get("Content-Length") or 0)
        if length:
            return self.rfile.read(length)
        if (self.headers.get("Transfer-Encoding") or "").lower() == "chunked":
            out = b""
            while True:
                size = int(self.rfile.readline().strip().split(b";")[0], 16)
                if size == 0:
                    self.rfile.readline()
                    return out
                out += self.rfile.read(size)
                self.rfile.readline()
        return b""

    def _send_json(self, status, obj, extra_headers=None):
        data = json.dumps(obj, sort_keys=True).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        for k, v in (extra_headers or {}).items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(data)
        self.close_connection = True

    def _peer_closed(self, timeout_s):
        """Wait up to timeout_s; True if the client closed or reset the socket."""
        sock = self.connection
        try:
            readable, _, _ = select.select([sock], [], [], timeout_s)
        except (OSError, ValueError):
            return True
        if not readable:
            return False
        try:
            data = sock.recv(1, socket.MSG_PEEK)
        except (ConnectionResetError, BrokenPipeError, OSError):
            return True
        if data == b"":
            return True
        # Client sent extra bytes (pipelining); not a close. Drain them so select doesn't spin.
        try:
            sock.recv(65536)
        except OSError:
            return True
        return False

    def _write(self, data):
        try:
            self.wfile.write(data)
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError, OSError):
            raise PeerGone()

    def _chunk(self, data):
        if data:
            self._write(b"%x\r\n" % len(data) + data + b"\r\n")

    # --- verbs ------------------------------------------------------------
    def do_GET(self):
        self._dispatch("GET")

    def do_POST(self):
        self._dispatch("POST")

    def do_DELETE(self):
        self._dispatch("DELETE")

    def _dispatch(self, method):
        self.close_connection = True
        parts = urlsplit(self.path)
        path = unquote(parts.path)
        body = self._read_body()
        try:
            if path.startswith(CONTROL_PREFIX):
                return self._control(method, path[len(CONTROL_PREFIX):], parse_qs(parts.query))
            if path.startswith(CASE_PREFIX):
                return self._case(method, path[len(CASE_PREFIX):], body)
            return self._send_json(404, {"conformance_error": "unknown route", "path": path})
        except PeerGone:
            return

    def _control(self, method, rest, query):
        st = self.server.state
        if rest == "health":
            return self._send_json(200, {"ok": True})
        if rest == "cases":
            return self._send_json(200, {"cases": sorted(st.cases)})
        if rest == "shutdown" and method == "POST":
            self._send_json(200, {"ok": True})
            threading.Thread(target=self.server.shutdown, daemon=True).start()
            return
        if rest.startswith("observed/"):
            key = rest[len("observed/"):]
            obs = st.obs(key)
            wait_ms = int((query.get("wait_ms") or ["0"])[0])
            deadline = time.monotonic() + wait_ms / 1000.0
            with obs.cond:
                while not (obs.disconnected or obs.completed) and time.monotonic() < deadline:
                    obs.cond.wait(max(0.0, deadline - time.monotonic()))
                snap = obs.as_json()
            return self._send_json(200, snap)
        if rest.startswith("reset/") and method == "POST":
            st.reset(rest[len("reset/"):])
            return self._send_json(200, {"ok": True})
        return self._send_json(404, {"conformance_error": "unknown control route"})

    def _case(self, method, rest, body):
        st = self.server.state
        key, _, sub = rest.partition("/")
        case_id = key.split("@", 1)[0]
        case = st.cases.get(case_id)
        if case is None:
            return self._send_json(404, {"conformance_error": "unknown case", "case": case_id})
        t0 = time.monotonic()
        obs = st.obs(key)
        with obs.cond:
            obs.requests += 1
            call = obs.requests
        mismatch = self._match(case["request"], method, "/" + sub, body)
        if mismatch:
            with obs.cond:
                obs.mismatches.append(mismatch)
                obs.completed += 1
                obs.cond.notify_all()
            return self._send_json(
                400, {"conformance_mismatch": mismatch, "case": case_id},
                {"Otari-Conformance-Mismatch": "1"},
            )
        resp = case["response"]
        headers = [(k, v.replace(CALL_TOKEN, str(call))) for k, v in sorted(resp.get("headers", {}).items())]
        for k, v in headers:
            if k.lower() == "otari-request-id":
                with obs.cond:
                    obs.request_ids.append(v)

        def mark(disconnected):
            with obs.cond:
                if disconnected and not obs.disconnected:
                    obs.disconnected = True
                    obs.disconnected_after_ms = int((time.monotonic() - t0) * 1000)
                if not disconnected:
                    obs.completed += 1
                obs.cond.notify_all()

        try:
            delay = resp.get("delay_headers_ms", 0) / 1000.0
            end = time.monotonic() + delay
            while time.monotonic() < end:
                if self._peer_closed(min(0.05, max(0.0, end - time.monotonic()))):
                    raise PeerGone()
            data = case["_body"]
            sse = case.get("stream") and resp["status"] == 200
            self.send_response(resp["status"])
            for k, v in headers:
                self.send_header(k, v)
            self.send_header("Connection", "close")
            if sse:
                self.send_header("Transfer-Encoding", "chunked")
                self.send_header("Cache-Control", "no-cache")
            else:
                self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.flush()
            try:
                self.connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            except OSError:
                pass
            if not sse:
                self._write(data)
                mark(False)
                return
            for ev in split_sse_events(data):
                self._chunk(ev)
            self._after_body(resp.get("after_body", "close"))
            self._write(b"0\r\n\r\n")
            mark(False)
        except PeerGone:
            mark(True)

    def _after_body(self, spec):
        if spec == "close":
            return
        m = re.match(AFTER_BODY_RE, spec)
        if not m:
            raise ValueError("bad after_body: %r" % spec)
        interval = int(m.group(1)) / 1000.0
        count = int(m.group(2))
        frame = KEEPALIVE_FRAMES[m.group(3) or "comment"]
        for _ in range(count):
            if self._peer_closed(interval):
                raise PeerGone()
            self._chunk(frame)

    def _match(self, req, method, path, body):
        problems = []
        if method != req.get("method", "POST"):
            problems.append({"field": "method", "expected": req.get("method"), "actual": method})
        if not re.match(req["path"], path):
            problems.append({"field": "path", "expected": req["path"], "actual": path})
        for name, pattern in sorted(req.get("headers_match", {}).items()):
            value = self.headers.get(name)
            if value is None or not re.match(pattern, value):
                problems.append({"field": "header", "name": name, "expected": pattern,
                                 "actual": None if value is None else "<redacted>"})
        for name in req.get("headers_absent", []):
            if self.headers.get(name) is not None:
                problems.append({"field": "header", "name": name, "expected": "absent", "actual": "<present>"})
        if "body_match" in req:
            try:
                parsed = json.loads(body.decode("utf-8")) if body else None
            except ValueError:
                parsed = None
            if not json_subset(req["body_match"], parsed):
                problems.append({"field": "body", "expected_subset": req["body_match"]})
        return problems or None


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pack", default=HERE)
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=0)
    ap.add_argument("--exit-on-stdin-eof", action="store_true",
                    help="exit when stdin closes, so the server dies with the test process")
    args = ap.parse_args(argv)
    with open(os.path.join(args.pack, "MANIFEST.json"), "rb") as fh:
        manifest_bytes = fh.read()
    manifest = json.loads(manifest_bytes.decode("utf-8"))
    state = State(load_cases(args.pack), hashlib.sha256(manifest_bytes).hexdigest(),
                  manifest["fixtures_version"])
    httpd = ThreadingHTTPServer((args.host, args.port), Handler)
    httpd.daemon_threads = True
    httpd.state = state
    port = httpd.server_address[1]
    sys.stdout.write(json.dumps({
        "base_url": "http://%s:%d" % (args.host, port),
        "fixtures_version": state.fixtures_version,
        "manifest_sha256": state.manifest_sha256,
        "port": port,
    }, sort_keys=True) + "\n")
    sys.stdout.flush()
    if args.exit_on_stdin_eof:
        def watch():
            try:
                while sys.stdin.read(4096):
                    pass
            except Exception:
                pass
            httpd.shutdown()
        threading.Thread(target=watch, daemon=True).start()
    try:
        httpd.serve_forever(poll_interval=0.1)
    except KeyboardInterrupt:
        pass
    finally:
        httpd.server_close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
