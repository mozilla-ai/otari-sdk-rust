//! Tier 1 shared SDK conformance suite (mocked replay, offline).
//!
//! Runs every case of the vendored pack (`tests/conformance/pack/`, canonical
//! copy in `mozilla-ai/otari-sdk-python`) through the public `otari` API
//! against the pack's loopback replay server. A case listed in
//! `tests/conformance/xfail.json` is a strict expected failure: if it passes,
//! the run fails, so the list cannot go stale.
//!
//! A green run covers the SDK's parsing and classification of recorded gateway
//! bytes only. It makes no claim about a live gateway or a clean install; see
//! the pack README's coverage boundary.
//!
//! Requires `python3` (stdlib only). Without it the suite skips, unless
//! `CI=true`, where it fails.

#[path = "conformance/adapter.rs"]
mod adapter;

use std::fmt::Write as _;
use std::process::Command;

use futures::StreamExt;

use adapter::{
    evaluate, load_cases, load_kinds, load_xfail, run_case, run_id, server, RequestId, PACK,
};

/// The whole replay suite must finish well within the pack's 30 s budget.
const SUITE_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

/// Cases in flight at once.
const CONCURRENCY: usize = 4;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn replay_cases() {
    let Some(server) = server() else { return };
    let started = std::time::Instant::now();
    let cases = load_cases();
    let xfail = load_xfail();

    let runs = cases.iter().map(|(id, case)| async move {
        let run = run_id("case");
        let out = run_case(case, &server.case_url(id, &run)).await;
        let observed = server.observed(id, &run, 2000).await;
        let mut notes = Vec::new();
        let (problems, allowance) = evaluate(case, &out, &observed, 1, &mut notes);
        (id.clone(), problems, allowance, notes)
    });
    // The replay server's listen backlog is small, so bound the parallelism.
    let mut results: Vec<_> = futures::stream::iter(runs)
        .buffer_unordered(CONCURRENCY)
        .collect()
        .await;
    results.sort_by(|a, b| a.0.cmp(&b.0));

    let mut failures = Vec::new();
    let (mut passed, mut allowed, mut xfailed) = (0, 0, 0);
    for (id, problems, allowance, notes) in results {
        let expected_failure = xfail.get(&id);
        let status = match (problems.is_empty(), expected_failure) {
            (true, None) => {
                passed += 1;
                if allowance.is_some() {
                    allowed += 1;
                }
                "pass"
            }
            (false, Some(_)) => {
                xfailed += 1;
                "xfail"
            }
            (true, Some(entry)) => {
                failures.push(format!(
                    "{id}: listed in xfail.json ({entry}) but passed; remove the entry"
                ));
                "XPASS"
            }
            (false, None) => {
                failures.push(format!("{id}:\n    {}", problems.join("\n    ")));
                "FAIL"
            }
        };
        let mut line = format!("{status:5} {id}");
        if let Some(reason) = allowance {
            let _ = write!(line, " [allowed: {reason}]");
        }
        for note in notes {
            let _ = write!(line, " [note: {note}]");
        }
        println!("{line}");
    }

    let elapsed = started.elapsed();
    println!(
        "conformance: {} cases, {passed} pass ({allowed} via allowance), {xfailed} xfail, {} fail, in {:.2} s",
        cases.len(),
        failures.len(),
        elapsed.as_secs_f64()
    );
    assert!(
        failures.is_empty(),
        "conformance failures:\n{}",
        failures.join("\n")
    );
    assert!(elapsed < SUITE_BUDGET, "suite took {elapsed:?}");
}

/// Two calls in one namespace report their own request IDs, `_1` then `_2`.
#[tokio::test]
async fn request_id_is_per_call() {
    let Some(server) = server() else { return };
    let id = "rid.nonstream.ok";
    let case = &load_cases()[id];
    let run = run_id("per-call");
    let url = server.case_url(id, &run);
    let first = run_case(case, &url).await;
    let second = run_case(case, &url).await;
    let observed = server.observed(id, &run, 0).await;

    assert_eq!(observed["requests"], 2);
    assert_eq!(observed["mismatches"], serde_json::json!([]));
    assert_eq!((first.outcome, second.outcome), ("ok", "ok"));
    assert_eq!(
        first.request_id,
        RequestId::Reported(Some("req_conf_rid_nonstream_ok_1".into()))
    );
    assert_eq!(
        second.request_id,
        RequestId::Reported(Some("req_conf_rid_nonstream_ok_2".into()))
    );
}

#[test]
fn xfail_entries_are_well_formed() {
    let cases = load_cases();
    for (id, entry) in load_xfail() {
        let case = cases
            .get(&id)
            .unwrap_or_else(|| panic!("xfail.json lists {id}, which the pack does not have"));
        let obj = entry.as_object().expect("xfail entry is an object");
        let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["issue", "reason"], "{id}");
        let reason = obj["reason"].as_str().unwrap_or_default();
        // At merge only `unsupported` entries are allowed; P0 gaps must be fixed.
        assert_eq!(reason, "unsupported", "{id}");
        assert!(
            obj["issue"].as_str().is_some_and(|i| !i.trim().is_empty()),
            "{id}: issue link required"
        );
        // A cancel.* failure needs fixing or a tracked issue, never 'unsupported'.
        assert_ne!(case["contract"], "cancellation", "{id}");
    }
}

#[test]
fn every_case_kind_is_known() {
    let kinds = load_kinds();
    for (id, case) in load_cases() {
        if let Some(kind) = case["expect"]["error"]["kind"].as_str() {
            assert!(kinds.get(kind).is_some(), "{id}: unknown kind {kind}");
        }
    }
}

fn run_pack_tool(args: &[&str]) {
    let output = Command::new("python3")
        .arg("-I")
        .args(args)
        .output()
        .expect("python3 runs");
    assert!(
        output.status.success(),
        "{args:?} failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Any local edit to the vendored pack (bytes, unlisted file, stale `SOURCE`,
/// CRLF) fails here.
#[tokio::test]
async fn pack_integrity() {
    let Some(server) = server() else { return };
    run_pack_tool(&[&format!("{PACK}/pack.py"), "check", "--source"]);

    let source = std::fs::read_to_string(format!("{PACK}/SOURCE")).expect("SOURCE");
    let pinned = source
        .lines()
        .find_map(|l| l.strip_prefix("manifest_sha256="))
        .expect("SOURCE manifest_sha256");
    assert_eq!(
        server.manifest_sha256, pinned,
        "server announces the pinned pack"
    );
    let fixtures = source
        .lines()
        .find_map(|l| l.strip_prefix("fixtures_version="))
        .expect("SOURCE fixtures_version");
    assert_eq!(server.fixtures_version.to_string(), fixtures);
}

/// The pack's own oracle still derives every case's `expect` from its bytes.
#[tokio::test]
async fn pack_selftest() {
    if server().is_none() {
        return;
    }
    run_pack_tool(&[&format!("{PACK}/selftest.py")]);
}
