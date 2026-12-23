//! The CLI as an agent uses it: `--format json`, fix-its, `context`, `guard`, `impact` and the
//! Markdown diff (`spec/agent-cli.md`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::Path;
use std::process::Command;

use common::{tree, veld, write, write_mutual_workspace};
use serde_json::Value;
use tempfile::{TempDir, tempdir};

const TOML: &str = "[service]\nname = \"shop\"\n\n[client]\nname = \"web\"\nemitter = \"typescript\"\nout = \"web/api\"\n";
const SHARED: &str = "/// A room.\nmodel Room {\n  id: uuid\n}\n";
const GOOD: &str = "use shared.{Room}\n\nmodel Booking {\n  id: uuid\n  room: Room\n}\n\nservice Bookings at \"/bookings\" {\n  get \"/{id}\" getBooking(id: uuid) -> Booking\n}\n";

fn project(contract: &str) -> TempDir {
    let tmp = tempdir().unwrap();
    write(tmp.path(), "veld.toml", TOML);
    write(tmp.path(), "contracts/shared.veld", SHARED);
    write(tmp.path(), "contracts/bookings.veld", contract);
    tmp
}

/// Runs `veld <args> --format json`: the exit code and the one document on stdout.
fn json(dir: &Path, args: &[&str]) -> (i32, Value) {
    let out = veld(dir)
        .args(args)
        .args(["--format", "json"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let doc: Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}):\n{text}"));
    let code = out.status.code().unwrap();
    assert_eq!(doc["schema"], "veld.cli/1");
    assert_eq!(doc["exit_code"], code);
    assert_eq!(doc["ok"], code == 0);
    (code, doc)
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "core.autocrlf=false", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(status.status.success(), "git {args:?}: {status:?}");
}

fn commit_all(dir: &Path) {
    git(dir, &["init", "-q"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "base"]);
}

// ---- diagnostics and fix-its -------------------------------------------------------------

/// What an agent does with the document: apply the first fix of the first diagnostic that has
/// one, by byte offsets, refusing text that is not the text it was promised.
fn apply_first_fix(dir: &Path, doc: &Value) -> bool {
    let diagnostics = doc["diagnostics"].as_array().unwrap();
    let Some(fix) = diagnostics.iter().find_map(|d| d["fixes"].get(0)) else {
        return false;
    };
    let mut edits: Vec<&Value> = fix["edits"].as_array().unwrap().iter().collect();
    edits.sort_by_key(|e| std::cmp::Reverse(e["range"]["start"]["offset"].as_u64()));
    for e in edits {
        let path = dir.join(e["file"].as_str().unwrap());
        let mut text = std::fs::read_to_string(&path).unwrap();
        let at = |end: &str| usize::try_from(e["range"][end]["offset"].as_u64().unwrap()).unwrap();
        let range = at("start")..at("end");
        assert_eq!(&text[range.clone()], e["old_text"].as_str().unwrap());
        text.replace_range(range, e["new_text"].as_str().unwrap());
        std::fs::write(&path, text).unwrap();
    }
    true
}

/// The gate of phase A1: a broken contract is repaired from the JSON alone.
#[test]
fn a_broken_contract_is_repaired_from_the_json_alone() {
    let broken = GOOD
        .replace("use shared.{Room}\n\n", "")
        .replace("-> Booking", "-> Bokking");
    let tmp = project(&broken);
    let mut rounds = 0;
    while json(tmp.path(), &["check"]).0 != 0 {
        rounds += 1;
        assert!(rounds < 5, "no progress");
        let (_, doc) = json(tmp.path(), &["check"]);
        assert!(apply_first_fix(tmp.path(), &doc), "no fix in {doc:#}");
    }
    assert_eq!(rounds, 2);
    let fixed = std::fs::read_to_string(tmp.path().join("contracts/bookings.veld")).unwrap();
    assert_eq!(fixed, GOOD);
}

#[test]
fn a_diagnostic_has_the_real_file_a_range_and_its_fix() {
    let tmp = project(&GOOD.replace("room: Room", "room: Rom"));
    let (code, doc) = json(tmp.path(), &["check"]);
    assert_eq!(code, 1);
    assert_eq!(doc["command"], "check");
    let all = doc["diagnostics"].as_array().unwrap();
    let d = all.iter().find(|d| d["code"] == "E0205").unwrap();
    assert_eq!(d["severity"], "error");
    assert_eq!(d["file"], "contracts/bookings.veld");
    assert_eq!(d["range"]["start"]["line"], 5);
    assert_eq!(d["range"]["start"]["column"], 9);
    assert_eq!(d["help"], "did you mean `Room`?");
    assert_eq!(d["fixes"][0]["applicability"], "suggested");
    assert_eq!(d["fixes"][0]["edits"][0]["new_text"], "Room");
    assert_eq!(doc["result"], Value::Null);
}

