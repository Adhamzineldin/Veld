//! Scripted LSP sessions that drive the server in-process over `Connection::memory()`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::Path;
use std::thread::JoinHandle;
use std::time::Duration;

use lsp_server::{Connection, Message, Notification, Request, RequestId};
use serde_json::{Value, json};

// The contracts are small on purpose, so the lint rules about completeness are off.
const TOML: &str = "[workspace]\nname = \"shop\"\nmembers = [\"iam\", \"app\"]\n[lint]\nunused-model = \"off\"\nmissing-description = \"off\"\nauth-required = \"off\"\n";
const IAM_TOML: &str = "[service]\ncontracts = \".\"\n";
const APP_TOML: &str = "[service]\ncontracts = \".\"\nconsumes = [\"iam\"]\n";
const USERS: &str = "/// A registered user.\nmodel User {\n  id: uuid\n  name: string\n}\n\nenum Role { admin, guest }\n";
const ORDERS: &str = "use iam:users.{User}\n\nmodel Order {\n  owner: User\n  note?: string\n}\n\nservice Orders at \"/orders\" {\n  /// Fetch one order.\n  get \"/{id}\" getOrder(id: uuid) -> Order | NotFound\n}\n";

struct Client {
    conn: Connection,
    next: i32,
    notes: Vec<Notification>,
    server: Option<JoinHandle<()>>,
}

impl Client {
    fn start(root: &Path) -> Client {
        Client::start_with(&[root], json!({}))
    }

    fn start_with(folders: &[&Path], capabilities: Value) -> Client {
        let client = Client::start_before_initialized(folders, capabilities);
        client.notify("initialized", json!({}));
        client
    }

    fn start_before_initialized(folders: &[&Path], capabilities: Value) -> Client {
        let (server_conn, conn) = Connection::memory();
        let server = std::thread::spawn(move || {
            let _ = veld_lsp::serve(&server_conn);
        });
        let mut c = Client {
            conn,
            next: 0,
            notes: Vec::new(),
            server: Some(server),
        };
        let init = c.request(
            "initialize",
            json!({"processId": null, "capabilities": capabilities,
                   "rootUri": folders.first().map(|f| uri(f)),
                   "workspaceFolders": folders.iter().map(|f| folder(f)).collect::<Vec<_>>()}),
        );
        assert!(
            init["capabilities"]["renameProvider"]["prepareProvider"]
                .as_bool()
                .unwrap()
        );
        assert_eq!(init["serverInfo"]["name"], "veld");
        c
    }

    fn send(&self, m: Message) {
        self.conn.sender.send(m).unwrap();
    }

    fn notify(&self, method: &str, params: Value) {
        self.send(Message::Notification(Notification::new(
            method.into(),
            params,
        )));
    }

    fn recv(&self) -> Message {
        self.conn
            .receiver
            .recv_timeout(Duration::from_secs(20))
            .expect("the server answered in time")
    }

    fn request_raw(&mut self, method: &str, params: Value) -> lsp_server::Response {
        self.next += 1;
        let id = RequestId::from(self.next);
        self.send(Message::Request(Request::new(
            id.clone(),
            method.into(),
            params,
        )));
        loop {
            match self.recv() {
                Message::Response(r) if r.id == id => return r,
                Message::Notification(n) => self.notes.push(n),
                Message::Request(_) | Message::Response(_) => {}
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params);
        assert!(r.error.is_none(), "{method}: {:?}", r.error);
        r.result.unwrap_or(Value::Null)
    }

    /// The next `publishDiagnostics` for `uri` that satisfies `pred`.
    fn diagnostics(&mut self, uri: &str, pred: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        loop {
            let found = self.notes.iter().position(|n| {
                n.method == "textDocument/publishDiagnostics"
                    && n.params["uri"] == uri
                    && pred(n.params["diagnostics"].as_array().unwrap())
            });
            if let Some(i) = found {
                let n = self.notes.remove(i);
                return n.params["diagnostics"].as_array().unwrap().clone();
            }
            match self.recv() {
                Message::Notification(n) => self.notes.push(n),
                other @ (Message::Request(_) | Message::Response(_)) => {
                    panic!("unexpected message {other:?}")
                }
            }
        }
    }

    fn open(&self, uri: &str, text: &str) {
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": uri, "languageId": "veld", "version": 1, "text": text}}),
        );
    }

