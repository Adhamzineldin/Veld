//! Sagas in the generated Java server (`spec/platform.md` sections 17 to 21,
//! `spec/targets/java.md` section 19): snapshots of the generated files, what a contract without a
//! saga does not get, the option that opts in, that everything compiles with every warning on, and
//! the toolchain tests: every case of the script vectors and every saga example through the generated
//! orchestrator, a saga over real requests between generated services, and the gate of section 21
//! (stop after every save, resume).
//!
//! The toolchain tests need `javac` and `java`; without them they are skipped unless
//! `VELD_REQUIRE_TOOLCHAINS=1`. They are written to be run once, at the end.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::live::*;
use common::*;
use serde_json::json;
use veld_codegen::{DynGenerator, FileSet, GenRequest, Role};
use veld_emit_java::Java;
use veld_ir::Ir;

const CHECKOUT: &str = "tests/toolchain/contract/sagas/checkout.veld";
const SHOP: &str = "tests/toolchain/contract/sagas/shop.veld";
const PENDING: &str = "tests/rules/endpoints/sagas.veld.pending";
const VECTORS: &str = "tests/rules/sagas/orchestrator.json";
const DRIVERS: &str = "tests/toolchain/java/sagas";

/// A saga with computed arguments, an enum read from a parameter and models built from literals:
/// the three ways an argument is not a plain path.
const COMPUTED: &str = r#"model Order { roomId: string, amount: int, label: string }
model Charge { id: string }
model Body { amount: int, note: string }
model Wrapper { inner: Body, tags: string[] }
enum Kind { card, cash }
model Pay { kind: Kind, amount: long }

service Payments at "/payments" {
  @idempotent
  post "/charge" charge(body: Body) -> Charge
  @idempotent
  post "/pay" pay(body: Pay) -> Charge
  @idempotent
  post "/wrap" wrap(body: Wrapper) -> Charge
  @idempotent
  post "/refund/{id}" refund(id: string) -> 204
}

service Shop at "/shop" {
  saga post "/" book(body: Order, @query kind: Kind) -> Charge {
    step charge = Payments.charge(body: { amount: body.amount * 2, note: body.label }) compensate Payments.refund(id: charge.id)
    step pay = Payments.pay(body: { kind: kind, amount: body.amount }) compensate Payments.refund(id: pay.id)
    step wrap = Payments.wrap(body: { inner: { amount: 1, note: "x" }, tags: ["a", "b"] })
    timeout seconds(5)
  }
}
"#;

fn sagas_options(package: &str, release: &str, testing: bool) -> serde_json::Value {
    let mut o = options(package, Some(release));
    o["sagas"] = json!("experimental");
    if testing {
        o["testing"] = json!(true);
    }
    o
}

/// The server of `service`, with the option that lets it have a saga.
fn server(
    ir: &Ir,
    service: &str,
    package: &str,
    framework: Option<&str>,
    testing: bool,
) -> FileSet {
    run(
        ir,
        Role::Server,
        vec![service_id(ir, service)],
        vec![],
        framework,
        sagas_options(package, "17", testing),
    )
}

fn checkout_ir() -> Ir {
    compile_path(CHECKOUT, "checkout")
}

fn shop_ir() -> Ir {
    compile_path(SHOP, "shop")
}

/// The pending example contract as the Java generator compiles it: the models of the bodies are not
/// called like the request records of the endpoints.
fn pending_ir() -> Ir {
    let text = std::fs::read_to_string(repo_root().join(PENDING))
        .unwrap()
        .replace("HoldRequest", "HoldBody")
        .replace("ChargeRequest", "ChargeBody");
    compile_source(text, "checkout", PENDING)
}

fn computed_ir() -> Ir {
    compile_source(COMPUTED.to_string(), "comp", "the computed saga")
}

// --- what is generated -----------------------------------------------------------------------

