//! Flags (`spec/platform.md` section 11, `spec/targets/java.md` section 16.2): the 14 examples of
//! `tests/rules/endpoints/flags.veld` through the generated test handler with
//! `Veld-Test-Flags`, the production handler over the real entry point (on, off, a failing provider,
//! one reading per request, a flagged flow edge, a server without the provider), flagged invariants
//! of a request, a result and an event, the client's functions with and without the answers of a
//! function, the core vectors (`tests/rules/core/flags.json`, in `rules_toolchain.rs`), the
//! snapshots, and that a contract without a flag has none of it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::live::*;
use common::*;
use veld_codegen::{FileSet, Role};
use veld_ir::Ir;

const EXAMPLES: &str = "tests/rules/endpoints/flags.veld";
const CONTRACTS: &str = "tests/toolchain/contract/platform_p2";

fn contract(name: &str) -> Ir {
    compile_path(&format!("{CONTRACTS}/{name}.veld"), name)
}

fn generate(ir: &Ir, role: Role, package: &str, testing: bool) -> FileSet {
    let mut o = options(package, Some("17"));
    if testing {
        o["testing"] = serde_json::json!(true);
    }
    let all = ir.services.iter().map(|s| s.id).collect();
    run(ir, role, all, vec![], None, o)
}

#[test]
fn the_files_of_a_flagged_contract_are_snapshotted() {
    let ir = contract("flags");
    let server = generate(&ir, Role::Server, "gen.b", true);
    for name in ["RoomsHooks", "RoomsHandler", "RoomsTestHandler"] {
        let path = format!("gen/b/flags/server/{name}.java");
        insta::assert_snapshot!(format!("flags_{name}"), text(&server, &path));
    }
    insta::assert_snapshot!("flags_Flags", text(&server, "gen/b/runtime/Flags.java"));
    insta::assert_snapshot!(
        "flags_Policies_server",
        text(&server, "gen/b/flags/flags/Policies.java")
    );
    let client = generate(&ir, Role::Client, "gen.c", false);
    insta::assert_snapshot!(
        "flags_RoomsClient",
        text(&client, "gen/c/flags/client/RoomsClient.java")
    );
    insta::assert_snapshot!(
        "flags_Phase_client",
        text(&client, "gen/c/flags/flags/Phase.java")
    );
    let rules = generate(&contract("flags_rules"), Role::Server, "gen.b", false);
    insta::assert_snapshot!(
        "flags_Stay",
        text(&rules, "gen/b/flags_rules/flags_rules/Stay.java")
    );
}

#[test]
fn a_contract_without_a_flag_has_none_of_it() {
    let ir = compile_path("tests/rules/endpoints/policies.veld", "bookings");
    for role in [Role::Server, Role::Client] {
        let files = generate(&ir, role, "gen.b", true);
        assert!(files.paths().all(|p| !p.ends_with("/Flags.java")));
        for (path, bytes) in files.iter() {
            let text = String::from_utf8_lossy(bytes);
            for word in [
                "Flags.",
                "flagSource",
                "hooks.flags",
                "Veld-Test-Flags",
                "invariantOn",
            ] {
                assert!(!text.contains(word), "{path} has `{word}`");
            }
        }
    }
}