#[test]
fn a_lint_finding_and_an_unused_import_are_diagnostics_too() {
    let unused = GOOD.replace("  room: Room\n", "");
    let tmp = project(&unused);
    let (code, doc) = json(tmp.path(), &["check"]);
    assert_eq!(code, 0);
    assert_eq!(doc["result"]["endpoints"], 1);
    let all = doc["diagnostics"].as_array().unwrap();
    let import = all.iter().find(|d| d["code"] == "W0201").unwrap();
    assert_eq!(import["fixes"][0]["applicability"], "safe");
    let lint = all.iter().find(|d| d["code"] != "W0201").unwrap();
    assert!(lint["file"].as_str().unwrap().starts_with("contracts/"));
    assert!(lint["range"]["start"]["offset"].is_u64(), "{lint:#}");
}

#[test]
fn errors_without_a_position_are_messages_and_every_command_answers_in_json() {
    let empty = tempdir().unwrap();
    let (code, doc) = json(empty.path(), &["check"]);
    assert_eq!(code, 1);
    assert_eq!(doc["messages"][0]["level"], "error");

    let tmp = project(GOOD);
    for args in [
        &["generate"][..],
        &["generate", "--check"],
        &["generate", "--dry-run", "--diff"],
        &["fmt", "--check"],
        &["test"],
        &["diff"],
        &["export", "openapi"],
        &["export", "ir"],
        &["check", "--graph"],
        &["clean", "--dry-run"],
        &["context"],
        &["guard"],
        &["doctor"],
    ] {
        let (code, doc) = json(tmp.path(), args);
        assert_eq!(code, 0, "{args:?}: {doc:#}");
        assert_eq!(doc["command"], args[0]);
    }
}

#[test]
fn a_command_without_an_end_refuses_json_and_markdown_is_for_diff() {
    let tmp = project(GOOD);
    let (code, doc) = json(tmp.path(), &["generate", "--watch"]);
    assert_eq!(code, 1);
    assert!(
        doc["messages"][0]["text"]
            .as_str()
            .unwrap()
            .contains("no end")
    );
    veld(tmp.path())
        .args(["check", "--format", "markdown"])
        .assert()
        .code(1);
}

#[test]
fn generate_reports_what_it_wrote_and_what_is_stale() {
    let tmp = project(GOOD);
    let (_, doc) = json(tmp.path(), &["generate"]);
    let target = &doc["result"]["targets"][0];
    assert_eq!(target["name"], "web");
    assert_eq!(target["out"], "web/api");
    assert!(target["created"].as_u64().unwrap() > 3);
    write(
        tmp.path(),
        "contracts/bookings.veld",
        &GOOD.replace("  id: uuid\n  room", "  id: uuid\n  note?: string\n  room"),
    );
    let (code, doc) = json(tmp.path(), &["generate", "--check"]);
    assert_eq!(code, 1);
    let stale = doc["result"]["targets"][0]["stale"].as_array().unwrap();
    assert!(stale.iter().any(|e| e["action"] == "update"), "{stale:?}");
}

// ---- context -----------------------------------------------------------------------------

#[test]
fn context_prints_the_contract_and_writes_nothing() {
    let tmp = project(GOOD);
    let before = tree(tmp.path());
    let out = veld(tmp.path()).arg("context").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("# shop (service)\n"), "{text}");
    assert!(text.contains("GET \"/bookings/{id}\" getBooking(id: uuid) -> 200 Booking"));
    assert!(text.contains("model Room { id: uuid }  // A room."));
    common::assert_same_tree(&before, &tree(tmp.path()), "context wrote something");
    let (_, doc) = json(tmp.path(), &["context"]);
    let endpoint = &doc["result"]["packages"][0]["services"][0]["endpoints"][0];
    assert_eq!(endpoint["name"], "getBooking");
}

