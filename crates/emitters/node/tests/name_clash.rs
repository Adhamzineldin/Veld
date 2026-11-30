//! A declaration called like a type the generator emits itself (`spec/targets/typescript.md`,
//! "Names that clash"): the server and the client refuse it with `E0801`, naming the declaration,
//! and a name one character away generates and passes `tsc --strict`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::toolchain::*;
use common::*;
use veld_codegen::{DynGenerator, GenDiagnostic, GenRequest, Role};
use veld_emit_node::Node;
use veld_emit_typescript::TypeScript;

/// A service with one endpoint whose request model is `body`.
fn contract(body: &str) -> String {
    format!(
        "model {body} {{ roomId: string }}\nmodel Hold {{ id: string }}\nerror RoomFull 409 {{ capacity: int }}\n\nservice Rooms at \"/rooms\" {{\n  post \"/hold\" hold(body: {body}) -> Hold | RoomFull\n}}\n"
    )
}

fn refusal(generator: &dyn DynGenerator, role: Role, body: &str) -> Vec<GenDiagnostic> {
    let ir = compile_text(contract(body));
    let req = GenRequest {
        ir: &ir,
        role,
        services: ir.services.iter().map(|s| s.id).collect(),
        consumes: vec![],
        framework: None,
    };
    generator
        .generate_dyn(&req, &named(role, &serde_json::Value::Null))
        .expect_err("a clashing name must be refused")
}

fn assert_names_the_model(found: &[GenDiagnostic], file: &str, generator: &str) {
    assert_eq!(found.len(), 1, "{found:?}");
    let d = &found[0];
    assert_eq!(d.code, "E0801");
    assert!(d.message.contains("model `HoldRequest`"), "{}", d.message);
    assert!(d.message.contains(file), "{}", d.message);
    assert!(d.message.contains("rename"), "{}", d.message);
    assert!(
        d.message
            .contains(&format!("the {generator} generator emits itself")),
        "{}",
        d.message
    );
    assert_eq!(d.origin.as_ref().map(|o| o.line), Some(1));
}

#[test]
fn a_model_called_like_the_request_type_of_an_endpoint_is_refused_by_the_server() {
    let found = refusal(&Node, Role::Server, "HoldRequest");
    assert_names_the_model(&found, "server/rooms.ts", "node");
}

#[test]
fn a_model_called_like_the_request_type_of_an_endpoint_is_refused_by_the_client() {
    let found = refusal(&TypeScript, Role::Client, "HoldRequest");
    assert_names_the_model(&found, "bookings/client.ts", "typescript");
}

/// The case that found it: `flags_saga.veld` with its request model called `HoldRequest`. The
/// saga's client of `Rooms` is a tree of its own, and it is refused there as well.
#[test]
fn the_saga_contract_with_a_model_called_hold_request_is_refused() {
    let text = std::fs::read_to_string(
        repo_root().join("tests/toolchain/contract/platform_p2/flags_saga.veld"),
    )
    .unwrap()
    .replace("HoldBody", "HoldRequest");
    let ir = compile_text(text);
    let req = GenRequest {
        ir: &ir,
        role: Role::Server,
        services: vec![service_id(&ir, "Checkout")],
        consumes: vec![],
        framework: None,
    };
    let opts = named(
        Role::Server,
        &serde_json::json!({ "sagas": "experimental" }),
    );
    let found = Node.generate_dyn(&req, &opts).unwrap_err();
    assert!(
        found
            .iter()
            .all(|d| d.code == "E0801" && d.message.contains("`HoldRequest`")),
        "{found:?}"
    );
    assert!(
        found.iter().any(|d| d.message.contains("clients/rooms")),
        "the consumed client tree is checked too: {found:?}"
    );
}

#[test]
fn a_name_one_character_away_generates_and_passes_tsc() {
    let Some(tsc) = tsc_path() else { return };
    let ir = compile_text(contract("HoldRequests"));
    let guard = scratch("name-clash-");
    build_service(guard.path(), &tsc, &ir, "Rooms", &[], "es2022");
}
