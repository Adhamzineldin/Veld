//! The tools of `veld export mcp` (`spec/mcp.md`), from `tests/toolchain/contract/mcp.veld`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use serde_json::{Value, json};
use veld_codegen::mcp;
use veld_compiler::{CompileInput, PackageInput, SourceFile, compile};
use veld_ir::{Ir, PackageKind};

fn compiled(packages: &[(&str, &str)]) -> Ir {
    let packages = packages
        .iter()
        .map(|(name, text)| PackageInput {
            name: (*name).into(),
            kind: PackageKind::Service,
            files: vec![SourceFile {
                path: format!("{name}.veld"),
                text: (*text).into(),
            }],
            base_url: None,
        })
        .collect();
    let out = compile(&CompileInput {
        packages,
        consumes: BTreeMap::new(),
    });
    assert!(out.ir.is_some(), "{}", out.render());
    out.ir.unwrap()
}

fn document(ir: &Ir) -> Value {
    let all: Vec<_> = ir.services.iter().map(|s| s.id).collect();
    mcp::document(ir, &all)
}

fn shop() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/toolchain/contract/mcp.veld"
    );
    let text = std::fs::read_to_string(path).unwrap();
    document(&compiled(&[("shop", &text)]))
}

fn names(doc: &Value) -> Vec<&str> {
    let tools = doc["tools"].as_array().unwrap();
    tools.iter().map(|t| t["name"].as_str().unwrap()).collect()
}

fn tool<'a>(doc: &'a Value, name: &str) -> &'a Value {
    let mut tools = doc["tools"].as_array().unwrap().iter();
    tools.find(|t| t["name"] == name).unwrap()
}

#[test]
fn hidden_and_streaming_endpoints_are_not_tools() {
    let doc = shop();
    assert_eq!(doc["schema"], "veld.mcp/1");
    assert_eq!(
        names(&doc),
        ["Shop_find", "Shop_add", "Shop_change", "Shop_pay"]
    );
}

#[test]
fn the_input_is_what_a_caller_sends_in_wire_form() {
    let doc = shop();
    let add = &tool(&doc, "Shop_add")["inputSchema"];
    assert_eq!(add["required"], json!(["body", "idempotencyKey"]));
    assert_eq!(add["additionalProperties"], false);
    assert_eq!(add["properties"]["body"]["$ref"], "#/$defs/Item");
    let item = &add["$defs"]["Item"];
    let mut sent: Vec<&str> = item["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    sent.sort_unstable();
    // `id` is the server's and `total` is computed.
    assert_eq!(sent, ["count", "item_label", "price", "revision"]);
    assert_eq!(item["required"], json!(["item_label", "price", "revision"]));
    let label = &item["properties"]["item_label"];
    assert_eq!(
        (&label["maxLength"], &label["description"]),
        (&json!(40), &json!("The name on the label."))
    );
    assert_eq!(item["properties"]["count"]["default"], 1);
}

#[test]
fn unions_enums_headers_and_versions() {
    let doc = shop();
    let pay = &tool(&doc, "Shop_pay")["inputSchema"]["$defs"];
    assert_eq!(pay["Payment"]["oneOf"].as_array().map(Vec::len), Some(2));
    assert!(pay["Card"].is_object() && pay["Cash"].is_object(), "{pay}");
    let find = &tool(&doc, "Shop_find")["inputSchema"];
    assert_eq!(find["required"], json!(["size"]));
    assert_eq!(find["$defs"]["Size"]["enum"], json!(["small", "large"]));
    let size = find["$defs"]["Size"]["description"].as_str().unwrap();
    assert!(size.contains("- small: Fits in a pocket."), "{size}");
    let region = find["properties"]["region"]["description"]
        .as_str()
        .unwrap();
    assert!(region.contains("`X-Region`"), "{region}");
    let change = &tool(&doc, "Shop_change")["inputSchema"];
    assert!(change["properties"]["ifMatch"].is_object(), "{change}");
    assert_eq!(change["required"], json!(["id", "body"]));
}

#[test]
fn the_rules_are_in_words_and_an_audited_one_is_not_promised() {
    let doc = shop();
    let add = tool(&doc, "Shop_add");
    let text = add["description"].as_str().unwrap();
    for line in [
        "Returns Item. Acts as the signed-in caller.",
        "- Policy Sell (Clerks sell.): allowed always; never when `who.blocked` (Blocked clerks sell nothing). Otherwise Forbidden. Here `who` is `user`",
        "- Nothing is free (`body.price > 0.00`). Otherwise Taken",
        "- Taken (409): Someone else has it.",
    ] {
        assert!(text.contains(line), "`{line}` is not in\n{text}");
    }
    let item = add["inputSchema"]["$defs"]["Item"]["description"]
        .as_str()
        .unwrap();
    assert!(
        item.contains("- Bulk items cost less than 100 (`count > 10 implies price < 100.00`)"),
        "{item}"
    );
    assert!(!item.contains("1000"), "{item}");
    let change = tool(&doc, "Shop_change")["description"].as_str().unwrap();
    assert!(
        change.contains("- At most 10 calls per minute for each user"),
        "{change}"
    );
}

#[test]
fn hints_and_auth_tell_a_read_from_a_write() {
    let doc = shop();
    let hints = |name: &str| tool(&doc, name)["annotations"].clone();
    assert_eq!(
        hints("Shop_find"),
        json!({ "readOnlyHint": true, "openWorldHint": false })
    );
    let write = |repeatable: bool| {
        json!({ "readOnlyHint": false, "destructiveHint": true,
                "idempotentHint": repeatable, "openWorldHint": false })
    };
    assert_eq!(hints("Shop_add"), write(true), "@idempotent");
    assert_eq!(hints("Shop_change"), write(true), "put");
    assert_eq!(hints("Shop_pay"), write(false));
    assert_eq!(
        doc["auth"],
        json!([
            { "scheme": "bearer", "tools": ["Shop_add", "Shop_change", "Shop_pay"] },
            { "scheme": "none", "tools": ["Shop_find"] },
        ])
    );
}

/// Services and models that share a name in two packages stay apart, and a model that holds
/// itself ends.
#[test]
fn shared_names_get_their_package() {
    let source = |field: &str| {
        format!(
            "model Node {{ {field}: string\n next?: Node }}\nservice Api at \"/{field}\" {{ post \"/\" put(body: Node) -> 204 }}"
        )
    };
    let (a, b) = (source("a"), source("b"));
    let doc = document(&compiled(&[("one", &a), ("two", &b)]));
    assert_eq!(names(&doc), ["one_Api_put", "two_Api_put"]);
    let node = &tool(&doc, "two_Api_put")["inputSchema"]["$defs"]["Node"];
    assert_eq!(node["properties"]["next"]["$ref"], "#/$defs/Node");
    assert!(node["properties"]["b"].is_object());
}
