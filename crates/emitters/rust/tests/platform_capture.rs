//! The capture of `on_rule_violation` in the generated Rust server (`spec/rules.md` section 17.3,
//! `spec/targets/rust.md` section 19.2).
//!
//! Without `cargo` the toolchain tests are skipped unless `VELD_REQUIRE_TOOLCHAINS=1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use serde_json::{Value, json};
use veld_codegen::{FileSet, Role};
use veld_ir::Ir;

const CONTRACT: &str = "tests/toolchain/contract/platform_p4/capture.veld";
const REDACTION_CONTRACT: &str = "tests/wire/redaction/contract.veld";
const REDACTION_CASES: &str = "tests/wire/redaction/cases.json";

fn server(ir: &Ir, crate_name: &str, extra: Value) -> FileSet {
    let mut options = json!({ "crate-name": crate_name });
    for (k, v) in extra.as_object().unwrap() {
        options[k] = v.clone();
    }
    run(
        ir,
        Role::Server,
        ir.services.iter().map(|s| s.id).collect(),
        vec![],
        None,
        options,
    )
}

fn on() -> Value {
    json!({ "capture-violations": true })
}

/// Every captured event, through `veld_testing::from_violation`: the printed example compiles in
/// the contract, an input violation reproduces and passes, an output one says so, and every
/// redacted path is named as filled in.
fn round_trip(captures: &std::path::Path, ir: &Ir) {
    let text = std::fs::read_to_string(repo_root().join(CONTRACT)).unwrap();
    let written: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(captures).unwrap()).unwrap();
    assert!(
        written.len() >= 6,
        "{} captures were written",
        written.len()
    );
    for entry in &written {
        let name = entry["name"].as_str().unwrap();
        let event = &entry["event"];
        let found = veld_testing::from_violation(ir, event)
            .unwrap_or_else(|e| panic!("{name}: from_violation: {e}"));
        for path in event["capture"]["redacted"].as_array().unwrap() {
            // `phone` is optional in the contract, and an optional field stays absent when an
            // example is completed (spec/rules.md 12.2): nothing is filled in, so no note.
            if path.as_str().unwrap().ends_with(".phone") {
                continue;
            }
            let note = format!("filled in {}", path.as_str().unwrap());
            assert!(
                found.notes.contains(&note),
                "{name}: {note} in {:?}",
                found.notes
            );
        }
        let with_example = compile_text(&format!("{text}\n{}\n", found.block), "bookings");
        let runs = veld_testing::run_offline(&with_example, None);
        assert_eq!(runs.len(), 1, "{name}: {}", found.block);
        match entry["kind"].as_str().unwrap() {
            "input" => {
                let report = runs[0]
                    .result
                    .as_ref()
                    .unwrap_or_else(|e| panic!("{name}: {e}\n{}", found.block));
                assert!(report.passed(), "{name}: {report}\n{}", found.block);
                assert!(
                    !found.notes.iter().any(|n| n.contains("does not reproduce")),
                    "{name}: {:?}",
                    found.notes
                );
            }
            _ => assert!(
                found
                    .notes
                    .iter()
                    .any(|n| n.contains("the violation is of an output rule")),
                "{name}: {:?}",
                found.notes
            ),
        }
    }
}

/// The production handler: an input violation with the principal and `@pii` values at two depths, a
/// `require` with facts, an optional fact found, not asked for and not found, secrets in the body,
/// the fact and the principal, an output violation, an endpoint without auth, the clock, the hook
/// that turns it off; then every captured event through `from_violation`.
#[test]
fn the_capture_behaves_over_the_production_handler_and_round_trips() {
    if !cargo_or_skip() {
        return;
    }
    let ir = compile_path(CONTRACT, "bookings");
    let files = server(&ir, "bookings-server", on());
    let client = gen_client(&ir, "bookings-client", None);
    let ws = harness_workspace("capture-http-ws", &files, &client, "capture-harness");
    let captures = ws.join("captures.json");
    build_lint_and_run(
        &ws,
        ("bookings-server", "bookings-client", "capture-harness"),
        &[captures.to_str().unwrap()],
        "capture http ok",
    );
    round_trip(&captures, &ir);
}

/// The 11 cases of `tests/wire/redaction/cases.json` through the redaction of a server that
/// captures and audits nothing: the redaction is shared with the audit log, so its code is there
/// for a capture too. The contract has no service: one with an invariant is appended (a capture
/// needs an event of `on_rule_violation`).
#[test]
fn every_case_of_the_redaction_goldens_holds_for_a_server_that_only_captures() {
    if !cargo_or_skip() {
        return;
    }
    let mut text = std::fs::read_to_string(repo_root().join(REDACTION_CONTRACT)).unwrap();
    text.push_str(
        "\nmodel Probe {\n  n: int\n  rule nonNegative: n >= 0\n}\n\n@auth(none)\nservice Probes at \"/probes\" {\n  publishes GuestEvents\n  get \"/{id}\" getGuest(id: uuid) -> Guest\n  post \"/probe\" probe(body: Probe) -> Probe\n}\n",
    );
    let ir = compile_text(&text, "guests");
    let files = server(&ir, "guests-server", on());
    let platform = text_of(&files, "src/veld/platform.rs");
    assert!(
        !platform.contains("pub trait Limiter") && platform.contains("pub fn redact("),
        "the redaction is there"
    );
    let client = gen_client(&ir, "guests-client", None);
    let ws = harness_workspace("capture-redaction-ws", &files, &client, "redaction-goldens");
    let cases = repo_root().join(REDACTION_CASES);
    build_lint_and_run(
        &ws,
        ("guests-server", "guests-client", "redaction-goldens"),
        &[cases.to_str().unwrap()],
        "redaction goldens ok: 11",
    );
}

