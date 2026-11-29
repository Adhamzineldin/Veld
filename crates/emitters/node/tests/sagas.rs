//! Sagas in the generated Node server (`spec/platform.md` sections 17 to 21,
//! `spec/targets/typescript.md` section 5m): snapshots of the generated files, what a contract
//! without a saga does not get, the option that opts in, and the toolchain tests: every case of the
//! script vectors and every saga example through the generated orchestrator, a saga over real
//! requests between generated services, and the gate of section 21 (stop after every save, resume).
//!
//! The toolchain tests need `node` and `tests/toolchain/ts/node_modules`; without them they are
//! skipped unless `VELD_REQUIRE_TOOLCHAINS=1`. They are written to be run once, at the end.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::path::Path;
use std::process::Command;

use common::toolchain::*;
use common::*;
use serde_json::json;
use veld_codegen::{DynGenerator, GenRequest, Role};
use veld_emit_node::Node;
use veld_ir::Ir;
use veld_project::output::{WriteOptions, write};

const CHECKOUT: &str = "tests/toolchain/contract/sagas/checkout.veld";
const SHOP: &str = "tests/toolchain/contract/sagas/shop.veld";
const WIRE: &str = "tests/toolchain/contract/sagas/wire.veld";
const PENDING: &str = "tests/rules/endpoints/sagas.veld.pending";
const VECTORS: &str = "tests/rules/sagas/orchestrator.json";

fn sagas() -> serde_json::Value {
    json!({ "sagas": "experimental" })
}

/// The pending example contract as the TypeScript generators compile it: the models of the bodies
/// are not called like the request types of the endpoints.
fn pending_ir() -> Ir {
    let text = std::fs::read_to_string(repo_root().join(PENDING))
        .unwrap()
        .replace("HoldRequest", "HoldBody")
        .replace("ChargeRequest", "ChargeBody");
    compile_text(text)
}

// --- what is generated -----------------------------------------------------------------------

#[test]
fn snapshots_of_the_server_of_a_saga() {
    let ir = compile_path(CHECKOUT);
    let server = gen_server_with(&ir, "Checkout", &[], &sagas());
    insta::assert_snapshot!(
        "sagas_server_file_list",
        server.paths().collect::<Vec<_>>().join("\n")
    );
    insta::assert_snapshot!("sagas_server", text(&server, "server/checkout.ts"));
    insta::assert_snapshot!("sagas_plans", text(&server, "server/checkout-sagas.ts"));
    insta::assert_snapshot!("sagas_runtime_config", text(&server, "runtime.ts"));
}

#[test]
fn snapshots_of_a_saga_with_auth() {
    let ir = compile_path(SHOP);
    let server = gen_server_with(&ir, "Shop", &[], &sagas());
    insta::assert_snapshot!("sagas_shop_server", text(&server, "server/shop.ts"));
    insta::assert_snapshot!("sagas_shop_plans", text(&server, "server/shop-sagas.ts"));
}

#[test]
fn the_generated_names_are_the_ones_of_the_spec() {
    let ir = compile_path(CHECKOUT);
    let server = gen_server_with(
        &ir,
        "Checkout",
        &[],
        &json!({ "sagas": "experimental", "testing": true }),
    );
    let module = text(&server, "server/checkout.ts");
    let plans = text(&server, "server/checkout-sagas.ts");
    // The hooks require the orchestrator, and the service has no method for a saga.
    assert!(module.contains("sagas: CheckoutSagaHooks;"));
    let interface = module
        .split("export interface CheckoutService")
        .nth(1)
        .and_then(|s| s.split("\n}").next())
        .unwrap();
    assert!(!interface.contains("checkout("), "{interface}");
    assert!(!interface.contains("review(") && !interface.contains("quick("));
    assert!(!interface.contains("split("));
    // No `IdempotencyStore` is asked for: only sagas are keyed here.
    let hooks = module
        .split("export interface CheckoutHooks")
        .nth(1)
        .and_then(|s| s.split("\n}").next())
        .unwrap();
    // The doc comment of `sagas` says that a saga does not use `idempotency.store`: no member.
    assert!(
        !hooks.contains("idempotency?:") && !hooks.contains("idempotency:"),
        "{hooks}"
    );
    assert!(module.contains("unusedIdempotencyStore"));
    assert!(module.contains("saga: sagaEndpoint(checkoutPlan),"));
    // Every service a saga calls has a client, the saga's own package included.
    assert!(plans.contains(
        "export type CheckoutSagaClients = Pick<Clients, 'bookings' | 'payments' | 'rooms'>;"
    ));
    assert!(plans.contains("export function resumeCheckoutSagas(hooks: CheckoutHooks, options?: SagaOptions): Promise<SagaResumeReport>"));
    assert!(plans.contains("export const checkoutPlan: SagaPlan"));
    assert!(plans.contains("idempotencyKey: key"));
    assert!(plans.contains("passes: [PaymentDeclined.sig, RoomFull.sig],"));
    assert!(plans.contains("timeoutMs: 30000,"));
    for path in [
        "runtime/sagas.ts",
        "clients/rooms/index.ts",
        "clients/payments/index.ts",
        "clients/bookings/index.ts",
    ] {
        assert!(server.get(path).is_some(), "{path}");
    }
    // The test handler does not serve a saga endpoint.
    let handler = text(&server, "server/checkout-test-handler.ts");
    assert!(handler.contains(".filter((ep) => ep.saga === undefined)"));
    assert!(handler.contains("'sagas'"));
    assert!(text(&server, "index.ts").contains("export * as veldSagas from './runtime/sagas';"));
}

