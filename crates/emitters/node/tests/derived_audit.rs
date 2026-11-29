//! A result whose derived field could not be computed, under the output modes `audit` and `off`
//! (`spec/rules.md` sections 5.3 and 17.2), through the production handler of the generated Node
//! server. The body is the result without the field and the hook gets what the reference evaluator
//! finds in `tests/rules/core/derived.json`: the failure of the derived field and the invariants
//! that do not read it, never one that reads it. `off` reports nothing and leaves the field absent.
//!
//! Without `node` or `node_modules` the test is skipped unless `VELD_REQUIRE_TOOLCHAINS=1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::collections::BTreeMap;
use std::process::Command;

use common::toolchain::{toolchain_dir, tsc_path};
use common::*;
use serde::Deserialize;
use serde_json::json;
use veld_compiler::{CompileInput, PackageInput, SourceFile, compile};
use veld_ir::PackageKind;
use veld_project::output::{WriteOptions, write};
use veld_rules::vectors::{Case, Produced, compare_produced_audited, load_cases};

#[derive(Deserialize)]
struct Line {
    #[serde(default)]
    status: u16,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    violations: Vec<Produced>,
    #[serde(default)]
    audited: Vec<Produced>,
    #[serde(default)]
    error: Option<String>,
}

fn run_edition(tsc: &std::path::Path, edition: &str, target: &str) {
    let core = repo_root().join("tests/rules/core");
    let source = std::fs::read_to_string(core.join("derived.veld")).unwrap();
    let mut text = source.clone();
    text.push_str("\nservice Vectors at \"/v\" {\n");
    for line in source.lines() {
        let mut words = line.split_whitespace();
        if let (Some("model" | "union"), Some(name)) = (words.next(), words.next()) {
            let m = name.trim_end_matches('{');
            text.push_str(&format!("  post \"/in/{m}\" in{m}(body: {m}) -> 204\n"));
            text.push_str(&format!("  get \"/out/{m}\" out{m}() -> {m}\n"));
        }
    }
    text.push_str("}\n");
    let out = compile(&CompileInput {
        packages: vec![PackageInput {
            name: "t".into(),
            kind: PackageKind::Service,
            files: vec![SourceFile {
                path: "vectors.veld".into(),
                text,
            }],
            base_url: None,
        }],
        consumes: BTreeMap::new(),
    });
    assert!(out.ir.is_some(), "{}", out.render());
    let ir = out.ir.unwrap_or_else(|| unreachable!());
    let cases: Vec<Case> = load_cases(&std::fs::read_to_string(core.join("derived.json")).unwrap())
        .unwrap()
        .into_iter()
        .filter(|c| {
            c.name.starts_with("a division by zero leaves")
                || c.name.starts_with("an overflow leaves")
        })
        .collect();
    assert_eq!(cases.len(), 2);

    std::fs::create_dir_all(toolchain_dir().join(".work")).unwrap();
    let guard = tempfile::Builder::new()
        .prefix("derived-audit-")
        .tempdir_in(toolchain_dir().join(".work"))
        .unwrap();
    let dir = guard.path();
    write(
        &dir.join("gen"),
        &gen_server_with(&ir, "Vectors", &[], &typescript_option(edition)),
        &WriteOptions::default(),
    )
    .unwrap();
    std::fs::copy(
        toolchain_dir().join("rules_vectors_server.ts"),
        dir.join("rules_vectors_server.ts"),
    )
    .unwrap();
    std::fs::write(
        dir.join("tsconfig.json"),
        serde_json::to_string_pretty(&json!({
            "compilerOptions": {
                "strict": true, "target": target, "lib": [target], "types": ["node"],
                "module": "commonjs", "moduleResolution": "node10", "esModuleInterop": true,
                "skipLibCheck": true, "outDir": "out", "rootDir": "."
            },
            "include": ["*.ts", "gen/**/*.ts"]
        }))
        .unwrap(),
    )
    .unwrap();
    let tsc = Command::new("node")
        .arg(tsc)
        .args(["-p", "tsconfig.json"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        tsc.status.success(),
        "tsc failed:\n{}{}",
        String::from_utf8_lossy(&tsc.stdout),
        String::from_utf8_lossy(&tsc.stderr)
    );

    let mut input = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        for mode in ["audit", "off"] {
            input.push(json!({ "name": format!("{i} {mode}"), "type": c.ty, "value": c.value, "output": mode,
                               "expect": [] }));
        }
    }
    let file = dir.join("cases.json");
    std::fs::write(
        &file,
        serde_json::to_string(&json!({ "cases": input })).unwrap(),
    )
    .unwrap();
    let out = Command::new("node")
        .arg("out/rules_vectors_server.js")
        .arg(&file)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<Line> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l}: {e}")))
        .collect();
    assert_eq!(lines.len(), input.len());
    for (i, line) in lines.iter().enumerate() {
        let case = &cases[i / 2];
        let what = format!(
            "{} ({edition}, {})",
            case.name,
            if i % 2 == 0 { "audit" } else { "off" }
        );
        assert!(line.error.is_none(), "{what}: {:?}", line.error);
        assert_eq!(line.status, 200, "{what}");
        let body: serde_json::Value = serde_json::from_str(line.body.as_deref().unwrap()).unwrap();
        let absent = if case.value["n"] == 0 {
            "ratio"
        } else {
            "next"
        };
        assert!(
            body.get(absent).is_none(),
            "{what}: `{absent}` is absent: {body}"
        );
        assert_eq!(body["n"], case.value["n"], "{what}: the rest is sent");
        assert!(line.violations.is_empty(), "{what}: nothing rejected");
        if i % 2 == 0 {
            let mut wanted = case.clone();
            wanted.audited = case.expect.clone();
            wanted.expect.clear();
            compare_produced_audited(&wanted, &line.audited)
                .unwrap_or_else(|m| panic!("{what}: {m}"));
        } else {
            assert!(line.audited.is_empty(), "{what}: nothing reported");
        }
    }
}

#[test]
fn a_derived_field_that_fails_under_audit_and_off_on_the_node_server() {
    let Some(tsc) = tsc_path() else { return };
    for (edition, target) in TARGETS {
        run_edition(&tsc, edition, target);
    }
}