#[test]
fn snapshots_of_the_server_of_a_saga() {
    let files = server(&checkout_ir(), "Checkout", "gen.b", None, false);
    insta::assert_snapshot!(
        "sagas_server_file_list",
        files.paths().collect::<Vec<_>>().join("\n")
    );
    for name in [
        "CheckoutService",
        "CheckoutHooks",
        "CheckoutHandler",
        "CheckoutSagas",
    ] {
        let path = format!("gen/b/checkout/server/{name}.java");
        insta::assert_snapshot!(format!("sagas_{name}"), text(&files, &path));
    }
    for name in [
        "Sagas",
        "SagaPlan",
        "SagaState",
        "SagaStore",
        "SagaOptions",
        "SagaHooks",
        "MemorySagaStore",
        "SagaTimeout",
        "Router",
        "HandlerHooks",
    ] {
        let path = format!("gen/b/runtime/{name}.java");
        insta::assert_snapshot!(format!("sagas_{name}"), text(&files, &path));
    }
    insta::assert_snapshot!(
        "sagas_runtime_config",
        text(&files, "gen/b/runtimeconfig/GenBRuntime.java")
    );
}

#[test]
fn snapshots_of_a_saga_with_auth() {
    let files = server(&shop_ir(), "Shop", "gen.b", None, false);
    for name in ["ShopHooks", "ShopHandler", "ShopSagas"] {
        let path = format!("gen/b/shop/server/{name}.java");
        insta::assert_snapshot!(format!("sagas_shop_{name}"), text(&files, &path));
    }
}

#[test]
fn snapshots_of_a_saga_with_computed_arguments() {
    let files = server(&computed_ir(), "Shop", "gen.b", None, false);
    insta::assert_snapshot!(
        "sagas_computed_ShopSagas",
        text(&files, "gen/b/comp/server/ShopSagas.java")
    );
}

#[test]
fn the_generated_names_are_the_ones_of_the_spec() {
    let files = server(&checkout_ir(), "Checkout", "gen.b", None, true);
    let service = text(&files, "gen/b/checkout/server/CheckoutService.java");
    // The service has no method for a saga endpoint.
    assert!(!service.contains("checkout(") && !service.contains("review("));
    assert!(!service.contains("quick("), "{service}");
    // The hooks require the orchestrator; no `IdempotencyStore` is asked for, only sagas are keyed here.
    let hooks = text(&files, "gen/b/checkout/server/CheckoutHooks.java");
    assert!(
        hooks.contains("public CheckoutHooks(SagaHooks<GenBClients> sagas)"),
        "{hooks}"
    );
    assert!(!hooks.contains("IdempotencyStore store"));
    assert!(hooks.contains("Sagas.unusedIdempotencyStore()"));
    assert!(hooks.contains("SagaHooks<GenBClients> sagas()"));
    // The endpoints are answered by their plans.
    let handler = text(&files, "gen/b/checkout/server/CheckoutHandler.java");
    for plan in ["CHECKOUT_PLAN", "REVIEW_PLAN", "QUICK_PLAN"] {
        assert!(
            handler.contains(&format!("CheckoutSagas.{plan})")),
            "{plan}"
        );
    }
    assert!(!handler.contains("impl.checkout("));
    // The plans, `resume` and the records of the values of the steps.
    let plans = text(&files, "gen/b/checkout/server/CheckoutSagas.java");
    assert!(plans.contains("public static Sagas.Report resume(CheckoutHooks hooks)"));
    assert!(
        plans.contains(
            "public static Sagas.Report resume(CheckoutHooks hooks, SagaOptions options)"
        )
    );
    assert!(plans.contains("public record CheckoutRequestSteps("));
    assert!(plans.contains("public static final Map<String, SagaPlan<?, ?, ?>> PLANS"));
    assert!(plans.contains("CheckoutRequest::fromWire"));
    assert!(plans.contains("30000L"));
    assert!(
        plans.contains(", key)"),
        "every call carries the key of its own"
    );
    assert!(plans.contains("RoomFull.VELD_SIG") && plans.contains("PaymentDeclined.VELD_SIG"));
    assert!(plans.contains("SagaFailed.VELD_SIG"));
    // Every service a saga calls has a client.
    for path in [
        "gen/b/runtime/Sagas.java",
        "gen/b/clients/rooms/checkout/client/RoomsClient.java",
        "gen/b/clients/payments/checkout/client/PaymentsClient.java",
        "gen/b/clients/bookings/checkout/client/BookingsClient.java",
    ] {
        assert!(files.get(path).is_some(), "{path}");
    }
    // The test handler does not serve a saga endpoint.
    let test = text(&files, "gen/b/checkout/server/CheckoutTestHandler.java");
    assert!(test.contains("instanceof SagaPlan"), "{test}");
}

