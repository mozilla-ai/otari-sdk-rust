#!/usr/bin/env python3
"""Self-test for the Otari SDK conformance pack. Stdlib only, no network beyond 127.0.0.1.

    python3 selftest.py            (or: python3 -m unittest selftest -v, from the pack dir)

Proves: manifest/byte integrity and tamper detection; case schema; the SSE parser;
every case's ``expect`` equals what the reference client derives from the fixture
bytes over a real socket; auth mismatch reporting; per-call request ids; run
namespace isolation; and the cancellation handshake (server observes the client
disconnect, via long-poll, with no sleeps).
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import uuid
from urllib.request import Request, urlopen

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True

import pack  # noqa: E402
import reference_client as rc  # noqa: E402


def load_cases():
    out = []
    root = os.path.join(HERE, "cases")
    for name in sorted(os.listdir(root)):
        with open(os.path.join(root, name, "case.json"), "rb") as fh:
            out.append(json.loads(fh.read().decode("utf-8")))
    return out


def subst(value, call):
    if isinstance(value, str):
        return value.replace("{{call}}", str(call))
    if isinstance(value, dict):
        return {k: subst(v, call) for k, v in value.items()}
    if isinstance(value, list):
        return [subst(v, call) for v in value]
    return value


class Server(object):
    def __init__(self, pack_dir=HERE):
        self.proc = subprocess.Popen(
            [sys.executable, "-I", os.path.join(HERE, "replay_server.py"), "--pack", pack_dir, "--exit-on-stdin-eof"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.info = json.loads(self.proc.stdout.readline().decode("utf-8"))
        self.base = self.info["base_url"]

    def get(self, path):
        with urlopen(self.base + path, timeout=10) as r:
            return json.loads(r.read().decode("utf-8"))

    def post(self, path):
        with urlopen(Request(self.base + path, data=b"", method="POST"), timeout=10) as r:
            return json.loads(r.read().decode("utf-8"))

    def close(self):
        try:
            self.post("/__control/shutdown")
        except Exception:
            pass
        self.proc.stdin.close()
        try:
            self.proc.wait(5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        self.proc.stdout.close()


SERVER = None


def setUpModule():
    global SERVER
    SERVER = Server()


def tearDownModule():
    SERVER.close()


def run_token():
    return uuid.uuid4().hex[:12]


class ManifestTests(unittest.TestCase):
    def test_pack_checks_clean(self):
        self.assertEqual(pack.check(HERE), [])

    def test_manifest_is_reproducible(self):
        with open(os.path.join(HERE, "MANIFEST.json"), "r") as fh:
            self.assertEqual(fh.read(), pack.canonical_json(pack.build_manifest(HERE)))

    def test_server_reports_digest(self):
        self.assertEqual(SERVER.info["manifest_sha256"], pack.digest(HERE))
        self.assertEqual(SERVER.info["fixtures_version"], pack.FIXTURES_VERSION)

    def test_tamper_and_extra_file_and_source_are_detected(self):
        tmp = tempfile.mkdtemp()
        try:
            dst = os.path.join(tmp, "pack")
            shutil.copytree(HERE, dst, ignore=shutil.ignore_patterns("__pycache__", "SOURCE"))
            body = os.path.join(dst, "cases", "stream.chat.error_then_done", "body.sse")
            with open(body, "ab") as fh:
                fh.write(b"data: [DONE]\n\n")
            with open(os.path.join(dst, "cases", "local.txt"), "w") as fh:
                fh.write("x")
            errs = pack.check(dst)
            self.assertTrue(any("byte mismatch" in e for e in errs), errs)
            self.assertTrue(any("unlisted file" in e for e in errs), errs)
            self.assertTrue(any("SOURCE missing" in e for e in pack.check(dst, with_source=True)))
            with open(os.path.join(dst, "SOURCE"), "w") as fh:
                fh.write("canonical_repo=x\ncanonical_commit=y\nmanifest_sha256=%s\nfixtures_version=1\n" % ("0" * 64))
            self.assertTrue(any("manifest_sha256 does not match" in e for e in pack.check(dst, with_source=True)))
        finally:
            shutil.rmtree(tmp)

    def test_every_expected_kind_is_declared(self):
        with open(os.path.join(HERE, "kinds.json")) as fh:
            kinds = json.load(fh)["kinds"]
        self.assertTrue(set(rc.CODE_KINDS.values()) <= set(kinds))
        self.assertTrue(set(rc.STATUS_KINDS.values()) <= set(kinds))


class ParserTests(unittest.TestCase):
    def test_comments_crlf_and_multiline_data(self):
        body = b": keepalive\r\n\r\nevent: x\r\ndata: {\"a\":\r\ndata: 1}\r\n\r\n: keepalive\n\ndata: [DONE]\n\n"
        self.assertEqual(list(rc.iter_sse(body)), [("x", '{"a":\n1}'), (None, "[DONE]")])

    def test_code_and_request_id_validation(self):
        self.assertEqual(rc.valid_code(" budget_exceeded "), "budget_exceeded")
        for bad in ("Budget", "budget exceeded", "1abc", "", "a" * 65, None, 5):
            self.assertIsNone(rc.valid_code(bad))
        self.assertIsNone(rc.valid_request_id("has space"))
        self.assertIsNone(rc.valid_request_id("x" * 129))
        self.assertEqual(rc.valid_request_id("req_1"), "req_1")

    def test_error_frame_beats_trailing_done(self):
        body = b'data: {"choices":[{"delta":{"content":"a"},"finish_reason":null}]}\n\n' \
               b'data: {"error": {"message": "m"}}\n\ndata: [DONE]\n\n'
        self.assertEqual(rc.classify_stream("chat", body, None)["outcome"], "stream_error")


def _compare(test, case, got, call=1):
    exp = subst(case["expect"], call)
    alts = exp.get("also_acceptable", [])
    test.assertEqual(got["outcome"], exp["outcome"], "%s: %s" % (case["id"], got))
    test.assertEqual(got.get("request_id"), exp.get("request_id"), case["id"])
    for k, v in (exp.get("error") or {}).items():
        test.assertEqual(got["error"].get(k), v, "%s error.%s" % (case["id"], k))
    for k, v in (exp.get("stream") or {}).items():
        test.assertEqual(got["stream"].get(k), v, "%s stream.%s" % (case["id"], k))
    if "text" in exp:
        test.assertEqual(got.get("text"), exp["text"], case["id"])
    for alt in alts:
        test.assertIn("reason", alt)


class ReplayTests(unittest.TestCase):
    def test_cases_listed(self):
        self.assertEqual(SERVER.get("/__control/cases")["cases"], sorted(c["id"] for c in load_cases()))

    def test_every_non_cancel_case_matches_its_expectation(self):
        for case in load_cases():
            if case["contract"] == "cancellation":
                continue
            with self.subTest(case=case["id"]):
                run = run_token()
                got = rc.run_case(SERVER.base, case, run)
                _compare(self, case, got)
                obs = SERVER.get("/__control/observed/%s@%s" % (case["id"], run))
                self.assertEqual(obs["requests"], 1)
                self.assertEqual(obs["mismatches"], [])
                self.assertEqual(obs["completed"], 1)

    def test_auth_mismatch_explains_itself(self):
        cases = {c["id"]: c for c in load_cases()}
        wrong = json.loads(json.dumps(cases["auth.api_key"]))
        wrong["call"]["auth"] = "platform"
        wrong["call"]["credential"] = "conf-platform-token"
        got = rc.run_case(SERVER.base, wrong, run_token())
        self.assertEqual(got["outcome"], "conformance_mismatch")
        fields = {(p["field"], p.get("name")) for p in got["detail"]["conformance_mismatch"]}
        self.assertIn(("header", "otari-key"), fields)
        self.assertIn(("header", "authorization"), fields)

        wrong2 = json.loads(json.dumps(cases["auth.platform"]))
        wrong2["call"]["auth"] = "api_key"
        wrong2["call"]["credential"] = "conf-key"
        got = rc.run_case(SERVER.base, wrong2, run_token())
        self.assertEqual(got["outcome"], "conformance_mismatch")

    def test_request_ids_are_per_call_and_namespaced(self):
        case = {c["id"]: c for c in load_cases()}["rid.nonstream.ok"]
        run = run_token()
        first = rc.run_case(SERVER.base, case, run)
        second = rc.run_case(SERVER.base, case, run)
        other = rc.run_case(SERVER.base, case, run_token())
        self.assertEqual(first["request_id"], "req_conf_rid_nonstream_ok_1")
        self.assertEqual(second["request_id"], "req_conf_rid_nonstream_ok_2")
        self.assertEqual(other["request_id"], "req_conf_rid_nonstream_ok_1")
        obs = SERVER.get("/__control/observed/rid.nonstream.ok@%s" % run)
        self.assertEqual(obs["request_ids"], ["req_conf_rid_nonstream_ok_1", "req_conf_rid_nonstream_ok_2"])
        SERVER.post("/__control/reset/rid.nonstream.ok@%s" % run)
        self.assertEqual(rc.run_case(SERVER.base, case, run)["request_id"], "req_conf_rid_nonstream_ok_1")

    def test_unknown_case_is_404(self):
        try:
            urlopen(SERVER.base + "/__case/nope.case/api/v1/chat/completions", data=b"{}", timeout=5)
            self.fail("expected 404")
        except Exception as e:  # HTTPError
            self.assertEqual(getattr(e, "code", None), 404)


class CancellationTests(unittest.TestCase):
    def _case(self, cid):
        return {c["id"]: c for c in load_cases()}[cid]

    def test_stream_mid_cancel_is_observed(self):
        case = self._case("cancel.stream_mid")
        for _ in range(3):  # repeat to show it is not timing-dependent
            run = run_token()
            t0 = time.monotonic()
            elapsed, outcome = rc.run_cancel_case(SERVER.base, case, run)
            self.assertEqual(outcome, "cancelled")
            self.assertLess(elapsed * 1000, case["expect"]["client_returns_within_ms"])
            obs = SERVER.get("/__control/observed/cancel.stream_mid@%s?wait_ms=%d"
                             % (run, case["expect"]["server_observes_disconnect_within_ms"]))
            self.assertTrue(obs["disconnected"], obs)
            self.assertEqual(obs["completed"], 0)
            self.assertLess((time.monotonic() - t0) * 1000, 2500)
            self.assertEqual(obs["request_ids"], ["req_conf_cancel_stream_mid_1"])

    def test_before_headers_deadline_is_observed(self):
        case = self._case("cancel.before_headers")
        run = run_token()
        elapsed, outcome = rc.run_cancel_case(SERVER.base, case, run)
        self.assertEqual(outcome, "timeout")  # listed in also_acceptable
        self.assertIn("timeout", [a.get("outcome") for a in case["expect"]["also_acceptable"]])
        self.assertLess(elapsed * 1000, case["call"]["cancel"]["within_ms"])
        obs = SERVER.get("/__control/observed/cancel.before_headers@%s?wait_ms=2000" % run)
        self.assertTrue(obs["disconnected"], obs)
        self.assertEqual(obs["completed"], 0)

    def test_server_still_serves_after_disconnects(self):
        self.assertEqual(SERVER.get("/__control/health"), {"ok": True})


if __name__ == "__main__":
    unittest.main(verbosity=2)