    fn change(&self, uri: &str, version: i32, text: &str) {
        self.notify(
            "textDocument/didChange",
            json!({"textDocument": {"uri": uri, "version": version}, "contentChanges": [{"text": text}]}),
        );
    }

    fn at(&mut self, method: &str, uri: &str, line: u32, character: u32) -> Value {
        self.request(
            method,
            json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": character}}),
        )
    }

    fn references(&mut self, uri: &str, line: u32, character: u32, with_decl: bool) -> Value {
        self.request(
            "textDocument/references",
            json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": character},
                   "context": {"includeDeclaration": with_decl}}),
        )
    }

    fn rename(&mut self, uri: &str, line: u32, character: u32) -> lsp_server::Response {
        self.request_raw(
            "textDocument/rename",
            json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": character},
                   "newName": "quantity"}),
        )
    }

    fn shutdown(mut self) {
        assert_eq!(self.request("shutdown", Value::Null), Value::Null);
        self.notify("exit", Value::Null);
        self.server.take().unwrap().join().unwrap();
    }
}

fn folder(p: &Path) -> Value {
    json!({"uri": uri(p), "name": "w"})
}

fn uri(p: &Path) -> String {
    veld_lsp::uri::path_to_uri(p).unwrap().as_str().to_string()
}

fn location(uri: &str, line: u32, start: u32, end: u32) -> Value {
    json!({"uri": uri, "range": {"start": {"line": line, "character": start},
                                "end": {"line": line, "character": end}}})
}

fn assert_locations(actual: &Value, expected: &[Value]) {
    let sort = |mut locations: Vec<Value>| {
        locations.sort_by_cached_key(|loc| {
            let start = &loc["range"]["start"];
            (
                loc["uri"].as_str().unwrap().to_owned(),
                start["line"].as_u64().unwrap(),
                start["character"].as_u64().unwrap(),
            )
        });
        locations
    };
    assert_eq!(
        sort(actual.as_array().unwrap().clone()),
        sort(expected.to_vec())
    );
}

fn assert_rename_refused(response: lsp_server::Response, reason: &str) {
    assert!(response.result.is_none(), "{response:?}");
    let error = response
        .error
        .expect("rename refusal must be a request error");
    assert_eq!(error.code, -32803);
    assert_eq!(error.message, reason);
}

fn project() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    for (p, t) in [
        ("veld.toml", TOML),
        ("iam/veld.toml", IAM_TOML),
        ("app/veld.toml", APP_TOML),
        ("iam/users.veld", USERS),
        ("app/orders.veld", ORDERS),
    ] {
        let path = tmp.path().join(p);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, t).unwrap();
    }
    tmp
}

fn code(d: &Value) -> &str {
    d["code"].as_str().unwrap()
}

fn is_empty(d: &[Value]) -> bool {
    d.is_empty()
}

fn not_empty(d: &[Value]) -> bool {
    !d.is_empty()
}

#[test]
fn diagnostics_appear_and_clear_while_editing() {
    let tmp = project();
    let mut c = Client::start(tmp.path());
    let orders = uri(&tmp.path().join("app/orders.veld"));
    let users = uri(&tmp.path().join("iam/users.veld"));
    // The workspace starts clean.
    c.open(&orders, ORDERS);
    assert!(c.diagnostics(&orders, is_empty).is_empty());

    let broken = ORDERS.replace("owner: User", "owner: Usr");
    c.change(&orders, 2, &broken);
    let d = c.diagnostics(&orders, not_empty);
    // The unknown name is an error; the import it no longer uses is a warning.
    let unknown = d.iter().find(|x| code(x) == "E0205").expect("E0205");
    assert_eq!(unknown["severity"], 1);
    assert_eq!(unknown["source"], "veld");
    assert_eq!(unknown["range"]["start"]["line"], 3);
    let unused = d.iter().find(|x| code(x) == "W0201").expect("W0201");
    assert_eq!(unused["severity"], 2);

    // An error in a second file is reported for that file, and clears when it is fixed.
    c.open(&users, &USERS.replace("name: string", "name: Missing"));
    let d = c.diagnostics(&users, not_empty);
    assert_eq!(code(&d[0]), "E0205");
    c.change(&users, 2, USERS);
    c.change(&orders, 3, ORDERS);
    assert!(c.diagnostics(&users, is_empty).is_empty());
    assert!(c.diagnostics(&orders, is_empty).is_empty());
    c.shutdown();
}

