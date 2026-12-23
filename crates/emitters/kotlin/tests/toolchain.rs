//! The generated client, compiled by the real `kotlinc` with warnings as errors and called: every
//! contract of the repository, the wire goldens, the rule vectors, a server that answers by hand and
//! the generated Node servers. The programs are in `tests/toolchain/kotlin`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use serde_json::{Value, json};
use veld_rules::vectors::{Case, Produced, compare_produced, run_case, value_at};

use common::fixtures::{VECTORS, vector_cases, vector_ir};
use common::kotlin::kotlin;
use common::node::{Server, servers};
use common::repo_root;

fn wire() -> String {
    repo_root().join("tests/wire").display().to_string()
}

/// Building the shared fixtures is the test: any warning of `kotlinc` fails it.
#[test]
fn every_contract_compiles_without_a_warning() {
    kotlin("every_contract_compiles_without_a_warning");
}

#[test]
fn the_wire_goldens_hold() {
    if let Some(k) = kotlin("the_wire_goldens_hold") {
        let out = k.run("veldtest.Golden", &[&wire()]);
        assert!(out.contains("golden ok"), "{out}");
    }
}

#[test]
fn separately_generated_packages_agree() {
    let name = "separately_generated_packages_agree";
    let (Some(k), Some(work)) = (kotlin(name), servers(name)) else {
        return;
    };
    let alpha = Server::start(work, "shop/eq_serve.js", &["alpha"]);
    let beta = Server::start(work, "shop/eq_serve.js", &["beta"]);
    let out = k.run("veldtest.Equality", &[&alpha.url, &beta.url]);
    assert!(out.contains("equality ok"), "{out}");
}

/// The client of each transport against the generated Node server.
#[test]
fn round_trip_against_the_node_server() {
    let name = "round_trip_against_the_node_server";
    let (Some(k), Some(work)) = (kotlin(name), servers(name)) else {
        return;
    };
    for class in ["veldtest.RoundTrip", "veldtest.okhttp.RoundTrip"] {
        let server = Server::start(work, "orders/serve.js", &[]);
        let out = k.run(class, &[&server.url]);
        assert!(out.contains("round trip ok"), "{class}: {out}");
    }
}

/// The same client from Java, compiled by `javac` against the classes Kotlin made.
#[test]
fn a_java_program_calls_the_client() {
    let name = "a_java_program_calls_the_client";
    let (Some(k), Some(work)) = (kotlin(name), servers(name)) else {
        return;
    };
    let server = Server::start(work, "orders/serve.js", &[]);
    let out = k.run_source("JavaCaller.java", &[&server.url]);
    assert!(out.contains("java caller ok"), "{out}");
}

#[test]
fn requests_failures_and_deadlines() {
    if let Some(k) = kotlin("requests_failures_and_deadlines") {
        for class in ["veldtest.Transport", "veldtest.okhttp.Transport"] {
            let out = k.run(class, &[]);
            assert!(out.contains("transport ok"), "{class}: {out}");
        }
    }
}

#[test]
fn server_sent_events() {
    let name = "server_sent_events";
    let (Some(k), Some(work)) = (kotlin(name), servers(name)) else {
        return;
    };
    for class in ["veldtest.Streams", "veldtest.okhttp.Streams"] {
        let server = Server::start(work, "live/stream_server.js", &[]);
        let flaky = Server::start(work, "live/flaky_serve.js", &[]);
        let out = k.run(class, &[&server.url, &flaky.url, &wire()]);
        assert!(out.contains("streams ok"), "{class}: {out}");
    }
}

#[test]
fn web_sockets() {
    let name = "web_sockets";
    let (Some(k), Some(work)) = (kotlin(name), servers(name)) else {
        return;
    };
    let server = Server::start(work, "live/stream_server.js", &[]);
    let flaky = Server::start(work, "live/flaky_serve.js", &[]);
    let out = k.run("veldtest.Sockets", &[&server.url, &flaky.url]);
    assert!(out.contains("sockets ok"), "{out}");
}

/// What only the server sets, and defaults, at every depth.
#[test]
fn nested_requests_and_answers() {
    if let Some(k) = kotlin("nested_requests_and_answers") {
        let out = k.run("veldtest.Nested", &[]);
        assert!(out.contains("nested ok"), "{out}");
    }
}