fn text_of(files: &FileSet, path: &str) -> String {
    text(files, path).to_string()
}

#[test]
fn snapshots_of_a_server_with_captures() {
    let ir = compile_path(CONTRACT, "bookings");
    let files = server(&ir, "bookings-server", on());
    for (name, path) in [
        ("hooks", "src/bookings/bookings_server.rs"),
        ("models", "src/bookings/bookings.rs"),
        ("platform", "src/veld/platform.rs"),
        ("server", "src/veld/server.rs"),
        ("rules", "src/veld/rules/mod.rs"),
    ] {
        insta::assert_snapshot!(format!("capture_{name}"), text(&files, path));
    }
}

/// Off by default: the option adds the code, and without it the server has none of it, however
/// many rules it has: the files are what they were, byte for byte, with the option absent or
/// `false`.
#[test]
fn a_server_without_the_option_has_none_of_the_code() {
    let ir = compile_path(CONTRACT, "bookings");
    let absent = server(&ir, "bookings-server", json!({}));
    let off = server(
        &ir,
        "bookings-server",
        json!({ "capture-violations": false }),
    );
    for path in absent.paths() {
        assert_eq!(text(&absent, path), text(&off, path), "{path} differs");
        for word in [
            "capture_violations",
            "CaptureSpec",
            "capture_on",
            "capture_for",
            "facts_loaded",
            "to_json(&self) -> Value {\n        let mut m = serde_json::Map::new();\n        m.insert(\"rule\"",
        ] {
            assert!(!text(&absent, path).contains(word), "`{word}` is in {path}");
        }
    }
    let with = server(&ir, "bookings-server", on());
    let hooks = text(&with, "src/bookings/bookings_server.rs");
    for word in [
        "fn capture_violations(&self) -> bool",
        "fn capture_on(&self) -> bool",
        "fn capture_spec(&self, endpoint: usize)",
        "veld::platform::CaptureSpec { service: \"Bookings\", facts: &[\"booking\", \"discount\"] }",
        "fn audit_principal(",
    ] {
        assert!(hooks.contains(word), "`{word}` is missing:\n{hooks}");
    }
    assert!(
        !hooks.contains("fn audit<"),
        "nothing is audited, so no hook asks for the audit log"
    );
    let platform = text(&with, "src/veld/platform.rs");
    for word in [
        "pub struct Capture ",
        "pub(crate) fn capture_of(",
        "task_local!",
    ] {
        assert!(platform.contains(word), "`{word}` is missing");
    }
    let models = text(&with, "src/bookings/bookings.rs");
    assert!(models.contains("pii: true,"), "the schemas carry the marks");
    // A client never has any of it.
    let client = run(
        &ir,
        Role::Client,
        ir.services.iter().map(|s| s.id).collect(),
        vec![],
        None,
        json!({ "crate-name": "bookings-client", "capture-violations": true }),
    );
    let plain = gen_client(&ir, "bookings-client", None);
    for path in plain.paths() {
        assert_eq!(text(&plain, path), text(&client, path), "{path}");
    }
}

/// The option on a contract without rules has nothing to capture: no event exists.
#[test]
fn the_option_on_a_contract_without_an_event_changes_nothing() {
    let ir = compile_path("tests/toolchain/contract/slash/items.veld", "items");
    let plain = server(&ir, "items-server", json!({}));
    let with = server(&ir, "items-server", on());
    assert_eq!(plain.paths().count(), with.paths().count());
    for path in plain.paths() {
        assert_eq!(text(&plain, path), text(&with, path), "{path}");
    }
}

/// A capture next to the other features: the crates build and pass `clippy -D warnings`. Nothing
/// is run.
#[test]
fn the_capture_compiles_next_to_the_other_features() {
    if !cargo_or_skip() {
        return;
    }
    for (path, package, testing) in [
        (
            "tests/toolchain/contract/platform_p1/audit.veld",
            "bookings",
            false,
        ),
        (
            "tests/toolchain/contract/platform_p1/limits.veld",
            "bookings",
            false,
        ),
        (
            "tests/toolchain/contract/platform_p1/all_four.veld",
            "bookings",
            true,
        ),
        (
            "tests/toolchain/contract/platform_p2/all_four.veld",
            "bookings",
            true,
        ),
        (
            "tests/toolchain/contract/platform_p2/timed.veld",
            "bookings",
            false,
        ),
        (CONTRACT, "bookings", true),
    ] {
        let ir = compile_path(path, package);
        let files = server(
            &ir,
            "bookings-server",
            json!({ "capture-violations": true, "testing": testing }),
        );
        let ws = work_dir().join("capture-next-ws");
        let _ = std::fs::remove_dir_all(&ws);
        write_files(&ws.join("server"), &files);
        std::fs::write(
            ws.join("Cargo.toml"),
            "[workspace]\nresolver = \"2\"\nmembers = [\"server\"]\n",
        )
        .unwrap();
        let lock = repo_root().join("tests/toolchain/rust/Cargo.lock");
        if lock.exists() {
            std::fs::copy(&lock, ws.join("Cargo.lock")).unwrap();
        }
        let clippy = [
            "clippy",
            "--all-targets",
            "-p",
            "bookings-server",
            "--",
            "-D",
            "warnings",
        ];
        run_ok(&mut cargo(&ws, &clippy), path);
    }
}