#[test]
fn hover_definition_references_and_symbols() {
    let tmp = project();
    let mut c = Client::start(tmp.path());
    let orders = uri(&tmp.path().join("app/orders.veld"));
    let users = uri(&tmp.path().join("iam/users.veld"));
    c.open(&orders, ORDERS);

    let h = c.at("textDocument/hover", &orders, 3, 10);
    let md = h["contents"]["value"].as_str().unwrap();
    assert!(
        md.contains("model User") && md.contains("A registered user.") && md.contains("sig: `"),
        "{md}"
    );

    let h = c.at("textDocument/hover", &orders, 9, 22);
    let md = h["contents"]["value"].as_str().unwrap();
    assert!(
        md.contains("`GET /orders/{id}`")
            && md.contains("404 NotFound")
            && md.contains("Fetch one order."),
        "{md}"
    );

    // Across packages: the type use, the import and the module path all lead to the user file.
    for (line, col) in [(3, 10), (0, 18), (0, 10)] {
        let d = c.at("textDocument/definition", &orders, line, col);
        assert_eq!(d["uri"], users, "{line}:{col}");
    }
    assert_eq!(
        c.at("textDocument/definition", &orders, 0, 18)["range"]["start"]["line"],
        1
    );

    assert_locations(
        &c.references(&orders, 3, 10, true),
        &[
            location(&orders, 0, 15, 19),
            location(&orders, 3, 9, 13),
            location(&users, 1, 6, 10),
        ],
    );

    let syms = c.request(
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": orders}}),
    );
    let names: Vec<_> = syms
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Order", "Orders"]);
    let toks = c.request(
        "textDocument/semanticTokens/full",
        json!({"textDocument": {"uri": orders}}),
    );
    assert!(!toks["data"].as_array().unwrap().is_empty());
    c.shutdown();
}

