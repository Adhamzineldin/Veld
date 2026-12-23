//! `@agent(hidden)` (`spec/mcp.md` section 2): where it stands and what it lowers to.

use crate::testing::{codes, ir as build};

const ROOM: &str = "model Room { id: uuid }\n";

fn hidden(src: &str) -> Vec<bool> {
    let ir = build(src);
    ir.services[0]
        .endpoints
        .iter()
        .map(|e| e.agent_hidden)
        .collect()
}

#[test]
fn an_endpoint_hides_itself_and_a_service_hides_all() {
    let endpoints =
        "get \"/\" all() -> Room[]\n  @agent(hidden)\n  get \"/{id}\" one(id: uuid) -> Room";
    let service = format!("service Rooms at \"/r\" {{\n  {endpoints}\n}}");
    assert_eq!(hidden(&format!("{ROOM}{service}")), [false, true]);
    assert_eq!(
        hidden(&format!("{ROOM}@agent(hidden)\n{service}")),
        [true, true]
    );
}

/// It is about who is offered the endpoint, not about the endpoint: signatures stay, and a
/// contract that does not use it has no trace of it.
#[test]
fn it_changes_no_signature_and_is_absent_when_unused() {
    let with = |mark: &str| {
        build(&format!(
            "{ROOM}service Rooms at \"/r\" {{\n  {mark} get \"/\" all() -> Room[]\n}}"
        ))
    };
    let (plain, marked) = (with(""), with("@agent(hidden)"));
    let sig = |ir: &veld_ir::Ir| ir.services[0].endpoints[0].sig.clone();
    assert_eq!(sig(&plain), sig(&marked));
    assert_eq!(
        plain.features_used(&[plain.services[0].id]),
        marked.features_used(&[marked.services[0].id])
    );
    let json = |ir: &veld_ir::Ir| serde_json::to_string(ir).unwrap();
    assert!(!json(&plain).contains("agent") && json(&marked).contains("\"agent_hidden\":true"));
}

#[test]
fn it_takes_the_word_hidden_and_stands_on_a_service_or_an_endpoint_only() {
    for mark in [
        "@agent",
        "@agent(shown)",
        "@agent(\"hidden\")",
        "@agent(hidden, hidden)",
        "@agent(hidden) @agent(hidden)",
    ] {
        let src =
            format!("{ROOM}service Rooms at \"/r\" {{\n  {mark}\n  get \"/\" all() -> Room[]\n}}");
        assert_eq!(codes(&src), ["E0602"], "{mark}");
    }
    assert_eq!(codes("@agent(hidden)\nmodel M { a: int }\n"), ["E0602"]);
}

/// `agent` is a word of the annotation only.
#[test]
fn agent_and_hidden_stay_usable_as_names() {
    assert!(codes("model Agent { agent: string, hidden: bool }\n").is_empty());
}
