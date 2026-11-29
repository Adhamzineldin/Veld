//! Sagas in the generated Rust server (`spec/platform.md` sections 17 to 21,
//! `spec/targets/rust.md` section 20): snapshots of the generated files, what a contract without a
//! saga does not get, the option that opts in, and the toolchain tests: every case of the script
//! vectors and every saga example through the generated orchestrator, a saga over real requests
//! between generated services, and the gate of section 21 (stop after every save, resume).
//!
//! Without `cargo` the toolchain tests are skipped unless `VELD_REQUIRE_TOOLCHAINS=1`. They are
//! written to be run once, at the end.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::path::{Path, PathBuf};

use common::*;
use serde_json::json;
use veld_codegen::{DynGenerator, FileSet, GenRequest, Role};
use veld_emit_rust::Rust;
use veld_ir::Ir;

const CHECKOUT: &str = "tests/toolchain/contract/sagas/checkout.veld";
const SHOP: &str = "tests/toolchain/contract/sagas/shop.veld";
const PENDING: &str = "tests/rules/endpoints/sagas.veld.pending";
const VECTORS: &str = "tests/rules/sagas/orchestrator.json";

/// The programs build crates with the same names (`checkout-server`, `shop-server`) in one target
/// folder, and cargo gives such crates one output name: the tests take turns.
static BUILD: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn options(extra: serde_json::Value) -> serde_json::Value {
    let mut o = json!({ "crate-name": "checkout-server", "sagas": "experimental" });
    o.as_object_mut()
        .unwrap()
        .extend(extra.as_object().cloned().unwrap_or_default());
    o
}

fn checkout_ir() -> Ir {
    compile_path(CHECKOUT, "checkout")
}

fn shop_ir() -> Ir {
    compile_path(SHOP, "shop")
}

/// The server of `service`: the services its sagas call are consumed by the generator itself.
fn server(ir: &Ir, service: &str, extra: serde_json::Value) -> FileSet {
    run(
        ir,
        Role::Server,
        vec![service_id(ir, service)],
        vec![],
        None,
        options(extra),
    )
}

/// The two services a saga of `shop.veld` calls, as a server of their own.
fn steps_server(ir: &Ir) -> FileSet {
    run(
        ir,
        Role::Server,
        vec![service_id(ir, "Rooms"), service_id(ir, "Payments")],
        vec![],
        None,
        json!({ "crate-name": "steps-server" }),
    )
}

// --- what is generated -----------------------------------------------------------------------

#[test]
fn snapshots_of_the_server_of_a_saga() {
    let ir = checkout_ir();
    let files = server(&ir, "Checkout", json!({}));
    insta::assert_snapshot!(
        "sagas_server_file_list",
        files.paths().collect::<Vec<_>>().join("\n")
    );
    insta::assert_snapshot!(
        "sagas_server",
        text(&files, "src/checkout/checkout_server.rs")
    );
    insta::assert_snapshot!(
        "sagas_plans",
        text(&files, "src/checkout/checkout_sagas.rs")
    );
    insta::assert_snapshot!("sagas_runtime", text(&files, "src/veld/sagas.rs"));
    insta::assert_snapshot!(
        "sagas_runtime_config",
        text(&files, "src/runtime_config.rs")
    );
    insta::assert_snapshot!("sagas_cargo", text(&files, "Cargo.toml"));
}

#[test]
fn snapshots_of_a_saga_with_auth() {
    let ir = shop_ir();
    let files = server(&ir, "Shop", json!({ "crate-name": "shop-server" }));
    insta::assert_snapshot!("sagas_shop_server", text(&files, "src/shop/shop_server.rs"));
    insta::assert_snapshot!("sagas_shop_plans", text(&files, "src/shop/shop_sagas.rs"));
}