#[test]
fn a_contract_without_a_saga_gets_no_saga_code() {
    let ir = standard_ir();
    let server = gen_server_with(&ir, "Orders", &["Iam"], &json!({}));
    assert!(server.get("runtime/sagas.ts").is_none());
    assert!(server.paths().all(|p| !p.ends_with("-sagas.ts")));
    let runtime = text(&server, "runtime/veld.ts");
    for word in ["sagaSupport", "SagaEndpoint", "SagaHooks", "hooks.sagas"] {
        assert!(!runtime.contains(word), "`{word}` leaked into the runtime");
    }
    assert!(!text(&server, "index.ts").contains("veldSagas"));
    // An `@idempotent` contract has no saga code either, and keeps its store hook.
    let idem = compile_path("tests/toolchain/contract/version_idempotency/shelves.veld");
    let shelves = gen_server_with(&idem, "Shelves", &[], &json!({}));
    assert!(shelves.get("runtime/sagas.ts").is_none());
    assert!(!text(&shelves, "runtime/veld.ts").contains("sagaSupport"));
    assert!(
        text(&shelves, "server/shelves.ts")
            .contains("idempotency: { store: veld.IdempotencyStore };")
    );
}

#[test]
fn a_server_needs_the_option_and_the_message_names_it() {
    let ir = compile_path(CHECKOUT);
    let req = GenRequest {
        ir: &ir,
        role: Role::Server,
        services: vec![service_id(&ir, "Checkout")],
        consumes: vec![],
        framework: None,
    };
    let err = Node
        .generate_dyn(&req, &named(Role::Server, &json!({})))
        .unwrap_err();
    assert_eq!(err.len(), 1, "{err:?}");
    assert_eq!(err[0].code, "E0801");
    assert!(err[0].message.contains("sagas = \"experimental\""));
    // A value that is not `experimental` is an option error.
    let err = Node
        .generate_dyn(&req, &named(Role::Server, &json!({ "sagas": "stable" })))
        .unwrap_err();
    assert_eq!(err[0].code, "E0802");
    // A server that only calls a service with a saga needs nothing: its client is a `post`.
    let consumer = compile_path(CHECKOUT);
    let ok = GenRequest {
        ir: &consumer,
        role: Role::Server,
        services: vec![service_id(&consumer, "Rooms")],
        consumes: vec![service_id(&consumer, "Checkout")],
        framework: None,
    };
    Node.generate_dyn(&ok, &named(Role::Server, &json!({})))
        .unwrap();
}

/// Makes the first expression of an argument a `duration`: no parameter or field of a contract has
/// that type, so the IR of a contract cannot hold one (the compiler refuses it with `E1201`), but
/// the generator must still refuse it rather than emit the raw value.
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

/// An argument that is a `duration` is `E0801`, never emitted raw (`spec/platform.md` 18.1 item 13).
#[test]
fn a_duration_argument_is_e0801() {
    let mut ir = compile_path(CHECKOUT);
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
    let err = Node
        .generate_dyn(&req, &named(Role::Server, &sagas()))
        .unwrap_err();
    assert!(
        err.iter()
            .any(|d| d.code == "E0801" && d.message.contains("duration")),
        "{err:?}"
    );
}

#[test]
fn the_client_of_a_saga_service_is_an_ordinary_post_with_a_required_key() {
    let ir = compile_path(SHOP);
    let client = gen_client(&ir);
    let module = text(&client, "bookings/client.ts");
    assert!(module.contains("idempotencyKey: string;"));
    assert!(module.contains("book(req: BookRequest"));
    assert!(client.get("runtime/sagas.ts").is_none());
    assert!(!text(&client, "runtime/veld.ts").contains("sagaSupport"));
}

// --- the toolchain -----------------------------------------------------------------------------

fn node(work: &Path, script: &str, env: &[(&str, &Path)]) {
    let mut cmd = Command::new("node");
    cmd.arg(format!("out/{script}")).current_dir(work);
    for (key, value) in env {
        cmd.env(key, value);
    }
    run(&mut cmd, &format!("node {script}"));
}

/// Generates the server of `service` (with the test handler and the option) and the client, and
/// the two step services into `steps` when asked, and compiles it all with the drivers.
fn build_saga(
    work: &Path,
    tsc: &Path,
    ir: &Ir,
    service: &str,
    drivers: &[&str],
    (edition, steps): (&str, bool),
) {
    if steps {
        let files = gen_servers_with(ir, &["Rooms", "Payments"], &[], &typescript_option(edition));
        write(&work.join("steps"), &files, &WriteOptions::default()).unwrap();
    }
    build_services(work, tsc, ir, &[service], drivers, edition, &sagas());
}

