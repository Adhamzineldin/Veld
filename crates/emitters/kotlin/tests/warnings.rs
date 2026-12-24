//! `W0904`: a client whose option `validate` is `false` does not enforce the rules of the contract
//! (`spec/rules.md` section 5.3).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::{all_services, compile_source};
use serde_json::{Value, json};
use veld_codegen::{DynGenerator, GenDiagnostic, GenRequest, Role};
use veld_emit_kotlin::Kotlin;

const PLAIN: &str = "service Rooms at \"/rooms\" {\n  post \"/\" hold(body: Stay) -> string\n}\n";

fn warnings(source: &str, options: &Value) -> Vec<GenDiagnostic> {
    let ir = compile_source("shop", source);
    let request = GenRequest {
        ir: &ir,
        role: Role::Client,
        services: all_services(&ir),
        consumes: Vec::new(),
        framework: None,
    };
    Kotlin.warnings_dyn(&request, options)
}

fn off() -> Value {
    json!({ "validate": false })
}

#[test]
fn a_rule_of_a_model_is_named() {
    let source =
        format!("model Stay {{\n  from: int\n  to: int\n  rule ordered: from < to\n}}\n{PLAIN}");
    let found = warnings(&source, &off());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].code, "W0904");
    assert!(found[0].message.contains(".Stay`"), "{found:?}");
    assert_eq!(found[0].origin.as_ref().map(|o| o.line), Some(4));
    assert!(warnings(&source, &Value::Null).is_empty());
}

#[test]
fn a_rule_of_an_endpoint_is_named_too() {
    let source = "model Stay { guests: int }\nservice Rooms at \"/rooms\" {\n  @auth(none)\n  post \"/\" hold(body: Stay) -> string {\n    require body.guests <= 10\n  }\n  @auth(none)\n  put \"/\" move(body: Stay) -> string {\n    require body.guests <= 10\n  }\n}\n";
    let found = warnings(source, &off());
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].message.contains("`Rooms.hold` and 1 more"),
        "{found:?}"
    );
    assert_eq!(found[0].origin.as_ref().map(|o| o.line), Some(5));
}

#[test]
fn a_contract_without_rules_has_no_warning() {
    let source = format!("model Stay {{ guests: int }}\n{PLAIN}");
    assert!(warnings(&source, &off()).is_empty());
}