/// The names of the spec: the hooks require the orchestrator and the service has no method for a
/// saga; only sagas are keyed here, so no `IdempotencyStore` is asked for.
#[test]
fn the_generated_names_are_the_ones_of_the_spec() {
    let files = server(&checkout_ir(), "Checkout", json!({ "testing": true }));
    let module = text(&files, "src/checkout/checkout_server.rs");
    let plans = text(&files, "src/checkout/checkout_sagas.rs");
    for member in [
        "type SagaStore: veld::sagas::SagaStore;",
        "fn saga_store(&self) -> &Self::SagaStore;",
        "type SagaTransport: veld::client::Transport;",
        "fn saga_clients(&self) -> &crate::runtime_config::CheckoutServerClients<Self::SagaTransport>;",
        "fn on_saga_stuck<'a>(",
        "fn saga_time(&self) -> &dyn veld::sagas::SagaTime",
    ] {
        assert!(module.contains(member), "{member}");
    }
    let service = module
        .split("pub trait CheckoutService")
        .nth(1)
        .and_then(|s| s.split("\n}").next())
        .unwrap();
    assert!(
        !service.contains("fn "),
        "no method for a saga endpoint: {service}"
    );
    let hooks = module
        .split("pub trait CheckoutHooks")
        .nth(1)
        .and_then(|s| s.split("\n}").next())
        .unwrap();
    assert!(!hooks.contains("IdempotencyStore"), "{hooks}");
    for dispatch in [
        "fn saga_endpoint(&self, endpoint: usize) -> bool",
        "[0, 1, 2, 3].contains(&endpoint)",
        "fn saga_start<'a>(",
    ] {
        assert!(module.contains(dispatch), "{dispatch}");
    }
    // The key of an endpoint that is a saga is still read and checked by the core.
    assert!(
        module
            .contains("Idempotent { header: \"Idempotency-Key\", required: true, caller: false }")
    );
    // The plans, the host and `resume`.
    for word in [
        "pub static SAGAS: veld::sagas::SagaSet",
        "timeout_ms: 30000,",
        "timeout_ms: 1000,",
        "veld::sagas::SagaStepPlan { name: \"hold\", undo: true },",
        "veld::sagas::SagaStepPlan { name: \"confirm\", undo: false },",
        "pub struct CheckoutSagas<'h, H>(pub &'h H);",
        "pub async fn resume_checkout_sagas<H: CheckoutHooks>(hooks: &H, options: &veld::sagas::ResumeOptions)",
        // The arguments of a call are built by a function of their own, before anything is sent
        // (`spec/platform.md` 18.1 item 13), and the host builds them for the orchestrator to check.
        "fn saga3_step1_call_build(saga_state: &veld::sagas::SagaState, saga_key: &str) -> Result<crate::clients::payments::checkout::payments_client::ChargeRequest, veld::Error>",
        "let saga_request = saga3_step1_call_build(saga_state, saga_key)?;",
        "fn build(&self, plan: usize, step: usize, undo: bool, state: &veld::sagas::SagaState, key: &str) -> Result<(), veld::Error>",
        "(3, 1, true) => saga3_step1_undo_build(state, key).map(|_request| ()),",
        "\"idempotency_key\"",
    ] {
        assert!(plans.contains(word), "{word}");
    }
    // Every service a saga calls has a client, the saga's own package included.
    for path in [
        "src/veld/sagas.rs",
        "src/clients/rooms/mod.rs",
        "src/clients/payments/mod.rs",
        "src/clients/bookings/mod.rs",
        "src/runtime_config.rs",
    ] {
        assert!(files.get(path).is_some(), "{path}");
    }
    // The test handler does not serve a saga endpoint: it is not in its routes.
    let test = text(&files, "src/checkout/checkout_test_server.rs");
    assert!(
        test.contains("fn routed(&self, endpoint: usize) -> bool"),
        "{test}"
    );
    assert!(
        test.contains("!self.inner.saga_endpoint(endpoint)"),
        "{test}"
    );
    // A passed declared error is answered with the status the step answered (vector case 29), which
    // the pipeline would otherwise replace with the status of the saga's own declaration of it.
    assert!(text(&files, "src/veld/server.rs").contains("with_status(resp, answer.status)"));
    assert!(text(&files, "Cargo.toml").contains("features = [\"time\", \"rt\"]"));
    assert!(text(&files, "src/checkout/mod.rs").contains("pub mod checkout_sagas;"));
}

/// A contract without a saga gets no saga code: no runtime file, no module, none of its words in
/// the server core, and a service that has `@idempotent` endpoints keeps its store hook.
#[test]
fn a_contract_without_a_saga_gets_no_saga_code() {
    let ir = standard_ir();
    let files = gen_server(&ir, "Orders", &["Iam"], "orders-server");
    assert!(files.get("src/veld/sagas.rs").is_none());
    assert!(files.paths().all(|p| !p.ends_with("_sagas.rs")));
    for path in ["src/veld/server.rs", "src/veld/mod.rs", "src/lib.rs"] {
        assert!(
            !text(&files, path).to_lowercase().contains("saga"),
            "a saga word in {path}"
        );
    }
    let idem = compile_path("tests/rules/endpoints/idempotency.veld.pending", "bookings");
    let bookings = run(
        &idem,
        Role::Server,
        vec![service_id(&idem, "Bookings")],
        vec![],
        None,
        json!({ "crate-name": "bookings-server" }),
    );
    assert!(bookings.get("src/veld/sagas.rs").is_none());
    assert!(
        !text(&bookings, "src/veld/server.rs")
            .to_lowercase()
            .contains("saga")
    );
    let module = text(&bookings, "src/bookings/bookings_server.rs");
    assert!(module.contains("type IdempotencyStore: veld::idempotency::IdempotencyStore;"));
    assert!(!module.to_lowercase().contains("saga"));
}