#[test]
fn context_of_one_member() {
    let tmp = tempdir().unwrap();
    write_mutual_workspace(tmp.path());
    let out = veld(tmp.path())
        .args(["context", "-p", "orders"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("# orders (service)\nconsumes payments\n"),
        "{text}"
    );
    assert!(!text.contains("# payments"), "{text}");
}

// ---- guard -------------------------------------------------------------------------------

#[test]
fn guard_reports_an_edited_and_a_deleted_file_and_names_the_contract() {
    let tmp = project(GOOD);
    veld(tmp.path()).arg("generate").assert().success();
    veld(tmp.path()).arg("guard").assert().success();
    let files: Vec<String> = tree(&tmp.path().join("web/api")).into_keys().collect();
    let ts: Vec<&String> = files.iter().filter(|f| f.ends_with(".ts")).collect();
    let (edited, deleted) = (ts[0], ts[1]);
    write(tmp.path(), &format!("web/api/{edited}"), "// mine\n");
    std::fs::remove_file(tmp.path().join("web/api").join(deleted)).unwrap();
    let (code, doc) = json(tmp.path(), &["guard"]);
    assert_eq!(code, 1);
    let found = doc["result"]["violations"].as_array().unwrap();
    assert_eq!(found.len(), 2, "{doc:#}");
    let of = |reason: &str| found.iter().find(|v| v["reason"] == reason).unwrap();
    assert_eq!(of("edited")["path"], format!("web/api/{edited}"));
    assert_eq!(of("deleted")["path"], format!("web/api/{deleted}"));
    let hint = of("edited")["contract_hint"].as_str().unwrap();
    assert!(
        hint.contains("`contracts`") && hint.contains("veld generate"),
        "{hint}"
    );
}

#[test]
fn guard_rejects_a_path_before_it_is_edited_even_when_the_contract_is_broken() {
    let tmp = project(GOOD);
    veld(tmp.path()).arg("generate").assert().success();
    write(tmp.path(), "contracts/bookings.veld", "model {");
    write(tmp.path(), "web/app.ts", "// ours\n");
    let files: Vec<String> = tree(&tmp.path().join("web/api")).into_keys().collect();
    let generated = files.iter().find(|f| f.ends_with(".ts")).unwrap();
    veld(tmp.path())
        .args(["guard", "web/app.ts", "web/api/new-file.ts"])
        .assert()
        .success();
    veld(tmp.path())
        .args(["guard", &format!("web/api/{generated}")])
        .assert()
        .code(1);
}

#[test]
fn guard_staged_passes_a_regenerated_commit_and_rejects_a_hand_edit() {
    let tmp = project(GOOD);
    veld(tmp.path()).arg("generate").assert().success();
    commit_all(tmp.path());
    let changed = GOOD.replace("  id: uuid\n  room", "  id: uuid\n  note?: string\n  room");
    write(tmp.path(), "contracts/bookings.veld", &changed);
    veld(tmp.path()).arg("generate").assert().success();
    git(tmp.path(), &["add", "."]);
    let (code, doc) = json(tmp.path(), &["guard", "--staged"]);
    assert_eq!(code, 0, "{doc:#}");
    assert!(doc["result"]["checked"].as_u64().unwrap() > 0);

    let files: Vec<String> = tree(&tmp.path().join("web/api")).into_keys().collect();
    let generated = files.iter().find(|f| f.ends_with(".ts")).unwrap();
    write(tmp.path(), &format!("web/api/{generated}"), "// mine\n");
    // Not staged yet: the commit is still clean.
    veld(tmp.path())
        .args(["guard", "--staged"])
        .assert()
        .success();
    git(tmp.path(), &["add", "."]);
    veld(tmp.path())
        .args(["guard", "--staged"])
        .assert()
        .code(1);
}

// ---- diff and impact ---------------------------------------------------------------------

/// The mutual workspace with owners, committed, and then a field of `Order` removed.
fn changed_workspace() -> TempDir {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    write_mutual_workspace(dir);
    let web = common::WEB_TOML.replace("[app]\n", "[app]\nowners = [\"team-web\"]\n");
    write(dir, "apps/web/veld.toml", &web);
    commit_all(dir);
    let orders = common::ORDERS_VELD.replace("  payment: string\n", "");
    write(dir, "contracts/orders/orders.veld", &orders);
    tmp
}

#[test]
fn diff_as_markdown_puts_breaking_changes_first_with_the_teams() {
    let tmp = changed_workspace();
    let out = veld(tmp.path())
        .args(["diff", "--against", "HEAD", "--format", "markdown"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.starts_with("## Contract changes\n\n**1 breaking**"),
        "{text}"
    );
    assert!(
        text.contains("- **web** uses `getOrder` (team-web)"),
        "{text}"
    );
    assert!(text.contains("**Teams to ask:** team-web"), "{text}");
    let (code, doc) = json(tmp.path(), &["diff", "--against", "HEAD", "--strict"]);
    assert_eq!(code, 1);
    let change = &doc["result"]["changes"][0];
    assert_eq!(change["severity"], "breaking");
    assert_eq!(change["package"], "orders");
}

#[test]
fn impact_lists_the_consumers_the_files_and_why_the_registry_was_not_asked() {
    let tmp = changed_workspace();
    let before = common::tree_excluding(tmp.path(), &[".git"]);
    let (code, doc) = json(tmp.path(), &["impact"]);
    assert_eq!(code, 0);
    let result = &doc["result"];
    assert_eq!(result["against"], "HEAD");
    assert_eq!(result["breaking"], true);
    let consumers = result["changes"][0]["consumers"].as_array().unwrap();
    let web = consumers.iter().find(|c| c["member"] == "web").unwrap();
    assert_eq!(web["dir"], "apps/web");
    assert_eq!(web["relation"], "uses");
    assert_eq!(web["what"], serde_json::json!(["getOrder"]));
    assert!(
        consumers
            .iter()
            .any(|c| c["member"] == "payments" && c["relation"] == "consumes")
    );
    assert_eq!(result["registry"]["consulted"], false);
    assert!(
        result["registry"]["reason"]
            .as_str()
            .unwrap()
            .contains("published")
    );
    let targets: Vec<&str> = result["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["target"].as_str().unwrap())
        .collect();
    assert!(
        targets.contains(&"web") && targets.contains(&"orders-api"),
        "{targets:?}"
    );
    let after = common::tree_excluding(tmp.path(), &[".git"]);
    common::assert_same_tree(&before, &after, "impact wrote something");
    let out = veld(tmp.path()).arg("impact").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("workspace  apps/web"), "{text}");
    assert!(
        text.contains("registry   not asked, this workspace only"),
        "{text}"
    );
}

/// A route prefix is configuration, not contract: a ref must be compiled with it as well.
#[test]
fn a_route_prefix_is_not_a_change_against_a_git_ref() {
    let tmp = tempdir().unwrap();
    write_mutual_workspace(tmp.path());
    let toml =
        common::MUTUAL_TOML.replace("name = \"shop\"\n", "name = \"shop\"\nprefix = \"/api\"\n");
    write(tmp.path(), "veld.toml", &toml);
    commit_all(tmp.path());
    let (_, doc) = json(tmp.path(), &["diff", "--against", "HEAD"]);
    assert_eq!(doc["result"]["changes"], serde_json::json!([]));
}

/// A registry that answers one request with `body`, and hands back the request line.
fn registry_once(body: &'static str) -> (String, std::thread::JoinHandle<String>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let served = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        let first = lines.next().unwrap().unwrap();
        while lines.next().is_some_and(|l| !l.unwrap().is_empty()) {}
        write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        first
    });
    (url, served)
}