fn vectors_case(edition: &str, prefix: &str) {
    let Some(tsc) = tsc_path() else { return };
    let ir = pending_ir();
    let guard = scratch(prefix);
    let work = guard.path();
    build_saga(
        work,
        &tsc,
        &ir,
        "Checkout",
        &["sagas_world.ts", "sagas_vectors.ts"],
        (edition, false),
    );
    node(
        work,
        "sagas_vectors.js",
        &[("VELD_SAGA_CASES", &repo_root().join(VECTORS))],
    );
}

/// Every one of the 29 script cases of `tests/rules/sagas/orchestrator.json` through the generated
/// orchestrator: the calls in order with their keys, arguments and virtual times, every saved
/// status, the final state, the answer, the hook and the restarts.
#[test]
fn the_script_vectors_hold_through_the_generated_orchestrator_es2020() {
    vectors_case("es2020", "sagas-vectors-2020-");
}

#[test]
fn the_script_vectors_hold_through_the_generated_orchestrator_es2022() {
    vectors_case("es2022", "sagas-vectors-2022-");
}

/// The 14 saga examples of the pending contract, as scripts: `veld_rules::saga_example_case` builds
/// the script an example stands for and what the reference orchestrator did with it, and the
/// generated orchestrator must do the same (`veld test --live` skips saga examples).
#[test]
fn the_saga_examples_hold_through_the_generated_orchestrator() {
    let Some(tsc) = tsc_path() else { return };
    let ir = pending_ir();
    let cases: Vec<serde_json::Value> = ir
        .examples
        .iter()
        .map(|ex| veld_rules::saga_example_case(&ir, ex).unwrap().unwrap())
        .collect();
    assert_eq!(cases.len(), 14);
    let guard = scratch("sagas-examples-");
    let work = guard.path();
    let file = work.join("examples.json");
    std::fs::write(&file, serde_json::to_string_pretty(&cases).unwrap()).unwrap();
    build_saga(
        work,
        &tsc,
        &ir,
        "Checkout",
        &["sagas_world.ts", "sagas_examples.ts"],
        ("es2020", false),
    );
    node(work, "sagas_examples.js", &[("VELD_SAGA_CASES", &file)]);
}

fn http_case(edition: &str, prefix: &str) {
    let Some(tsc) = tsc_path() else { return };
    let ir = compile_path(SHOP);
    let guard = scratch(prefix);
    let work = guard.path();
    build_saga(
        work,
        &tsc,
        &ir,
        "Shop",
        &["sagas_steps.ts", "sagas_http.ts"],
        (edition, true),
    );
    node(work, "sagas_http.js", &[]);
}

/// A saga over real requests: it completes, fails at each step and is compensated, a compensation
/// that is refused ends `stuck`, the key replays and conflicts, and the step services see the keys
/// of section 18.1 and the credentials of the orchestrator.
#[test]
fn a_saga_over_http_es2020() {
    http_case("es2020", "sagas-http-2020-");
}

#[test]
fn a_saga_over_http_es2022() {
    http_case("es2022", "sagas-http-2022-");
}

/// The gate of section 21: stopped after every save and resumed, for a saga that completes and for
/// one that fails at each step; two resumers on one store do not double an effect.
#[test]
fn the_gate_of_section_21_stop_after_every_save_and_resume() {
    let Some(tsc) = tsc_path() else { return };
    let ir = compile_path(SHOP);
    let guard = scratch("sagas-resume-");
    let work = guard.path();
    build_saga(
        work,
        &tsc,
        &ir,
        "Shop",
        &["sagas_steps.ts", "sagas_resume.ts"],
        ("es2020", true),
    );
    node(work, "sagas_resume.js", &[]);
}

/// The state keeps the value of a step in wire form and the orchestrator decodes it when a later
/// call reads it (`spec/platform.md` 18.1 item 13): a model with `@wire` names, with fake clients.
#[test]
fn the_state_keeps_step_values_in_wire_form() {
    let Some(tsc) = tsc_path() else { return };
    let ir = compile_path(WIRE);
    let guard = scratch("sagas-wire-");
    let work = guard.path();
    build_saga(
        work,
        &tsc,
        &ir,
        "Wire",
        &["sagas_wire.ts"],
        ("es2020", false),
    );
    node(work, "sagas_wire.js", &[]);
}

/// The generated files are the same on every run.
#[test]
fn the_output_is_deterministic() {
    let ir = compile_path(SHOP);
    let a = gen_server_with(&ir, "Shop", &[], &sagas());
    let b = gen_server_with(&ir, "Shop", &[], &sagas());
    let list = |f: &veld_codegen::FileSet| {
        f.iter()
            .map(|(p, c)| (p.to_string(), c.to_vec()))
            .collect::<Vec<_>>()
    };
    assert_eq!(list(&a), list(&b));
}