/// A saga with auth has its keys scoped to the caller: the caller hook, no store.
#[test]
fn a_saga_with_auth_asks_for_the_caller_and_no_store() {
    let files = server(&shop_ir(), "Shop", json!({ "crate-name": "shop-server" }));
    let module = text(&files, "src/shop/shop_server.rs");
    let hooks = module
        .split("pub trait ShopHooks")
        .nth(1)
        .and_then(|s| s.split("\n}").next())
        .unwrap();
    assert!(hooks.contains("fn idempotency_caller(&self, principal: &veld::server::Principal"));
    assert!(!hooks.contains("IdempotencyStore"), "{hooks}");
    assert!(module.contains("fn idem_caller(&self, ctx: &veld::server::RequestContext) -> String"));
    assert!(!module.contains("fn idem_begin"));
    assert!(
        module.contains("Idempotent { header: \"Idempotency-Key\", required: true, caller: true }")
    );
}

#[test]
fn a_server_needs_the_option_and_the_message_names_it() {
    let ir = checkout_ir();
    let req = GenRequest {
        ir: &ir,
        role: Role::Server,
        services: vec![service_id(&ir, "Checkout")],
        consumes: vec![],
        framework: None,
    };
    let plain = veld_codegen::with_target_name(&json!({}), "checkout-server");
    let err = Rust.generate_dyn(&req, &plain).unwrap_err();
    assert_eq!(err.len(), 1, "{err:?}");
    assert_eq!(err[0].code, "E0801");
    assert!(err[0].message.contains("sagas = \"experimental\""));
    // A value that is not `experimental` is an option error.
    let other = veld_codegen::with_target_name(&json!({ "sagas": "stable" }), "checkout-server");
    let err = Rust.generate_dyn(&req, &other).unwrap_err();
    assert_eq!(err[0].code, "E0802");
    // A server that only calls a service with a saga needs nothing: its client is a `post`.
    let consumer = GenRequest {
        ir: &ir,
        role: Role::Server,
        services: vec![service_id(&ir, "Rooms")],
        consumes: vec![service_id(&ir, "Checkout")],
        framework: None,
    };
    Rust.generate_dyn(&consumer, &plain).unwrap();
}

/// Makes the first expression of an argument a `duration`: no parameter or field of a contract has
/// that type, so the IR of a contract cannot hold one (the compiler refuses it with `E1201`), but
/// the generator must still refuse it rather than emit a value it cannot send.
fn make_a_duration(value: &mut veld_ir::SagaValue) -> bool {
    match value {
        veld_ir::SagaValue::Expr(e) => {
            e.t = veld_ir::ExprType::Duration;
            true
        }
        veld_ir::SagaValue::Object { object } => {
            object.iter_mut().any(|f| make_a_duration(&mut f.value))
        }
    }
}

/// An argument that is a `duration` is `E0801`, never emitted (`spec/platform.md` 18.1 item 13).
#[test]
fn a_duration_argument_is_e0801() {
    let mut ir = checkout_ir();
    let poisoned = ir
        .services
        .iter_mut()
        .flat_map(|s| s.endpoints.iter_mut())
        .filter_map(|e| e.saga.as_mut())
        .flat_map(|saga| saga.steps.iter_mut())
        .flat_map(|step| step.call.args.iter_mut())
        .any(|a| make_a_duration(&mut a.value));
    assert!(poisoned);
    let req = GenRequest {
        ir: &ir,
        role: Role::Server,
        services: vec![service_id(&ir, "Checkout")],
        consumes: vec![],
        framework: None,
    };
    let options =
        veld_codegen::with_target_name(&json!({ "sagas": "experimental" }), "checkout-server");
    let err = Rust.generate_dyn(&req, &options).unwrap_err();
    assert!(
        err.iter()
            .any(|d| d.code == "E0801" && d.message.contains("duration")),
        "{err:?}"
    );
}