/// The changed workspace, with `orders` published as `@shop/orders`.
fn published_workspace() -> TempDir {
    let tmp = changed_workspace();
    let path = tmp.path().join("services/orders/veld.toml");
    let toml = std::fs::read_to_string(&path).unwrap();
    let toml = toml.replacen("[service]\n", "[service]\npackage = \"@shop/orders\"\n", 1);
    std::fs::write(&path, toml).unwrap();
    tmp
}

#[test]
fn impact_asks_the_registry_who_depends_on_a_published_package() {
    let tmp = published_workspace();
    let (url, served) = registry_once(
        r#"[{"package":"@acme/kiosk","version":"1.0.0","range":"^1","yanked":false},
            {"package":"@acme/kiosk","version":"1.2.0","range":"^1.1","yanked":false},
            {"package":"@acme/old","version":"0.1.0","range":"^1","yanked":true}]"#,
    );
    let (code, doc) = json(tmp.path(), &["impact", "--registry", &url]);
    let request = served.join().unwrap();
    assert!(
        request.starts_with("GET /api/v1/packages/shop/orders/dependents "),
        "{request}"
    );
    assert_eq!(code, 0);
    assert_eq!(
        doc["result"]["registry"],
        serde_json::json!({
            "consulted": true, "asked": ["@shop/orders"], "reason": null,
            "dependents": [{"on": "@shop/orders", "package": "@acme/kiosk", "version": "1.2.0", "range": "^1.1"}],
        })
    );
}

#[test]
fn impact_says_when_the_registry_cannot_be_reached_or_was_not_wanted() {
    let tmp = published_workspace();
    // Nothing listens on the port once the listener is gone.
    let free = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let url = format!("http://{free}");
    let (code, doc) = json(tmp.path(), &["impact", "--registry", &url]);
    assert_eq!(code, 0);
    let registry = &doc["result"]["registry"];
    assert_eq!(registry["consulted"], false);
    assert!(
        registry["reason"]
            .as_str()
            .unwrap()
            .contains("@shop/orders"),
        "{registry}"
    );
    let (_, doc) = json(tmp.path(), &["impact", "--offline"]);
    assert_eq!(doc["result"]["registry"]["reason"], "--offline was given");
}