#[test]
fn rule_field_references_follow_inheritance_and_unsaved_edits() {
    let tmp = project();
    let limits = tmp.path().join("iam/limits.veld");
    let child = tmp.path().join("app/child.veld");
    let limit_text = "model Limit {\n  amount: int\n  rule positive: amount > 0\n}\n";
    let child_text = r#"use iam:limits.{Limit}

model Child extends Limit {
  rule bounded: amount < 100
}

model Holder {
  child: Child
  rule enough: len("😀") == 1 && child.amount > 1 && child.amount < 100
}

model Other {
  amount: int
  rule otherPositive: amount > 0
}
"#;
    fs::write(&limits, limit_text).unwrap();
    fs::write(&child, child_text).unwrap();
    let (limits, child) = (uri(&limits), uri(&child));
    let mut c = Client::start(tmp.path());
    c.open(&limits, limit_text);
    c.open(&child, child_text);
    assert_eq!(c.diagnostics(&limits, |_| true), Vec::<Value>::new());
    assert_eq!(c.diagnostics(&child, |_| true), Vec::<Value>::new());

    let declaration = location(&limits, 1, 2, 8);
    let uses = [
        location(&limits, 2, 17, 23),
        location(&child, 3, 16, 22),
        location(&child, 8, 39, 45),
        location(&child, 8, 59, 65),
    ];
    let cursors = [
        (&limits, 2, 18),
        (&child, 3, 17),
        (&child, 8, 40),
        (&child, 8, 60),
    ];
    for (uri, line, col) in cursors {
        assert_eq!(c.at("textDocument/definition", uri, line, col), declaration);
    }

    let from_declaration = c.references(&limits, 1, 3, false);
    assert_locations(&from_declaration, &uses);
    let with_declaration = c.references(&limits, 1, 3, true);
    let mut expected = uses.to_vec();
    expected.push(declaration.clone());
    assert_locations(&with_declaration, &expected);
    for (uri, line, col) in cursors {
        assert_eq!(c.references(uri, line, col, false), from_declaration);
        assert_eq!(c.references(uri, line, col, true), with_declaration);
    }
    assert_locations(
        &c.references(&child, 12, 3, false),
        &[location(&child, 13, 22, 28)],
    );

    // Renaming from the declaration or from any use edits exactly what the references list.
    let assert_renamed = |c: &mut Client, uri: &str, line: u32, col: u32, expected: &[Value]| {
        let response = c.rename(uri, line, col);
        let result = response.result.expect("a field can be renamed");
        let edited: Vec<Value> = result["changes"]
            .as_object()
            .unwrap()
            .iter()
            .flat_map(|(uri, edits)| {
                let edits = edits.as_array().unwrap().iter();
                edits.map(move |e| json!({"uri": uri, "range": e["range"]}))
            })
            .collect();
        assert_locations(&json!(edited), expected);
    };
    assert_renamed(&mut c, &limits, 1, 3, &expected);
    for (uri, line, col) in cursors {
        assert_renamed(&mut c, uri, line, col, &expected);
    }

    let orders = uri(&tmp.path().join("app/orders.veld"));
    assert_locations(&c.references(&orders, 4, 3, false), &[]);

    let edited = child_text.replace(" && child.amount < 100", "");
    c.change(&child, 2, &edited);
    assert_locations(&c.references(&limits, 1, 3, false), &uses[..3]);
    c.change(&limits, 2, &format!("\n{limit_text}"));
    assert_eq!(
        c.at("textDocument/definition", &child, 3, 17),
        location(&limits, 2, 2, 8)
    );
    // The rename follows the unsaved text: everything in `limits` is one line further down.
    let moved = [
        location(&limits, 2, 2, 8),
        location(&limits, 3, 17, 23),
        uses[1].clone(),
        uses[2].clone(),
    ];
    assert_renamed(&mut c, &limits, 2, 3, &moved);
    c.shutdown();
}

#[test]
fn completion_offers_auto_import_edits() {
    let tmp = project();
    let mut c = Client::start(tmp.path());
    let uri = uri(&tmp.path().join("app/extra.veld"));
    c.open(&uri, "model Extra {\n  who: Us\n}\n");
    let items = c.at("textDocument/completion", &uri, 1, 9);
    let user = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["label"] == "User")
        .expect("User is offered");
    let edit = &user["additionalTextEdits"][0];
    assert_eq!(edit["newText"], "use iam:users.{User}\n\n");
    assert_eq!(edit["range"]["start"], json!({"line": 0, "character": 0}));
    let labels: Vec<_> = items
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["label"].as_str().unwrap())
        .collect();
    assert!(labels.contains(&"string") && labels.contains(&"Role"));
    // Keywords at the top level, annotations after `@`.
    c.change(&uri, 2, "mo");
    let kw = c.at("textDocument/completion", &uri, 0, 2);
    assert!(kw.as_array().unwrap().iter().any(|i| i["label"] == "model"));
    c.change(&uri, 3, "model A {\n  x: int @\n}\n");
    let an = c.at("textDocument/completion", &uri, 1, 10);
    let min = an
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["label"] == "min")
        .unwrap();
    assert_eq!(min["insertText"], "min(${1:n})");
    c.shutdown();
}