#[test]
fn the_flagged_contracts_compile_with_every_warning_on() {
    if !require_javac("the_flagged_contracts_compile") {
        return;
    }
    for name in ["flags", "flags_rules", "flags_events", "all_four"] {
        let ir = contract(name);
        for (role, package, testing) in [
            (Role::Server, "gen.b", false),
            (Role::Server, "gen.b", true),
            (Role::Client, "gen.c", false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let sources = write_files(dir.path(), &generate(&ir, role, package, testing));
            for release in releases() {
                javac_ok(dir.path(), &sources, release);
            }
        }
    }
}

#[test]
fn every_flag_example_passes_through_the_generated_test_handler_on_the_jdk_server() {
    if !require_javac("every_flag_example_passes_on_the_jdk_server") {
        return;
    }
    let ir = compile_path(EXAMPLES, "flags");
    let work = tempfile::tempdir().unwrap();
    let mut sources = write_files(work.path(), &generate(&ir, Role::Server, "gen.b", true));
    sources.push(repo_root().join("tests/toolchain/java/platform_p2/FlagsServe.java"));
    javac_ok(work.path(), &sources, "17");
    let server = Running::start(work.path(), "veldtest.FlagsServe", &[]);
    let passed = run_every_example(&ir, &server.url);
    eprintln!("flag examples passed on the JDK test handler: {passed}");
    assert_eq!(passed, 14, "every example of the flag contract");
}

/// The same 14 examples through the generated test handler inside a Spring Boot application: the
/// Spring adapter serves the same handler (`spec/targets/java.md` section 5).
#[test]
fn every_flag_example_passes_through_the_generated_test_handler_on_spring() {
    let name = "every_flag_example_passes_on_spring";
    if !require_javac(name) || !spring_available(name) {
        return;
    }
    let ir = compile_path(EXAMPLES, "flags");
    let files = {
        let mut o = options("gen.b", Some("17"));
        o["testing"] = serde_json::json!(true);
        let all = ir.services.iter().map(|s| s.id).collect();
        run(&ir, Role::Server, all, vec![], Some("spring"), o)
    };
    let app = start_spring(
        "spring-flags",
        &files,
        &["platform_p2/spring-flags/App.java"],
        "/__veld/test",
        &[],
    );
    let passed = run_every_example(&ir, &format!("http://127.0.0.1:{}", app.port));
    assert_eq!(passed, 14, "every example of the flag contract");
}

/// A flagged invariant on a message the client sends over a WebSocket is evaluated on the socket's
/// thread with the flags the upgrade request read. The `jdk` framework has no WebSocket server, so
/// the contract is generated for `spring` and the driver compiles everything but the adapters (the
/// router takes a frame from any socket); no Spring is needed.
#[test]
fn a_flagged_invariant_on_an_incoming_websocket_message_is_evaluated() {
    if !require_javac("a_flagged_invariant_on_an_incoming_websocket_message") {
        return;
    }
    let ir = compile_path("tests/toolchain/java/platform_p2/flags_ws.veld", "flagsws");
    let all = ir.services.iter().map(|s| s.id).collect();
    let files = run(
        &ir,
        Role::Server,
        all,
        vec![],
        Some("spring"),
        options("gen.b", Some("17")),
    );
    let work = tempfile::tempdir().unwrap();
    let mut sources = write_files(work.path(), &files);
    sources.retain(|p| !p.to_string_lossy().contains("/adapters/"));
    sources.push(repo_root().join("tests/toolchain/java/platform_p2/FlagsWs.java"));
    for release in releases() {
        javac_ok(work.path(), &sources, release);
    }
    let out = java_main(work.path(), "veldtest.FlagsWs", &[]);
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("OK"),
        "FlagsWs failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn run_driver(name: &str, driver: &str, role: Role, package: &str, testing: bool) {
    let ir = contract(name);
    let work = tempfile::tempdir().unwrap();
    let mut sources = write_files(work.path(), &generate(&ir, role, package, testing));
    sources.push(
        repo_root()
            .join("tests/toolchain/java/platform_p2")
            .join(format!("{driver}.java")),
    );
    for release in releases() {
        javac_ok(work.path(), &sources, release);
    }
    let out = java_main(work.path(), &format!("veldtest.{driver}"), &[]);
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("OK"),
        "{driver} failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// On, off, a failing provider for a statement that restricts and one that grants, one reading per
/// request, a flagged flow edge, a server without the provider, the client functions.
#[test]
fn flags_over_the_real_entry_point() {
    if !require_javac("flags_over_the_real_entry_point") {
        return;
    }
    run_driver("flags", "FlagsHttp", Role::Server, "gen.b", false);
}

/// A client has no provider: `can<Endpoint>` and the policy functions with and without the answers
/// of a function, `nextStates`, and the check of a value with no view or with answers.
#[test]
fn the_client_decides_from_the_answers_of_a_function_or_as_a_failing_provider_does() {
    if !require_javac("the_client_decides_from_the_answers") {
        return;
    }
    run_driver("flags", "FlagsClient", Role::Client, "gen.c", false);
    run_driver(
        "flags_rules",
        "FlagsClientRules",
        Role::Client,
        "gen.c",
        false,
    );
}

/// `all_four.veld`: a timed edge that is also flagged, a flagged `require` and invariant, a
/// deadline, a service level and an idempotency key, in one server and one client.
#[test]
fn the_four_features_together_are_snapshotted() {
    let ir = contract("all_four");
    let server = generate(&ir, Role::Server, "gen.b", true);
    let mut names: Vec<String> = server
        .paths()
        .filter(|p| {
            p.contains("/server/") && !p.contains("Request.java") && !p.contains("Facts.java")
        })
        .map(str::to_owned)
        .collect();
    names.sort();
    insta::assert_snapshot!("all_four_server_files", names.join("\n"));
    for path in names {
        let name = path
            .rsplit('/')
            .next()
            .unwrap()
            .trim_end_matches(".java")
            .to_owned();
        insta::assert_snapshot!(format!("all_four_{name}"), text(&server, &path));
    }
    let client = generate(&ir, Role::Client, "gen.c", false);
    let mut names: Vec<String> = client
        .paths()
        .filter(|p| p.contains("/client/") && p.ends_with("Client.java"))
        .map(str::to_owned)
        .collect();
    names.sort();
    for path in names {
        let name = path
            .rsplit('/')
            .next()
            .unwrap()
            .trim_end_matches(".java")
            .to_owned();
        insta::assert_snapshot!(format!("all_four_client_{name}"), text(&client, &path));
    }
}

/// Flagged invariants of a request and of a result, a failing provider, a value with no view.
#[test]
fn flagged_invariants_over_the_real_entry_point() {
    if !require_javac("flagged_invariants_over_the_real_entry_point") {
        return;
    }
    run_driver(
        "flags_rules",
        "FlagsRulesHttp",
        Role::Server,
        "gen.b",
        false,
    );
}

/// A flagged invariant of an event: publisher and consumer, with and without a provider.
#[test]
fn a_flagged_invariant_of_an_event_follows_the_provider_of_the_options() {
    if !require_javac("a_flagged_invariant_of_an_event") {
        return;
    }
    run_driver("flags_events", "FlagsEvents", Role::Server, "gen.b", false);
}

/// The flag context has the caller's tenant text (`spec/platform.md` section 11): the text of the
/// tenant check, absent for a caller without one.
#[test]
fn the_flag_context_has_the_tenant_of_the_caller() {
    if !require_javac("the_flag_context_has_the_tenant_of_the_caller") {
        return;
    }
    run_driver("flags_tenant", "FlagsTenant", Role::Server, "gen.b", false);
}

/// A flag context with the caller's tenant is not tenancy (`spec/platform.md` section 9.2): the
/// principal has a `@tenant` field, an endpoint reads a flag, no answer or fact is tenant-scoped,
/// and a `saga` endpoint exists. It generates, the saga endpoint compiles, and the flag context
/// still has the tenant (`Router.flagTenant`).
#[test]
fn a_flag_tenant_does_not_refuse_a_saga_endpoint() {
    if !require_javac("a_flag_tenant_does_not_refuse_a_saga_endpoint") {
        return;
    }
    let ir = contract("flags_saga");
    let mut o = options("gen.b", Some("17"));
    o["sagas"] = serde_json::json!("experimental");
    let all = ir.services.iter().map(|s| s.id).collect();
    let files = run(&ir, Role::Server, all, vec![], None, o);
    assert!(
        text(&files, "gen/b/runtime/Router.java").contains("hooks.principal().tenantKind()"),
        "the flag context has no tenant"
    );
    let work = tempfile::tempdir().unwrap();
    let sources = write_files(work.path(), &files);
    for release in releases() {
        javac_ok(work.path(), &sources, release);
    }
}