/// Makes the first expression of an argument a `duration`: no parameter or field of a contract has
/// that type, so the IR of a contract cannot hold one (the compiler refuses it with `E1201`), but
/// the generator must still refuse it rather than emit wrong code.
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

/// An argument that is a `duration` is `E0801` (`spec/platform.md` 18.1 item 13).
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
    let err = Java
        .generate_dyn(&req, &sagas_options("gen.b", "17", false))
        .unwrap_err();
    assert!(
        err.iter()
            .any(|d| d.code == "E0801" && d.message.contains("duration")),
        "{err:?}"
    );
}

#[test]
fn a_contract_without_a_saga_gets_no_saga_code() {
    let ir = standard_ir();
    let files = gen_server(&ir, "Orders", &["Iam"], "gen.a", None);
    assert!(files.paths().all(|p| !p.contains("Saga")), "a saga file");
    for (path, bytes) in files.iter() {
        let text = String::from_utf8_lossy(bytes);
        for word in ["Saga", "sagas"] {
            assert!(!text.contains(word), "`{word}` leaked into {path}");
        }
    }
    // An `@idempotent` contract has no saga code either, and keeps its store hook.
    let idem = compile_path(
        "tests/toolchain/contract/version_idempotency/shelves.veld",
        "shelves",
    );
    let shelves = gen_server(&idem, "Shelves", &[], "gen.a", None);
    assert!(shelves.paths().all(|p| !p.contains("Saga")));
    assert!(
        text(&shelves, "gen/a/shelves/server/ShelvesHooks.java").contains("IdempotencyStore store")
    );
    assert!(!text(&shelves, "gen/a/runtime/Router.java").contains("SagaPlan"));
}

#[test]
fn a_server_that_only_consumes_a_saga_service_needs_nothing() {
    let ir = checkout_ir();
    let req = GenRequest {
        ir: &ir,
        role: Role::Server,
        services: vec![service_id(&ir, "Rooms")],
        consumes: vec![service_id(&ir, "Checkout")],
        framework: None,
    };
    let files = Java
        .generate_dyn(&req, &options("gen.b", Some("17")))
        .unwrap();
    assert!(files.paths().all(|p| !p.ends_with("/Sagas.java")));
}

#[test]
fn the_client_of_a_saga_service_is_an_ordinary_post_with_a_required_key() {
    let ir = shop_ir();
    let client = gen_client_for(&ir, "gen.c", Some("17"));
    let request = text(&client, "gen/c/shop/client/BookRequest.java");
    assert!(request.contains("String idempotencyKey"), "{request}");
    assert!(
        text(&client, "gen/c/shop/client/ShopClient.java").contains("book(BookRequest request)")
    );
    // The prelude of a client has `SagaFailed`, which the endpoint declares; the orchestrator is not there.
    assert!(
        client
            .paths()
            .all(|p| !p.contains("/Saga") || p.contains("/prelude/"))
    );
    assert!(
        client
            .paths()
            .all(|p| !p.ends_with("/Sagas.java") && !p.ends_with("/SagaPlan.java"))
    );
    for (path, bytes) in client.iter() {
        assert!(
            !String::from_utf8_lossy(bytes).contains("SagaPlan"),
            "{path}"
        );
    }
}

/// The generated files are the same on every run.
#[test]
fn the_output_is_deterministic() {
    let ir = shop_ir();
    let a = server(&ir, "Shop", "gen.b", None, true);
    let b = server(&ir, "Shop", "gen.b", None, true);
    let list = |f: &FileSet| {
        f.iter()
            .map(|(p, c)| (p.to_string(), c.to_vec()))
            .collect::<Vec<_>>()
    };
    assert_eq!(list(&a), list(&b));
}

/// A computed argument carries the rule classes; a saga of plain paths does not.
#[test]
fn only_a_computed_argument_switches_the_rule_classes_on() {
    let plain = server(&checkout_ir(), "Checkout", "gen.b", None, false);
    assert!(plain.get("gen/b/runtime/Rules.java").is_none());
    let computed = server(&computed_ir(), "Shop", "gen.b", None, false);
    assert!(computed.get("gen/b/runtime/Rules.java").is_some());
    assert!(text(&computed, "gen/b/comp/server/ShopSagas.java").contains("Rules.mulInt("));
}