/// What generating `shop.veld` with a tenant-scoped answer says.
fn tenant_attempt() -> String {
    let text = std::fs::read_to_string(repo_root().join(SHOP))
        .unwrap()
        .replace(
            "model Booking { id: string }",
            "model User { id: string, tenantId?: uuid @tenant }\nprincipal User\nmodel Booking { id: string, tenantId: uuid @tenant }",
        )
        .replace("service Payments at", "@auth(bearer)\nservice Payments at");
    let ir = compile_text(&text, "shop");
    let req = GenRequest {
        ir: &ir,
        role: Role::Server,
        services: vec![service_id(&ir, "Shop")],
        consumes: vec![],
        framework: None,
    };
    let options =
        veld_codegen::with_target_name(&json!({ "sagas": "experimental" }), "shop-server");
    format!("{:?}", Rust.generate_dyn(&req, &options).map(|f| f.len()))
}

/// A saga in a server that enforces tenancy is `E0801`: its answer is not checked for the tenant.
#[test]
fn a_saga_in_a_tenant_scoped_server_is_refused() {
    let said = tenant_attempt();
    assert!(said.contains("E0801") && said.contains("tenancy"), "{said}");
}

#[test]
fn the_client_of_a_saga_service_is_an_ordinary_post_with_a_required_key() {
    let client = gen_client(&shop_ir(), "shop-client", None);
    let module = text(&client, "src/shop/shop_client.rs");
    assert!(module.contains("pub idempotency_key: String,"));
    assert!(module.contains("pub async fn book(&self, request: BookRequest)"));
    assert!(client.get("src/veld/sagas.rs").is_none());
    assert!(
        !text(&client, "src/veld/client.rs")
            .to_lowercase()
            .contains("saga")
    );
}

/// The generated files are the same on every run.
#[test]
fn the_output_is_deterministic() {
    let ir = shop_ir();
    let a = server(&ir, "Shop", json!({ "crate-name": "shop-server" }));
    let b = server(&ir, "Shop", json!({ "crate-name": "shop-server" }));
    let list = |f: &FileSet| {
        f.iter()
            .map(|(p, c)| (p.to_string(), c.to_vec()))
            .collect::<Vec<_>>()
    };
    assert_eq!(list(&a), list(&b));
}

// --- the toolchain -----------------------------------------------------------------------------

/// A workspace of the generated crates (directory name and files) and a harness crate.
fn saga_workspace(name: &str, members: &[(&str, &FileSet)], harness: &str) -> PathBuf {
    let ws = work_dir().join(name);
    let _ = std::fs::remove_dir_all(&ws);
    std::fs::create_dir_all(&ws).unwrap();
    let mut names: Vec<String> = Vec::new();
    for (dir, files) in members {
        write_files(&ws.join(dir), files);
        names.push(format!("\"{dir}\""));
    }
    copy_dir(
        &repo_root().join("tests/toolchain/rust").join(harness),
        &ws.join(harness),
    );
    names.push(format!("\"{harness}\""));
    std::fs::write(
        ws.join("Cargo.toml"),
        format!(
            "[workspace]\nresolver = \"2\"\nmembers = [{}]\n",
            names.join(", ")
        ),
    )
    .unwrap();
    let lock = repo_root().join("tests/toolchain/rust/Cargo.lock");
    if lock.exists() {
        std::fs::copy(&lock, ws.join("Cargo.lock")).unwrap();
    }
    ws
}

/// Builds the workspace, runs clippy on the generated crates and runs `bin` of the harness with
/// `args`, which must print `ok_line`.
fn build_lint_and_run(
    ws: &Path,
    generated: &[&str],
    harness: (&str, &str),
    args: &[&str],
    ok_line: &str,
) {
    run_ok(
        &mut cargo(ws, &["build", "--workspace", "--bins"]),
        "cargo build",
    );
    let mut clippy = vec!["clippy", "--all-targets"];
    for krate in generated {
        clippy.extend(["-p", krate]);
    }
    clippy.extend(["--", "-D", "warnings"]);
    run_ok(&mut cargo(ws, &clippy), "cargo clippy");
    let mut command = vec!["run", "-q", "-p", harness.0, "--bin", harness.1, "--"];
    command.extend_from_slice(args);
    let out = run_ok(&mut cargo(ws, &command), "the harness");
    assert!(out.contains(ok_line), "{out}");
}

