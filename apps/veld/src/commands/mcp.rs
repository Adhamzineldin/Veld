//! `veld mcp`: `check`, `context`, `impact` and `generate` as tools of a Model Context Protocol
//! server on stdin and stdout (`spec/agent-cli.md` section 10). A thin wrapper: every call runs
//! this same program with `--format json` and returns the document it prints.

use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use serde_json::{Value, json};

use crate::error::Exit;

/// The protocol versions whose messages this server speaks, newest first.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// A JSON-RPC error: its code and message.
type RpcError = (i64, String);

pub fn run(config: Option<&Path>) -> Result<Exit> {
    let stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    let call = |args: &[String]| run_veld(config, args);
    for line in stdin.lines() {
        let line = line.context("cannot read stdin")?;
        let Some(reply) = answer(&line, &call) else {
            continue;
        };
        // One message is one line; `Value` prints without line breaks.
        if writeln!(stdout, "{reply}")
            .and_then(|()| stdout.flush())
            .is_err()
        {
            break; // The client is gone.
        }
    }
    Ok(Exit::Ok)
}

/// The document of `veld <args> --format json`.
fn run_veld(config: Option<&Path>, args: &[String]) -> Result<Value, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find the veld program: {e}"))?;
    let mut command = Command::new(exe);
    command.args(["--format", "json"]);
    if let Some(config) = config {
        command.arg("--config").arg(config);
    }
    let out = command
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run veld: {e}"))?;
    serde_json::from_slice(&out.stdout)
        .map_err(|_| String::from_utf8_lossy(&out.stderr).trim().to_string())
}

/// The reply to one line; `None` for a notification and an empty line.
fn answer(line: &str, call: &dyn Fn(&[String]) -> Result<Value, String>) -> Option<Value> {
    if line.trim().is_empty() {
        return None;
    }
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return Some(failure(
            &Value::Null,
            (PARSE_ERROR, "not a JSON message".into()),
        ));
    };
    let Some(method) = message["method"].as_str() else {
        // A response to a request: this server sends none, so there is nothing to match.
        if message.get("result").is_some() || message.get("error").is_some() {
            return None;
        }
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        return Some(failure(&id, (INVALID_REQUEST, "not a request".into())));
    };
    let id = message.get("id")?;
    let params = &message["params"];
    let result = match method {
        "initialize" => Ok(initialize(params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => call_tool(params, call),
        other => Err((METHOD_NOT_FOUND, format!("unknown method `{other}`"))),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(e) => failure(id, e),
    })
}

fn failure(id: &Value, (code, message): RpcError) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn initialize(params: &Value) -> Value {
    let asked = params["protocolVersion"].as_str().unwrap_or_default();
    let version = VERSIONS
        .iter()
        .find(|v| **v == asked)
        .unwrap_or(&VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "veld", "version": env!("CARGO_PKG_VERSION") },
        "instructions": "The contracts (.veld files) are the source of the API: edit them, never the generated files. Read `context` first, run `check` after every edit of a contract, `impact` before a breaking change, then `generate`.",
    })
}

fn tools() -> Value {
    let text = |d: &str| json!({ "type": "string", "description": d });
    let flag = |d: &str| json!({ "type": "boolean", "description": d });
    let list =
        |d: &str| json!({ "type": "array", "items": { "type": "string" }, "description": d });
    let reads = json!({ "readOnlyHint": true, "openWorldHint": false });
    json!([
        tool(
            "check",
            "Compile all contracts and lint them. Diagnostics carry a code, a range and often fixes with exact edits. With `impl`, also compile the servers that implement the contracts and name each operation without a handler and each fact without a loader.",
            json!({
                "paths": list("Report only diagnostics in these .veld files or directories"),
                "impl": flag("Also check the implementation with tsc, javac or cargo"),
                "strict": flag("Lint warnings fail the check too"),
            }),
            &reads,
        ),
        tool(
            "context",
            "The contracts in compact form: services, endpoints with their errors and rules, types, policies and events.",
            json!({ "packages": list("Only these members of the workspace") }),
            &reads,
        ),
        tool(
            "impact",
            "Who a change of the contracts reaches: what changed since a git ref and whether it is breaking, the members and published packages that use it, and the generated files it would change. Writes nothing.",
            json!({
                "against": text("The git ref to compare with (default HEAD)"),
                "offline": flag("Do not ask the registry"),
            }),
            &json!({ "readOnlyHint": true, "openWorldHint": true }),
        ),
        tool(
            "generate",
            "Write the generated code of every target, or of one. Never overwrites a file that a person edited. Stops at a breaking change.",
            json!({
                "target": text("Only the target with this name"),
                "dry_run": flag("Show what would change and write nothing"),
                "stubs": flag("Also write failing handlers for the interfaces that the servers do not implement yet"),
                "accept_breaking": flag("Continue past a breaking change. Ask the user first"),
            }),
            &json!({ "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }),
        ),
    ])
}

fn tool(name: &str, description: &str, properties: Value, annotations: &Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": { "type": "object", "properties": properties, "additionalProperties": false },
        "annotations": annotations,
    })
}

fn call_tool(
    params: &Value,
    call: &dyn Fn(&[String]) -> Result<Value, String>,
) -> Result<Value, RpcError> {
    let name = params["name"].as_str().unwrap_or_default();
    let args = command_line(name, &params["arguments"]).map_err(|e| (INVALID_PARAMS, e))?;
    Ok(match call(&args) {
        // Contracts that do not compile are the answer of the tool, not a failure of it.
        Ok(doc) => json!({
            "content": [{ "type": "text", "text": doc.to_string() }],
            "structuredContent": doc,
            "isError": false,
        }),
        Err(why) => json!({ "content": [{ "type": "text", "text": why }], "isError": true }),
    })
}