/// A model of a client tree is not the model of the server's own tree: a whole model that is passed
/// on, and an enum, go through their wire form.
#[test]
fn a_value_of_another_tree_goes_through_its_wire_form() {
    let files = server(&computed_ir(), "Shop", "gen.b", None, false);
    let plans = text(&files, "gen/b/comp/server/ShopSagas.java");
    assert!(plans.contains("bridge(p.kind(), "), "{plans}");
    // A model built from literals is built in the classes of the callee's tree.
    assert!(plans.contains("new Wrapper(new Body(1, \"x\"), List.of(\"a\", \"b\"))"));
}

// --- everything compiles --------------------------------------------------------------------

fn compile_all(files: &FileSet) {
    let dir = tempfile::tempdir().unwrap();
    let sources = write_files(dir.path(), files);
    for release in releases() {
        javac_ok(dir.path(), &sources, release);
    }
}

/// The generated server of every saga contract compiles with every warning on, with and without the
/// test handler, for both Java releases.
#[test]
fn the_saga_servers_compile_with_every_warning_on() {
    if !require_javac("the_saga_servers_compile_with_every_warning_on") {
        return;
    }
    for testing in [false, true] {
        compile_all(&server(&checkout_ir(), "Checkout", "gen.b", None, testing));
        compile_all(&server(&shop_ir(), "Shop", "gen.b", None, testing));
        compile_all(&server(&computed_ir(), "Shop", "gen.b", None, testing));
    }
    // The conformance contracts: whole models passed on, `uuid` arguments.
    for (ir, _) in veld_emit_conformance::compiled_saga_contracts() {
        for service in ["Checkout", "Orders"] {
            if ir.services.iter().any(|s| s.name == service) {
                compile_all(&server(&ir, service, "gen.b", None, false));
            }
        }
    }
}

/// The Spring adapter has the route of a saga endpoint and runs the same pipeline: a request without
/// credentials is `401`, and one without a key is `422`.
#[test]
fn the_spring_adapter_serves_a_saga_endpoint() {
    let name = "the_spring_adapter_serves_a_saga_endpoint";
    if !require_javac(name) || !spring_available(name) {
        return;
    }
    let files = server(&shop_ir(), "Shop", "gen.b", Some("spring"), false);
    let app = start_spring(
        "spring-sagas",
        &files,
        &["sagas/SpringSagasApp.java"],
        "/shop/book",
        &["--veld.services.shop.url=http://127.0.0.1:1"],
    );
    let body = r#"{"roomId":"r-1","amount":100}"#;
    let anonymous = raw_http(
        app.port,
        "POST",
        "/shop/book",
        &[("Idempotency-Key", "k-1")],
        body,
    )
    .unwrap();
    assert_eq!(anonymous.status, 401, "{anonymous:?}");
    let keyless = raw_http(
        app.port,
        "POST",
        "/shop/book",
        &[("Authorization", "Bearer alice")],
        body,
    )
    .unwrap();
    assert_eq!(keyless.status, 422, "{keyless:?}");
}

// --- the toolchain -----------------------------------------------------------------------------

fn driver(name: &str) -> PathBuf {
    repo_root().join(DRIVERS).join(format!("{name}.java"))
}

/// Writes the files, compiles them with the drivers (every warning on, both releases).
fn build(work: &Path, parts: &[&FileSet], drivers: &[&str]) {
    let mut sources = Vec::new();
    for part in parts {
        sources.extend(write_files(work, part));
    }
    sources.extend(drivers.iter().map(|d| driver(d)));
    for release in releases() {
        javac_ok(work, &sources, release);
    }
}

fn java_with(work: &Path, class: &str, env: &[(&str, &Path)]) -> Output {
    let mut cmd = Command::new("java");
    cmd.args(["-cp", "classes", class]).current_dir(work);
    for (key, value) in env {
        cmd.env(key, value);
    }
    cmd.output().unwrap()
}