#[test]
fn rename_edits_several_files_and_refuses_reserved_words() {
    let tmp = project();
    let mut c = Client::start(tmp.path());
    let users = uri(&tmp.path().join("iam/users.veld"));
    let orders = uri(&tmp.path().join("app/orders.veld"));
    c.open(&users, USERS);
    let prep = c.at("textDocument/prepareRename", &users, 1, 8);
    assert_eq!(prep["placeholder"], "User");
    let edit = c.request(
        "textDocument/rename",
        json!({"textDocument": {"uri": users}, "position": {"line": 1, "character": 8}, "newName": "Account"}),
    );
    let changes = edit["changes"].as_object().unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[&orders].as_array().unwrap().len(), 2);
    assert_eq!(changes[&users].as_array().unwrap().len(), 1);
    let bad = c.request_raw(
        "textDocument/rename",
        json!({"textDocument": {"uri": users}, "position": {"line": 1, "character": 8}, "newName": "model"}),
    );
    assert!(bad.error.unwrap().message.contains("reserved"));
    c.shutdown();
}

#[test]
fn a_rename_that_would_miss_a_use_is_refused_over_the_protocol() {
    let tmp = project();
    let mut c = Client::start(tmp.path());
    let users = uri(&tmp.path().join("iam/users.veld"));
    let orders = uri(&tmp.path().join("app/orders.veld"));
    let rename = |c: &mut Client, uri: &str, line: u32, col: u32, new: &str| {
        c.request_raw(
            "textDocument/rename",
            json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": col}, "newName": new}),
        )
    };
    // `getOrder` can be renamed until an unsaved line that does not parse names it.
    assert!(rename(&mut c, &orders, 9, 15, "fetch").error.is_none());
    let called = format!("{ORDERS}\nexample \"one\" {{\n  getOrder getOrder\n}}\n");
    c.open(&orders, &called);
    let reason = "`getOrder` cannot be renamed: the use at orders.veld:14 would be left behind";
    assert_rename_refused(rename(&mut c, &orders, 9, 15, "fetch"), reason);
    let prepare = c.request_raw(
        "textDocument/prepareRename",
        json!({"textDocument": {"uri": orders}, "position": {"line": 9, "character": 15}}),
    );
    assert_rename_refused(prepare, reason);
    c.change(&orders, 2, ORDERS);
    // `Order` is free in the file of `User`, but not in the file that imports `User`.
    assert_rename_refused(
        rename(&mut c, &users, 1, 8, "Order"),
        "`Order` already exists here",
    );
    c.shutdown();
}

#[test]
fn formatting_returns_a_full_document_edit() {
    let tmp = project();
    let mut c = Client::start(tmp.path());
    let users = uri(&tmp.path().join("iam/users.veld"));
    c.open(&users, "model   User{id:uuid}\n");
    let opts = json!({"tabSize": 2, "insertSpaces": true});
    let edits = c.request(
        "textDocument/formatting",
        json!({"textDocument": {"uri": users}, "options": opts}),
    );
    let edits = edits.as_array().unwrap();
    assert_eq!(edits.len(), 1);
    assert!(
        edits[0]["newText"]
            .as_str()
            .unwrap()
            .starts_with("model User {\n  id: uuid\n}")
    );
    c.change(&users, 2, "model User {\n  id: uuid\n}\n");
    let edits = c.request(
        "textDocument/formatting",
        json!({"textDocument": {"uri": users}, "options": opts}),
    );
    assert!(edits.as_array().unwrap().is_empty());
    c.shutdown();
}

#[test]
fn unknown_requests_fail_cleanly_and_the_server_keeps_serving() {
    let tmp = project();
    let mut c = Client::start(tmp.path());
    let r = c.request_raw("textDocument/nope", json!({}));
    assert!(r.error.is_some());
    let missing = uri(&tmp.path().join("nowhere/none.veld"));
    assert_eq!(c.at("textDocument/hover", &missing, 0, 0), Value::Null);
    c.shutdown();
}

