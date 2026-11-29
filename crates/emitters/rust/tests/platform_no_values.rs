//! Platform phase P4, part 1: no message repeats a value (`spec/rules.md` section 19.3,
//! `spec/targets/rust.md` section 19.1). A marker string goes through the generated server, the
//! generated client and the events runtime; the messages that used to repeat a value are fixed texts.
//!
//! Without `cargo` the toolchain tests are skipped unless `VELD_REQUIRE_TOOLCHAINS=1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use serde_json::json;
use veld_codegen::Role;

const CONTRACT: &str = "tests/toolchain/contract/platform_p4/no_values.veld";
const EVENTS: &str = "tests/toolchain/contract/platform_p4/no_values_events.veld";

/// A marker string goes through every path of the generated server and client that writes a
/// message, a detail, a title or an error text, and the program searches every text for it.
#[test]
fn no_message_of_the_server_or_the_client_repeats_a_value() {
    if !cargo_or_skip() {
        return;
    }
    let ir = compile_path(CONTRACT, "probe");
    let all = ir.services.iter().map(|s| s.id).collect();
    let server = run(
        &ir,
        Role::Server,
        all,
        vec![],
        None,
        json!({ "crate-name": "probe-server" }),
    );
    let client = gen_client(&ir, "probe-client", None);
    let ws = harness_workspace("no-values-ws", &server, &client, "no-values-harness");
    build_lint_and_run(
        &ws,
        ("probe-server", "probe-client", "no-values-harness"),
        &[],
        "no values ok",
    );
}

/// The same for the events runtime: a publisher that refuses, a consumer that rejects.
#[test]
fn no_message_of_the_events_runtime_repeats_a_value() {
    if !cargo_or_skip() {
        return;
    }
    let ir = compile_path(EVENTS, "notes");
    let all = ir.services.iter().map(|s| s.id).collect();
    let server = run(
        &ir,
        Role::Server,
        all,
        vec![],
        None,
        json!({ "crate-name": "events-server" }),
    );
    let ws = work_dir().join("no-values-events-ws");
    let _ = std::fs::remove_dir_all(&ws);
    write_files(&ws.join("server"), &server);
    let harness = ws.join("harness");
    std::fs::create_dir_all(harness.join("src/bin")).unwrap();
    std::fs::write(
        harness.join("Cargo.toml"),
        "[package]\nname = \"events-harness\"\nversion = \"0.0.0\"\nedition = \"2021\"\npublish = false\n\n[dependencies]\nevents-server = { path = \"../server\" }\nserde_json = \"1\"\n",
    )
    .unwrap();
    let source =
        std::fs::read_to_string(repo_root().join("tests/toolchain/rust/events/no_values.rs"))
            .unwrap();
    std::fs::write(harness.join("src/bin/no_values.rs"), source).unwrap();
    std::fs::write(
        ws.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"server\", \"harness\"]\n",
    )
    .unwrap();
    let lock = repo_root().join("tests/toolchain/rust/Cargo.lock");
    if lock.exists() {
        std::fs::copy(&lock, ws.join("Cargo.lock")).unwrap();
    }
    run_ok(
        &mut cargo(&ws, &["build", "--workspace", "--bins"]),
        "cargo build",
    );
    let out = run_ok(
        &mut cargo(
            &ws,
            &["run", "-q", "-p", "events-harness", "--bin", "no_values"],
        ),
        "the driver no_values",
    );
    assert!(out.contains("events no values ok"), "{out}");
}

/// The places that used to put a value into a message, found by reading every interpolation of the
/// embedded runtime: each now writes a fixed text.
#[test]
fn the_messages_that_repeated_a_value_are_fixed_texts() {
    let root = repo_root().join("crates/emitters/rust/runtime");
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap();
    let events = read("events.rs");
    assert!(events.contains("`datacontenttype` is not `application/json`"));
    assert!(!events.contains("`datacontenttype` is `{ct}`"));
    assert!(events.contains("`data` could not be read as the event's type"));
    let server = read("server.rs");
    assert!(!server.contains("message: e.to_string() }"));
    assert!(!server.contains("invalid(\"type\", &e.to_string())"));
    assert!(!server.contains("sent.canonical()"));
    assert!(!server.contains("event.canonical()"));
    let client = read("client.rs");
    assert!(!client.contains("unreadable response: {e}"));
    assert!(!client.contains("unreadable event: {e}"));
    assert!(!client.contains("unreadable message: {e}"));
    assert!(!read("error.rs").contains("unreadable value of {}: {e}"));
    // A transport names no address: the library's text carries the URL.
    let reqwest = read("transport_reqwest.rs");
    assert!(reqwest.contains("\"the request timed out\""));
    assert!(!reqwest.contains(
        "fn failure(e: &reqwest::Error) -> Error {\n    Error::Transport(e.to_string())"
    ));
    assert!(read("transport_ureq.rs").contains("the request failed: {}"));
    // The reference evaluator says the same.
    let reference =
        std::fs::read_to_string(repo_root().join("crates/veld-rules/src/envelope/consume.rs"))
            .unwrap();
    assert!(reference.contains("`datacontenttype` is not `application/json`"));
    assert!(!reference.contains("`datacontenttype` is `{ct}`"));
}