#[test]
fn streams_and_sockets_give_their_connections_back() {
    if let Some(k) = kotlin("streams_and_sockets_give_their_connections_back") {
        let out = k.run("veldtest.Cleanup", &[]);
        assert!(out.contains("cleanup ok"), "{out}");
    }
}

/// The function of the README that ties a call to a coroutine.
#[test]
fn a_cancelled_coroutine_gives_its_call_up() {
    if let Some(k) = kotlin("a_cancelled_coroutine_gives_its_call_up") {
        let out = k.run("veldtest.Coroutines", &[]);
        assert!(out.contains("coroutines ok"), "{out}");
    }
}

/// The README promises Android from API level 26.
#[test]
fn android_8_has_everything_the_client_uses() {
    let name = "android_8_has_everything_the_client_uses";
    let Some(k) = kotlin(name) else {
        return;
    };
    match k.missing_on_android() {
        Ok(out) => assert!(out.contains("checked, 0 missing"), "{out}"),
        Err(why) => {
            common::kotlin::skip::<()>(name, &why);
        }
    }
}

#[test]
fn rules_policies_states_and_messages_offline() {
    if let Some(k) = kotlin("rules_policies_states_and_messages_offline") {
        let out = k.run("veldtest.Offline", &[&wire()]);
        assert!(out.contains("offline ok"), "{out}");
    }
}

#[test]
fn validate_false_sends_unchecked_requests() {
    if let Some(k) = kotlin("validate_false_sends_unchecked_requests") {
        let out = k.run("veldtest.Unvalidated", &[]);
        assert!(out.contains("unvalidated ok"), "{out}");
    }
}

/// A malformed text in a derived member: no Kotlin value holds it, so none can be checked.
const NOT_A_VALUE: &str = "a value the caller sent is dropped even when it is malformed";

/// Every vector of `tests/rules/core` through generated code, but those of a server whose output
/// mode is off, which a client has not, and [`NOT_A_VALUE`]. The reference evaluator runs the same
/// cases, so a wrong vector cannot pass for a right client.
#[test]
fn the_shared_rule_vectors_pass() {
    let Some(k) = kotlin("the_shared_rule_vectors_pass") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut failures = Vec::new();
    for group in VECTORS {
        let ir = vector_ir(group);
        let cases: Vec<Case> = vector_cases(group)
            .into_iter()
            .filter(|c| !c.output_is_off() && c.name != NOT_A_VALUE)
            .collect();
        let lines: Vec<String> = cases.iter().map(line_of).collect();
        let file = dir.path().join(format!("{group}.jsonl"));
        std::fs::write(&file, lines.join("\n")).unwrap();
        let out = k.run("veldtest.Vectors", &[group, &file.display().to_string()]);
        let answers: Vec<Value> = out
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(answers.len(), cases.len(), "{group}");
        for (case, answer) in cases.iter().zip(&answers) {
            run_case(&ir, case).unwrap_or_else(|m| panic!("{group}: the reference: {m}"));
            if let Err(why) = compare(case, answer) {
                failures.push(format!("{group}: {}: {why}", case.name));
            }
        }
        eprintln!("vectors: {group}: {} cases", cases.len());
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn line_of(case: &Case) -> String {
    json!({
        "type": case.ty, "value": case.value, "request": case.request, "partial": case.partial,
        "flags": case.flags, "provider": case.provider, "derive": !case.computed.is_empty(),
    })
    .to_string()
}

fn compare(case: &Case, answer: &Value) -> Result<(), String> {
    if let Some(why) = answer.get("failed") {
        return Err(format!("the program failed: {why}"));
    }
    let produced: Vec<Produced> = serde_json::from_value(answer["violations"].clone()).unwrap();
    compare_produced(case, &produced).map_err(|m| m.to_string())?;
    for (path, expected) in &case.computed {
        let found = value_at(&answer["derived"], path).cloned();
        if found.clone().unwrap_or(Value::Null) != *expected {
            return Err(format!("{path} is {found:?}, not {expected}"));
        }
    }
    Ok(())
}