#[test]
fn hover_shows_the_full_path_with_the_project_and_service_prefix() {
    let tmp = tempfile::tempdir().unwrap();
    let toml = "[workspace]\nname = \"shop\"\nprefix = \"/api\"\nmembers = [\"app\"]\n";
    let app_toml = "[service]\ncontracts = \".\"\nprefix = \"/v1\"\n";
    let orders = "model Order {\n  id: uuid\n}\n\nservice Orders at \"/orders\" {\n  get \"/{id}\" getOrder(id: uuid) -> Order\n}\n";
    for (p, t) in [
        ("veld.toml", toml),
        ("app/veld.toml", app_toml),
        ("app/orders.veld", orders),
    ] {
        let path = tmp.path().join(p);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, t).unwrap();
    }
    let mut c = Client::start(tmp.path());
    let file = uri(&tmp.path().join("app/orders.veld"));
    c.open(&file, orders);
    let h = c.at("textDocument/hover", &file, 5, 18);
    let md = h["contents"]["value"].as_str().unwrap();
    assert!(
        md.contains("`GET /api/v1/orders/{id}`"),
        "the hover shows the full route: {md}"
    );
    c.shutdown();
}

#[test]
fn quick_fixes_are_the_compilers_fix_its() {
    let tmp = project();
    let mut c = Client::start(tmp.path());
    let uri = uri(&tmp.path().join("app/extra.veld"));
    let text = "use iam:users.{Role, User}\n\nmodel Extra {\n  who: Usr\n  role: Role\n}\n";
    c.open(&uri, text);
    let actions = |c: &mut Client, line: u32, only: Value| {
        c.request(
            "textDocument/codeAction",
            json!({"textDocument": {"uri": uri},
                   "range": {"start": {"line": line, "character": 8}, "end": {"line": line, "character": 8}},
                   "context": {"diagnostics": [], "only": only}}),
        )
    };
    let found = actions(&mut c, 3, json!(["quickfix"]));
    let first = &found[0];
    assert_eq!(first["title"], "replace `Usr` with `User`");
    assert_eq!(first["kind"], "quickfix");
    assert_eq!(first["diagnostics"][0]["code"], "E0205");
    // The only fix, and still a guess: an editor must not apply it without being asked.
    assert_eq!(first["isPreferred"], false);
    let edit = &first["edit"]["changes"][&uri][0];
    assert_eq!(edit["newText"], "User");
    assert_eq!(edit["range"]["start"], json!({"line": 3, "character": 7}));
    // Another line, or another kind of action, has none.
    assert_eq!(actions(&mut c, 4, Value::Null), json!([]));
    assert_eq!(actions(&mut c, 3, json!(["refactor"])), json!([]));
    c.shutdown();
}

#[test]
fn every_folder_is_its_own_project() {
    let tmp = tempfile::tempdir().unwrap();
    let toml = "[service]\nname = \"s\"\n[lint]\nunused-model = \"off\"\n";
    let strict = "[service]\nname = \"s\"\n";
    // The same names in both, and a problem in the second that no one has opened.
    let (one, two) = (tmp.path().join("one"), tmp.path().join("two"));
    write(&one, &[("veld.toml", toml), ("contracts/a.veld", SAME)]);
    let broken = SAME.replace("uuid", "uid");
    write(&two, &[("veld.toml", toml), ("contracts/a.veld", &broken)]);
    let (a, b) = (
        uri(&one.join("contracts/a.veld")),
        uri(&two.join("contracts/a.veld")),
    );
    let mut c = Client::start_with(&[&one, &two], json!({}));
    assert_eq!(code(&c.diagnostics(&b, not_empty)[0]), "E0205");

    // An unsaved change of one project is not seen by the other.
    c.open(&a, &SAME.replace("Same", "Other"));
    let names = |c: &mut Client, query: &str| -> Vec<(String, String)> {
        let found = c.request("workspace/symbol", json!({"query": query}));
        let text = |v: &Value| v.as_str().unwrap().to_owned();
        let found = found.as_array().unwrap().iter();
        found
            .map(|s| (text(&s["name"]), text(&s["location"]["uri"])))
            .collect()
    };
    assert_eq!(names(&mut c, "same"), [("Same".to_owned(), b.clone())]);
    assert_eq!(names(&mut c, "OTH"), [("Other".to_owned(), a.clone())]);

    // The config of one has no say in the other.
    fs::write(two.join("contracts/a.veld"), SAME).unwrap();
    fs::write(two.join("veld.toml"), strict).unwrap();
    let changed = json!({"changes": [{"uri": uri(&two.join("veld.toml")), "type": 2}]});
    c.notify("workspace/didChangeWatchedFiles", changed);
    assert_eq!(
        code(&c.diagnostics(&b, |d| d.iter().any(|x| code(x) == "L0001"))[0]),
        "L0001"
    );

    // A removed folder takes its problems with it, and brings them back.
    let change =
        |added: Value, removed: Value| json!({"event": {"added": added, "removed": removed}});
    c.notify(
        "workspace/didChangeWorkspaceFolders",
        change(json!([]), json!([folder(&two)])),
    );
    assert!(c.diagnostics(&b, is_empty).is_empty());
    assert_eq!(names(&mut c, "same"), []);
    c.notify(
        "workspace/didChangeWorkspaceFolders",
        change(json!([folder(&two)]), json!([])),
    );
    c.diagnostics(&b, not_empty);
    c.shutdown();
}

