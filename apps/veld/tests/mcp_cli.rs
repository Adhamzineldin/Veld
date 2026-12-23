//! `veld mcp` over its real stdin and stdout (`spec/agent-cli.md` section 10).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use common::*;
use serde_json::{Value, json};
use tempfile::tempdir;

const TOML: &str = "[service]\nname = \"shop\"\n\n[client]\nname = \"web\"\nemitter = \"typescript\"\nout = \"web/api\"\n";
const BROKEN: &str = "model Booking {\n  id: uuid\n}\n\nservice Bookings at \"/bookings\" {\n  get \"/{id}\" getBooking(id: uuid) -> Bokking\n}\n";

/// Sends the messages, closes stdin and returns the replies.
fn session(dir: &Path, messages: &[Value]) -> Vec<Value> {
    let mut child = Command::new(assert_cmd::cargo::cargo_bin("veld"))
        .arg("mcp")
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for m in messages {
        writeln!(stdin, "{m}").unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{:?}", out.status);
    let text = String::from_utf8(out.stdout).unwrap();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn call(id: u32, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
           "params": { "name": name, "arguments": arguments }})
}

/// An agent that knows nothing but the four tools repairs a contract and generates from it.
#[test]
fn an_agent_repairs_a_contract_through_the_tools_alone() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    write(dir, "veld.toml", TOML);
    write(dir, "contracts/bookings.veld", BROKEN);
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                       "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }});
    let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
    let replies = session(dir, &[hello, ready, list, call(3, "check", json!({}))]);
    assert_eq!(replies.len(), 3, "a notification has no reply");
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["check", "context", "impact", "generate"]);

    let result = &replies[2]["result"];
    assert_eq!(result["isError"], false);
    let doc = &result["structuredContent"];
    assert_eq!(
        (&doc["schema"], &doc["ok"]),
        (&json!("veld.cli/1"), &json!(false))
    );
    let text: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(&text, doc);

    let edit = &doc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "E0205")
        .unwrap()["fixes"][0]["edits"][0];
    let at = |end: &str| usize::try_from(edit["range"][end]["offset"].as_u64().unwrap()).unwrap();
    let mut contract = BROKEN.to_string();
    contract.replace_range(at("start")..at("end"), edit["new_text"].as_str().unwrap());
    write(dir, "contracts/bookings.veld", &contract);

    let replies = session(
        dir,
        &[
            call(1, "check", json!({})),
            call(2, "context", json!({ "packages": ["shop"] })),
            call(3, "generate", json!({ "dry_run": true })),
            call(4, "generate", json!({ "target": "web" })),
        ],
    );
    for r in &replies {
        assert_eq!(r["result"]["structuredContent"]["ok"], true, "{r:#}");
    }
    let service =
        &replies[1]["result"]["structuredContent"]["result"]["packages"][0]["services"][0];
    assert_eq!(service["name"], "Bookings");
    assert_eq!(
        replies[2]["result"]["structuredContent"]["result"]["dry_run"],
        true
    );
    assert!(dir.join("web/api/index.ts").is_file());
}

#[test]
fn a_program_that_prints_no_document_is_an_error_of_the_tool() {
    let tmp = tempdir().unwrap();
    // Two positional targets: refused by the argument parser, before there is a document.
    let replies = session(
        tmp.path(),
        &[call(1, "generate", json!({ "target": ["a", "b"] }))],
    );
    assert_eq!(replies[0]["result"]["isError"], true);
    let text = replies[0]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("unexpected argument"), "{text}");
}

#[test]
fn a_protocol_has_no_document_of_its_own() {
    let tmp = tempdir().unwrap();
    let out = veld(tmp.path())
        .args(["mcp", "--format", "json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
}

/// The contract that the skill shows an agent compiles, with the names it leaves out.
#[test]
fn the_contract_in_the_skill_compiles() {
    let skill = std::fs::read_to_string(repo_root().join("skills/veld/SKILL.md")).unwrap();
    let skill = skill.replace("\r\n", "\n");
    let shown = skill
        .split("```veld\n")
        .nth(1)
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let rest = "\nmodel User {\n  id: uuid\n  suspended: bool\n}\nmodel Room {\n  id: uuid\n  open: bool\n}\nmodel Booking {\n  id: uuid\n  status: Status\n}\npolicy MayBook(user: User) {\n  permit when not user.suspended\n}\n";
    let tmp = tempdir().unwrap();
    write(tmp.path(), "veld.toml", TOML);
    write(
        tmp.path(),
        "contracts/bookings.veld",
        &format!("{shown}{rest}"),
    );
    let out = veld(tmp.path())
        .args(["check", "--no-lint"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