/// The command line of a tool call. A value is always joined to its option or placed after `--`,
/// so none is ever read as an option.
fn command_line(name: &str, arguments: &Value) -> Result<Vec<String>, String> {
    let known: &[(&str, Kind)] = match name {
        "check" => &[
            ("impl", Kind::Flag("--impl")),
            ("strict", Kind::Flag("--strict")),
            ("paths", Kind::Rest),
        ],
        "context" => &[("packages", Kind::Text("--package"))],
        "impact" => &[
            ("against", Kind::Text("--against")),
            ("offline", Kind::Flag("--offline")),
        ],
        "generate" => &[
            ("dry_run", Kind::Flag("--dry-run")),
            ("stubs", Kind::Flag("--stubs")),
            ("accept_breaking", Kind::Flag("--accept-breaking")),
            ("target", Kind::Rest),
        ],
        _ => return Err(format!("unknown tool `{name}`")),
    };
    let empty = serde_json::Map::new();
    let given = match arguments.as_object() {
        Some(o) => o,
        None if arguments.is_null() => &empty,
        None => return Err("`arguments` must be an object".into()),
    };
    if let Some(other) = given.keys().find(|k| known.iter().all(|(n, _)| n != k)) {
        return Err(format!("`{name}` has no argument `{other}`"));
    }
    let mut out = vec![name.to_string()];
    for (key, kind) in known {
        let Some(value) = given.get(*key) else {
            continue;
        };
        kind.push(key, value, &mut out)?;
    }
    Ok(out)
}

/// How an argument of a tool becomes part of the command line.
enum Kind {
    Flag(&'static str),
    Text(&'static str),
    /// Positional: last, after `--`.
    Rest,
}

impl Kind {
    fn push(&self, key: &str, value: &Value, out: &mut Vec<String>) -> Result<(), String> {
        match self {
            Kind::Flag(option) => match value.as_bool() {
                Some(true) => out.push((*option).to_string()),
                Some(false) => {}
                None => return Err(format!("`{key}` must be true or false")),
            },
            Kind::Text(option) => {
                out.extend(texts(key, value)?.iter().map(|t| format!("{option}={t}")));
            }
            Kind::Rest => {
                out.push("--".to_string());
                out.extend(texts(key, value)?);
            }
        }
        Ok(())
    }
}

/// A string, or an array of strings.
fn texts(key: &str, value: &Value) -> Result<Vec<String>, String> {
    let one = |v: &Value| v.as_str().map(str::to_string);
    let all = match value.as_array() {
        Some(items) => items.iter().map(one).collect(),
        None => one(value).map(|t| vec![t]),
    };
    all.ok_or_else(|| format!("`{key}` must be text"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers with the command line as the document.
    fn reply(message: &Value) -> Option<Value> {
        answer(&message.to_string(), &|args| Ok(json!(args)))
    }

    fn called(name: &str, arguments: Value) -> Value {
        let params = json!({ "name": name, "arguments": arguments });
        reply(&json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": params}))
            .unwrap()
    }

    #[test]
    fn the_client_chooses_a_known_version_or_gets_the_newest() {
        let ask = |v: &str| {
            let params = json!({ "protocolVersion": v });
            let m = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params});
            reply(&m).unwrap()["result"]["protocolVersion"].clone()
        };
        assert_eq!(ask("2024-11-05"), "2024-11-05");
        assert_eq!(ask("1999-01-01"), VERSIONS[0]);
    }

    #[test]
    fn arguments_become_options_and_never_the_other_way_round() {
        let line = |name, a| called(name, a)["result"]["structuredContent"].clone();
        assert_eq!(
            line(
                "check",
                json!({"impl": true, "strict": false, "paths": ["--force", "a.veld"]})
            ),
            json!(["check", "--impl", "--", "--force", "a.veld"])
        );
        assert_eq!(
            line("generate", json!({"target": "--force", "stubs": true})),
            json!(["generate", "--stubs", "--", "--force"])
        );
        assert_eq!(
            line("impact", json!({"against": "-x"})),
            json!(["impact", "--against=-x"])
        );
        assert_eq!(line("context", Value::Null), json!(["context"]));
    }

    #[test]
    fn wrong_calls_are_errors_of_the_protocol() {
        let code = |v: Value| v["error"]["code"].as_i64().unwrap();
        assert_eq!(
            code(called("generate", json!({"force": true}))),
            INVALID_PARAMS
        );
        assert_eq!(
            code(called("generate", json!({"stubs": "yes"}))),
            INVALID_PARAMS
        );
        assert_eq!(code(called("clean", json!({}))), INVALID_PARAMS);
        let m = json!({"jsonrpc": "2.0", "id": 1, "method": "resources/list"});
        assert_eq!(code(reply(&m).unwrap()), METHOD_NOT_FOUND);
        let none = |_: &[String]| Err(String::new());
        assert_eq!(code(answer("{", &none).unwrap()), PARSE_ERROR);
        assert_eq!(code(answer("{\"id\": 1}", &none).unwrap()), INVALID_REQUEST);
    }

    #[test]
    fn a_notification_gets_no_reply() {
        let m = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        assert_eq!(reply(&m), None);
        assert_eq!(answer("  ", &|_| Err(String::new())), None);
    }
}