const SAME: &str = "/// The same in two projects.\nmodel Same {\n  id: uuid\n}\n";

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

#[test]
fn workspace_symbols_find_members_and_put_the_nearest_first() {
    let tmp = project();
    let mut c = Client::start(tmp.path());
    let users = uri(&tmp.path().join("iam/users.veld"));
    let found = c.request("workspace/symbol", json!({"query": "user"}));
    assert_eq!(found[0]["name"], "User");
    assert_eq!(found[0]["location"]["uri"], users.as_str());
    let field = c.request("workspace/symbol", json!({"query": "owner"}));
    assert_eq!(field[0]["containerName"], "Order");
    // Nothing of the prelude, which has no file.
    let all = c.request("workspace/symbol", json!({"query": ""}));
    let all = all.as_array().unwrap();
    assert!(
        all.iter()
            .all(|s| s["location"]["uri"].as_str().unwrap().ends_with(".veld"))
    );
    assert!(all.iter().any(|s| s["name"] == "Orders"));
    assert!(all.iter().all(|s| s["containerName"].is_null()));
    c.shutdown();
}

#[test]
fn unknown_requests_and_bad_parameters_have_their_own_errors() {
    let tmp = project();
    let mut c = Client::start(tmp.path());
    let error = |r: lsp_server::Response| r.error.unwrap().code;
    let unknown = c.request_raw("textDocument/documentColor", json!({}));
    assert_eq!(error(unknown), -32601);
    let bad = c.request_raw("textDocument/hover", json!({"position": 1}));
    assert_eq!(error(bad), -32602);
    // The session goes on.
    let orders = uri(&tmp.path().join("app/orders.veld"));
    assert!(!c.at("textDocument/hover", &orders, 3, 10).is_null());
    c.shutdown();
}

#[test]
fn edits_name_the_version_they_are_for_when_the_client_takes_it() {
    let tmp = project();
    let capabilities = json!({"workspace": {
        "workspaceEdit": {"documentChanges": true},
        "didChangeWatchedFiles": {"dynamicRegistration": true},
    }});
    let mut c = Client::start_with(&[tmp.path()], capabilities);
    // The server asks to be told about files that change on the disk.
    let Message::Request(asked) = c.recv() else {
        panic!("a registration");
    };
    assert_eq!(asked.method, "client/registerCapability");
    let watched = asked.params["registrations"][0]["registerOptions"].to_string();
    assert!(watched.contains("**/*.veld"), "{watched}");

    let (users, orders) = (
        uri(&tmp.path().join("iam/users.veld")),
        uri(&tmp.path().join("app/orders.veld")),
    );
    c.open(&orders, ORDERS);
    c.change(&orders, 7, ORDERS);
    let line = USERS
        .lines()
        .position(|l| l.contains("model User"))
        .unwrap();
    let column = USERS.lines().nth(line).unwrap().find("User").unwrap();
    let edit = c.request(
        "textDocument/rename",
        json!({"textDocument": {"uri": users}, "newName": "Person",
               "position": {"line": line, "character": column}}),
    );
    assert!(edit["changes"].is_null());
    let files = edit["documentChanges"].as_array().unwrap().iter();
    let versions: Vec<_> = files
        .map(|f| {
            (
                f["textDocument"]["uri"].clone(),
                f["textDocument"]["version"].clone(),
            )
        })
        .collect();
    let expected = [(json!(orders), json!(7)), (json!(users), Value::Null)];
    assert_eq!(versions, expected);
    c.shutdown();
}

