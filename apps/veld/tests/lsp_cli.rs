//! The language server and `veld check` report the same problems: every diagnostic of the
//! command, by code, severity, file and place, is in the editor, and nothing else is.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use veld_lsp::diag;
use veld_lsp::uri::uri_to_path;
use veld_lsp::workspace::Workspace;

/// `(file relative to the project, line, character, code, severity)`, the last two as text.
type Problem = (String, u64, u64, String, String);

/// What `veld check` reports. Its columns count characters from 1.
fn checked(root: &Path) -> Vec<Problem> {
    let out = common::veld(root)
        .args(["check", "--format", "json"])
        .output()
        .unwrap();
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut found: Vec<Problem> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let start = &d["range"]["start"];
            let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
            (
                // The command names a catalog as if it were below the contracts directory; the
                // file is next to it, where the editor shows the problem.
                text(&d["file"]).replace("contracts/messages/", "messages/"),
                start["line"].as_u64().unwrap() - 1,
                start["column"].as_u64().unwrap() - 1,
                text(&d["code"]),
                text(&d["severity"]),
            )
        })
        .collect();
    found.sort();
    found
}

/// What the editor shows. Its columns count UTF-16 units from 0.
fn shown(root: &Path) -> Vec<Problem> {
    let a = Workspace::new(Some(root.to_path_buf())).analyze(None);
    let mut found = Vec::new();
    for (uri, diagnostics) in diag::all(&a) {
        let path = uri_to_path(&uri).unwrap();
        let lines: Vec<Vec<u16>> = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|l| l.encode_utf16().collect())
            .collect();
        let relative = path.strip_prefix(root).unwrap().to_string_lossy();
        for d in diagnostics {
            let at = d.range.start;
            let before = &lines[at.line as usize][..at.character as usize];
            let d = serde_json::to_value(&d).unwrap();
            let severity = if d["severity"] == 1 {
                "error"
            } else {
                "warning"
            };
            found.push((
                relative.replace('\\', "/"),
                u64::from(at.line),
                String::from_utf16(before).unwrap().chars().count() as u64,
                d["code"].as_str().unwrap_or_default().to_owned(),
                severity.to_owned(),
            ));
        }
    }
    found.sort();
    found
}

fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    // The editor's paths and the command's go through the same long form on Windows and macOS.
    let root = uri_to_path(&veld_lsp::uri::path_to_uri(tmp.path()).unwrap()).unwrap();
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    (tmp, root)
}

/// The same problems, with exactly the codes `expected` (sorted, once each).
fn assert_parity(root: &Path, expected: &[&str]) {
    let (checked, shown) = (checked(root), shown(root));
    assert_eq!(shown, checked);
    let codes: BTreeMap<&str, ()> = checked.iter().map(|p| (p.3.as_str(), ())).collect();
    assert_eq!(codes.into_keys().collect::<Vec<_>>(), expected);
}

const STAYS: &str = r#"enum State {
  held
  paid
  flow held -> paid
}
/// 😀
model Stay {
  id: uuid
  state: State
  token: string @secret
}
model unused_thing { x: int }
service Stays at "/stays" {
  /* 😀é */ post "/{id}/pay" pay(id: uuid) -> Stay | InvalidTransition {
    fact stay: Stay = id
    transition stay.state: held -> paid
  }
}
"#;

#[test]
fn lint_findings_are_the_ones_of_check() {
    let toml = "[service]\nname = \"shop\"\n";
    let (_tmp, root) = project(&[("veld.toml", toml), ("contracts/a.veld", STAYS)]);
    let all = [
        "L0001", "L0005", "L0009", "L0014", "L0016", "L0018", "W0931",
    ];
    assert_parity(&root, &all);
}

#[test]
fn lint_levels_come_from_the_config() {
    let toml = "[service]\nname = \"shop\"\n\n[lint]\nunused-model = \"off\"\nauth-required = \"off\"\ntype-name-case = \"error\"\n";
    let (_tmp, root) = project(&[("veld.toml", toml), ("contracts/a.veld", STAYS)]);
    assert_parity(&root, &["L0005", "L0009", "L0016", "L0018", "W0931"]);
    let named = shown(&root).into_iter().find(|p| p.3 == "L0009");
    assert_eq!(named.map(|p| p.4).as_deref(), Some("error"));
}

#[test]
fn a_contract_with_errors_is_not_linted() {
    let toml = "[service]\nname = \"shop\"\n";
    let broken = format!("{STAYS}model Broken {{ x: Nope }}\n");
    let (_tmp, root) = project(&[("veld.toml", toml), ("contracts/a.veld", &broken)]);
    assert_parity(&root, &["E0205", "W0931"]);
}

#[test]
fn an_example_that_cannot_be_completed_is_an_error() {
    let toml = "[service]\nname = \"shop\"\n";
    let contract = "/// A range.\nmodel Range {\n  low: int\n  high: int\n  rule ordered: high > low && low > 10\n}\n\n/// The shop.\n@auth(none)\nservice Shop at \"/s\" {\n  /// Takes a range.\n  post \"/\" take(body: Range)\n}\n\nexample \"defaults do not fit\" {\n  take(body: {}) -> ok\n}\n";
    let (_tmp, root) = project(&[("veld.toml", toml), ("contracts/a.veld", contract)]);
    assert_parity(&root, &["E0953"]);
}

#[test]
fn problems_of_message_catalogs_are_shown_in_them() {
    let contract = "/// A range.\nmodel Range {\n  low: int\n  high: int\n  rule ordered: high > low message \"high must be above low\"\n}\n\n/// The shop.\n@auth(none)\nservice Shop at \"/s\" {\n  /// Takes a range.\n  post \"/\" take(body: Range)\n}\n";
    let toml = "[service]\nname = \"shop\"\n";
    let (_tmp, root) = project(&[
        ("veld.toml", toml),
        ("contracts/a.veld", contract),
        ("messages/ar.toml", "# \u{645}\n\"Range.orderd\" = \"x\"\n"),
    ]);
    assert_parity(&root, &["W1301", "W1302"]);
    fs::write(root.join("messages/fr.toml"), "a = 1\n").unwrap();
    assert_parity(&root, &["E1301", "W1301", "W1302"]);
}

#[test]
fn the_examples_of_the_repository_agree() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for name in [
        "bookings",
        "hello",
        "library-package",
        "microservices",
        "rust-catalog",
    ] {
        let root = fs::canonicalize(examples.join(name)).unwrap();
        // Without the `\\?\` that Windows adds, which an editor's URI cannot have.
        let root = PathBuf::from(root.to_string_lossy().trim_start_matches(r"\\?\"));
        assert_eq!(shown(&root), checked(&root), "{name}");
    }
}
