//! A declaration called like a class the generator emits itself (`spec/targets/java.md`, "Names
//! that clash"): the generator refuses it with `E0801`, naming the declaration, and a name one
//! character away generates and compiles.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::live::*;
use common::*;
use veld_codegen::{DynGenerator, GenDiagnostic, GenRequest, Role};
use veld_emit_java::Java;

/// A service with one endpoint whose request model is `body`.
fn contract(body: &str) -> String {
    format!(
        "model {body} {{ roomId: string }}\nmodel Hold {{ id: string }}\nerror RoomFull 409 {{ capacity: int }}\n\nservice Rooms at \"/rooms\" {{\n  post \"/hold\" hold(body: {body}) -> Hold | RoomFull\n}}\n"
    )
}

fn refusal(text: String, role: Role, options: serde_json::Value) -> Vec<GenDiagnostic> {
    let ir = compile_source(text, "rooms", "the contract");
    let req = GenRequest {
        ir: &ir,
        role,
        services: ir.services.iter().map(|s| s.id).collect(),
        consumes: vec![],
        framework: None,
    };
    Java.generate_dyn(&req, &options)
        .expect_err("a clashing name must be refused")
}

#[test]
fn a_model_called_like_the_request_record_of_an_endpoint_is_refused_in_both_roles() {
    for role in [Role::Server, Role::Client] {
        let found = refusal(contract("HoldRequest"), role, options("gen.rooms", None));
        assert_eq!(found.len(), 1, "{found:?}");
        let d = &found[0];
        assert_eq!(d.code, "E0801");
        assert!(d.message.contains("model `HoldRequest`"), "{}", d.message);
        assert!(d.message.contains("HoldRequest.java"), "{}", d.message);
        assert!(d.message.contains("rename"), "{}", d.message);
        assert_eq!(d.origin.as_ref().map(|o| o.line), Some(1));
    }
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
    let ir = compile_source(text, "rooms", "flags_saga");
    let req = GenRequest {
        ir: &ir,
        role: Role::Server,
        services: vec![service_id(&ir, "Checkout")],
        consumes: vec![],
        framework: None,
    };
    let mut opts = options("gen.rooms", None);
    opts["sagas"] = "experimental".into();
    let found = Java.generate_dyn(&req, &opts).unwrap_err();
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
fn a_name_one_character_away_generates_and_compiles() {
    if !require_javac("a_name_one_character_away") {
        return;
    }
    for role in [Role::Server, Role::Client] {
        let ir = compile_source(contract("HoldRequests"), "rooms", "the contract");
        let files = run(
            &ir,
            role,
            ir.services.iter().map(|s| s.id).collect(),
            vec![],
            None,
            options("gen.rooms", Some("17")),
        );
        let work = tempfile::tempdir().unwrap();
        let sources = write_files(work.path(), &files);
        javac_ok(work.path(), &sources, "17");
    }
}