#[test]
fn moving_a_contracts_root_refuses_rename_until_ownership_is_known() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let lib_config = "[library]\nname = \"lib\"\ncontracts = \"../../one/shared\"\n";
    for (relative, text) in [
        (
            "one/veld.toml",
            "[library]\nname = \"one\"\ncontracts = \".\"\n",
        ),
        ("one/shared/money.veld", "model Money {\n  n: int\n}\n"),
        ("one/unrelated.veld", "model Independent {\n  n: int\n}\n"),
        (
            "two/veld.toml",
            "[workspace]\nname = \"w\"\nmembers = [\"app\", \"lib\"]\n",
        ),
        (
            "two/app/veld.toml",
            "[library]\nname = \"app\"\ncontracts = \".\"\n",
        ),
        (
            "two/app/a.veld",
            "use lib:money.{Money}\nmodel A {\n  m: Money\n}\n",
        ),
        ("two/lib/veld.toml", lib_config),
    ] {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    let mut c = Client::start_with(
        &[root],
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );
    let Message::Request(watch) = c.recv() else {
        panic!("the server did not register its file watchers");
    };
    assert_eq!(watch.method, "client/registerCapability");
    assert!(
        watch.params["registrations"][0]["registerOptions"]["watchers"]
            .as_array()
            .unwrap()
            .contains(&json!({"globPattern": "**", "kind": 5}))
    );
    c.send(Message::Response(lsp_server::Response::new_ok(
        watch.id,
        Value::Null,
    )));

    let old = root.join("one/shared");
    let new = root.join("one/common");
    fs::rename(&old, &new).unwrap();
    c.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": uri(&old), "type": 3}, {"uri": uri(&new), "type": 1}]}),
    );
    let moved = uri(&new.join("money.veld"));
    let position = json!({"textDocument": {"uri": moved}, "position": {"line": 0, "character": 7}});
    let prepared = c.request_raw("textDocument/prepareRename", position);
    let rename = c.rename(&moved, 0, 7);
    for response in [prepared, rename] {
        assert!(response.result.is_none());
        let error = response.error.unwrap();
        assert_eq!(error.code, -32803);
        assert!(error.message.contains("two/veld.toml"), "{error:?}");
    }

    let independent = uri(&root.join("one/unrelated.veld"));
    assert!(c.rename(&independent, 0, 7).result.is_some());

    let config = root.join("two/lib/veld.toml");
    fs::write(&config, lib_config.replace("/shared", "/common")).unwrap();
    c.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": uri(&config), "type": 2}]}),
    );
    assert_eq!(
        c.at(
            "textDocument/definition",
            &uri(&root.join("two/app/a.veld")),
            2,
            5
        )["uri"],
        moved,
    );
    c.shutdown();
}

#[test]
fn a_document_opened_before_initialized_keeps_its_unsaved_text() {
    let tmp = project();
    let mut client = Client::start_before_initialized(&[tmp.path()], json!({}));
    let path = uri(&tmp.path().join("app/orders.veld"));
    let unsaved = ORDERS
        .replace("model Order {", "model Draft {")
        .replace("-> Order", "-> Draft");
    client.open(&path, &unsaved);
    client.notify("initialized", json!({}));
    let symbols = client.request(
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": path}}),
    );
    assert!(
        symbols
            .as_array()
            .unwrap()
            .iter()
            .any(|symbol| symbol["name"] == "Draft")
    );
    client.shutdown();
}
