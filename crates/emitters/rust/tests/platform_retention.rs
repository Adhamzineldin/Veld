//! Retention in the generated Rust server (`spec/platform.md` section 23, `spec/targets/rust.md`
//! section 19.4): `RETENTION_PLAN` against `Ir::retention_plan`, and the runner with recording jobs.
//!
//! Without `cargo` the toolchain tests are skipped unless `VELD_REQUIRE_TOOLCHAINS=1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use serde_json::{Value, json};
use veld_codegen::{DynGenerator, FileSet, GenRequest, Role};
use veld_emit_rust::Rust;
use veld_ir::Ir;

const CONTRACT: &str = "tests/toolchain/contract/platform_p4/retention.veld";

/// The server of the contract, named `api` (the runner is `run_api_retention`).
fn server(ir: &Ir) -> FileSet {
    run(
        ir,
        Role::Server,
        ir.services.iter().map(|s| s.id).collect(),
        vec![],
        None,
        json!({ "crate-name": "api" }),
    )
}

/// The plan, the recording jobs, the `before` of each entry for a fixed `now`, the order, the system
/// clock by default, an entry that fails between two that do not; the plan the program writes is
/// compared with `Ir::retention_plan` field by field.
#[test]
fn the_runner_asks_for_what_is_due_and_the_plan_is_the_one_of_the_ir() {
    if !cargo_or_skip() {
        return;
    }
    let ir = compile_path(CONTRACT, "hotel");
    let files = server(&ir);
    let client = gen_client(&ir, "api-client", None);
    let ws = harness_workspace("retention-ws", &files, &client, "retention-harness");
    let plan_file = ws.join("plan.json");
    build_lint_and_run(
        &ws,
        ("api", "api-client", "retention-harness"),
        &[plan_file.to_str().unwrap()],
        "retention ok",
    );
    let written: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(&plan_file).unwrap()).unwrap();
    let services: Vec<_> = ir.services.iter().map(|s| s.id).collect();
    let plan = ir.retention_plan(&services);
    assert_eq!(written.len(), plan.len(), "{written:?}");
    for (entry, expected) in written.iter().zip(&plan) {
        assert_eq!(entry["model"], expected.model);
        assert_eq!(entry["afterMs"], expected.after_ms);
        assert_eq!(entry["since"], expected.since);
        assert_eq!(entry["then"], expected.then.word());
        assert_eq!(entry["fields"], json!(expected.fields));
    }
}

#[test]
fn snapshots_of_a_server_with_retention() {
    let ir = compile_path(CONTRACT, "hotel");
    let files = server(&ir);
    insta::assert_snapshot!("retention_server", text(&files, "src/retention.rs"));
    insta::assert_snapshot!("retention_lib", text(&files, "src/lib.rs"));
}

#[test]
fn the_names_come_from_the_target_and_the_plan_from_the_ir() {
    let ir = compile_path(CONTRACT, "hotel");
    let files = server(&ir);
    let file = text(&files, "src/retention.rs");
    for line in [
        "pub static RETENTION_PLAN: [RetentionEntry; 3] = [",
        "pub trait RetentionJobs: Send + Sync",
        "pub async fn run_api_retention<J: RetentionJobs>(jobs: &J, options: RetentionOptions)",
        "after_ms: 2592000000,",
        "after_ms: 31536000000,",
        "after_ms: 7776000000,",
        "fields: &[\"name\", \"phone\"]",
    ] {
        assert!(file.contains(line), "`{line}` is missing from retention.rs");
    }
    assert!(
        !file.contains("Kept"),
        "a model without `@retain` is not in the plan"
    );
    assert!(text(&files, "src/lib.rs").contains("pub mod retention;"));
    // A client has none of it.
    let client = gen_client(&ir, "api-client", None);
    assert!(!client.contains("src/retention.rs"));
    for (path, bytes) in client.iter() {
        let body = String::from_utf8_lossy(bytes);
        assert!(
            !body.contains("RETENTION_PLAN") && !body.contains("RetentionJobs"),
            "{path}"
        );
    }
}

/// A contract without `@retain` has no file for it, in the server and in the library file.
#[test]
fn a_server_without_retained_models_has_none_of_it() {
    let ir = compile_path("tests/rules/endpoints/policies.veld", "bookings");
    let files = run(
        &ir,
        Role::Server,
        vec![service_id(&ir, "Bookings")],
        vec![],
        None,
        json!({ "crate-name": "api" }),
    );
    assert!(!files.contains("src/retention.rs"));
    for (path, bytes) in files.iter() {
        let body = String::from_utf8_lossy(bytes);
        assert!(
            !body.contains("RETENTION_PLAN") && !body.contains("pub mod retention;"),
            "{path}"
        );
    }
}

/// A target that has no name cannot name `run_<target>_retention`: `E0802`.
#[test]
fn a_target_without_a_name_is_refused() {
    let ir = compile_path(CONTRACT, "hotel");
    let req = GenRequest {
        ir: &ir,
        role: Role::Server,
        services: ir.services.iter().map(|s| s.id).collect(),
        consumes: vec![],
        framework: None,
    };
    let diags = Rust
        .generate_dyn(&req, &json!({ "crate-name": "api" }))
        .expect_err("the name of the target is unknown");
    assert!(diags.iter().any(|d| d.code == "E0802"), "{diags:?}");
}

/// Retention next to the other features compiles: the test handler and captures.
#[test]
fn retention_compiles_next_to_the_other_features() {
    if !cargo_or_skip() {
        return;
    }
    let ir = compile_path(CONTRACT, "hotel");
    let files = run(
        &ir,
        Role::Server,
        ir.services.iter().map(|s| s.id).collect(),
        vec![],
        None,
        json!({ "crate-name": "api", "testing": true, "capture-violations": true }),
    );
    let ws = work_dir().join("retention-next-ws");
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
    run_ok(
        &mut cargo(
            &ws,
            &[
                "clippy",
                "--all-targets",
                "-p",
                "api",
                "--",
                "-D",
                "warnings",
            ],
        ),
        "retention next to the other features",
    );
}