/// Every one of the 29 script cases of `tests/rules/sagas/orchestrator.json` through the generated
/// orchestrator: the calls in order with their keys, arguments and virtual times, every saved
/// status, the final state, the answer, the hook and the restarts. The generated clients are real;
/// the transport under them answers by the script.
#[test]
fn the_script_vectors_hold_through_the_generated_orchestrator() {
    if !cargo_or_skip() {
        return;
    }
    let _build = BUILD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let ir = checkout_ir();
    let files = server(&ir, "Checkout", json!({}));
    let ws = saga_workspace(
        "sagas-vectors-ws",
        &[("server", &files)],
        "sagas-world-harness",
    );
    build_lint_and_run(
        &ws,
        &["checkout-server"],
        ("sagas-world-harness", "sagas-world-harness"),
        &["vectors", repo_root().join(VECTORS).to_str().unwrap()],
        "sagas vectors: 29 cases",
    );
}

/// The 14 saga examples of the pending contract, as scripts: `veld_rules::saga_example_case` builds
/// the script an example stands for and what the reference orchestrator did with it, and the
/// generated orchestrator must do the same (`veld test --live` skips saga examples).
#[test]
fn the_saga_examples_hold_through_the_generated_orchestrator() {
    if !cargo_or_skip() {
        return;
    }
    let _build = BUILD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let ir = compile_path(PENDING, "checkout");
    let cases: Vec<serde_json::Value> = ir
        .examples
        .iter()
        .map(|ex| veld_rules::saga_example_case(&ir, ex).unwrap().unwrap())
        .collect();
    assert_eq!(cases.len(), 14);
    let files = server(&ir, "Checkout", json!({}));
    let ws = saga_workspace(
        "sagas-examples-ws",
        &[("server", &files)],
        "sagas-world-harness",
    );
    let file = ws.join("examples.json");
    std::fs::write(&file, serde_json::to_string_pretty(&cases).unwrap()).unwrap();
    build_lint_and_run(
        &ws,
        &["checkout-server"],
        ("sagas-world-harness", "sagas-world-harness"),
        &["examples", file.to_str().unwrap()],
        "sagas examples: 14 cases",
    );
}

/// The test handler (`testing = true`) of a server with sagas does not serve a saga endpoint: a
/// request for one is no route, where it was answered `500 Internal` (`spec/platform.md` 18.1
/// item 13). The generated server, with the test handler, is also linted.
#[test]
fn the_test_handler_does_not_serve_a_saga_endpoint() {
    if !cargo_or_skip() {
        return;
    }
    let _build = BUILD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let files = server(&checkout_ir(), "Checkout", json!({ "testing": true }));
    let ws = saga_workspace(
        "sagas-test-handler-ws",
        &[("server", &files)],
        "sagas-testing-harness",
    );
    build_lint_and_run(
        &ws,
        &["checkout-server"],
        ("sagas-testing-harness", "sagas-testing-harness"),
        &[],
        "sagas test handler ok",
    );
}

fn shop_workspace(name: &str) -> PathBuf {
    let ir = shop_ir();
    let shop = server(&ir, "Shop", json!({ "crate-name": "shop-server" }));
    let steps = steps_server(&ir);
    let client = gen_client(&ir, "shop-client", None);
    saga_workspace(
        name,
        &[("server", &shop), ("steps", &steps), ("client", &client)],
        "sagas-http-harness",
    )
}

/// A saga over real requests: it completes, fails at each step and is compensated, a compensation
/// that is refused ends `stuck`, the key replays and conflicts, a request that is dropped leaves
/// its saga running, and the step services see the keys of section 18.1 and the credentials of the
/// orchestrator.
#[test]
fn a_saga_over_http() {
    if !cargo_or_skip() {
        return;
    }
    let _build = BUILD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let ws = shop_workspace("sagas-http-ws");
    build_lint_and_run(
        &ws,
        &["shop-server", "steps-server", "shop-client"],
        ("sagas-http-harness", "sagas-http-harness"),
        &[],
        "sagas http ok",
    );
}

/// The gate of section 21: stopped after every save and resumed, for a saga that completes and for
/// one that fails at each step; a compensation that keeps failing ends `stuck` and calls the hook
/// (`a_saga_over_http`); two resumers on one store do not double an effect.
#[test]
fn the_gate_of_section_21_stop_after_every_save_and_resume() {
    if !cargo_or_skip() {
        return;
    }
    let _build = BUILD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let ws = shop_workspace("sagas-gate-ws");
    build_lint_and_run(
        &ws,
        &["shop-server", "steps-server", "shop-client"],
        ("sagas-http-harness", "sagas-gate"),
        &[],
        "sagas gate ok",
    );
}