fn passes(out: &Output, class: &str) {
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("OK"),
        "{class} failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Every one of the 29 script cases of `tests/rules/sagas/orchestrator.json` through the generated
/// orchestrator: the calls in order with their keys, arguments and virtual times, every saved
/// status, the final state, the answer, the hook and the restarts.
///
/// Case 12 (`a compensation that answers an error ends the saga stuck`) lists the `step_statuses` of
/// two of its three steps: `confirm` is missing and should be `pending`. The golden is wrong, not the
/// orchestrator: this test is expected to report that case, and that one only, until it is fixed.
#[test]
fn the_script_vectors_hold_through_the_generated_orchestrator() {
    if !require_javac("the_script_vectors_hold_through_the_generated_orchestrator") {
        return;
    }
    let files = server(&pending_ir(), "Checkout", "gen.b", None, false);
    let work = tempfile::tempdir().unwrap();
    build(work.path(), &[&files], &["SagaWorld", "SagaVectors"]);
    let cases = repo_root().join(VECTORS);
    let out = java_with(
        work.path(),
        "veldtest.SagaVectors",
        &[("VELD_SAGA_CASES", &cases)],
    );
    passes(&out, "SagaVectors");
}

/// The 14 saga examples of the pending contract, as scripts: `veld_rules::saga_example_case` builds
/// the script an example stands for and what the reference orchestrator did with it, and the
/// generated orchestrator must do the same (`veld test --live` skips saga examples).
#[test]
fn the_saga_examples_hold_through_the_generated_orchestrator() {
    if !require_javac("the_saga_examples_hold_through_the_generated_orchestrator") {
        return;
    }
    let ir = pending_ir();
    let cases: Vec<serde_json::Value> = ir
        .examples
        .iter()
        .map(|ex| veld_rules::saga_example_case(&ir, ex).unwrap().unwrap())
        .collect();
    assert_eq!(cases.len(), 14);
    let files = server(&ir, "Checkout", "gen.b", None, false);
    let work = tempfile::tempdir().unwrap();
    let file = work.path().join("examples.json");
    std::fs::write(&file, serde_json::to_string_pretty(&cases).unwrap()).unwrap();
    build(
        work.path(),
        &[&files],
        &["SagaWorld", "SagaVectors", "SagaExamples"],
    );
    let out = java_with(
        work.path(),
        "veldtest.SagaExamples",
        &[("VELD_SAGA_CASES", &file)],
    );
    passes(&out, "SagaExamples");
}

/// The generated `Shop` server and orchestrator (`gen.b`), the step services (`gen.s`) and the
/// generated client of `Shop` (`gen.c`).
fn shop_parts() -> (FileSet, FileSet, FileSet) {
    let ir = shop_ir();
    let shop = server(&ir, "Shop", "gen.b", None, false);
    let steps = run(
        &ir,
        Role::Server,
        vec![service_id(&ir, "Rooms"), service_id(&ir, "Payments")],
        vec![],
        None,
        options("gen.s", Some("17")),
    );
    let client = gen_client_for(&ir, "gen.c", Some("17"));
    (shop, steps, client)
}

/// A saga over real requests: it completes, fails at each step and is compensated, a compensation
/// that is refused ends `STUCK`, the key replays and conflicts, and the step services see the keys of
/// section 18.1 and the credentials of the orchestrator.
#[test]
fn a_saga_over_http() {
    if !require_javac("a_saga_over_http") {
        return;
    }
    let (shop, steps, client) = shop_parts();
    let work = tempfile::tempdir().unwrap();
    build(
        work.path(),
        &[&shop, &steps, &client],
        &["SagaSteps", "SagaHttp"],
    );
    passes(
        &java_with(work.path(), "veldtest.SagaHttp", &[]),
        "SagaHttp",
    );
}

/// The gate of section 21: stopped after every save and resumed, for a saga that completes and for
/// one that fails at each step; two resumers on one store do not double an effect.
#[test]
fn the_gate_of_section_21_stop_after_every_save_and_resume() {
    if !require_javac("the_gate_of_section_21") {
        return;
    }
    let (shop, steps, client) = shop_parts();
    let work = tempfile::tempdir().unwrap();
    build(
        work.path(),
        &[&shop, &steps, &client],
        &["SagaSteps", "SagaResume"],
    );
    passes(
        &java_with(work.path(), "veldtest.SagaResume", &[]),
        "SagaResume",
    );
}
