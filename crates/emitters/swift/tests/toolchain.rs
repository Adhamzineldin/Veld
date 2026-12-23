//! The generated packages with the real Swift compiler: one SwiftPM build of several generated
//! modules and one program that uses them (`tests/toolchain/swift/Checks`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use common::{
    contract_ir, contracts_ir, dir_map, file_map, missing, orders_ir, repo_root, run_ok, succeeds,
    swift_command, swift_module, sync_dir, vectors_ir,
};
use veld_codegen::FileSet;
use veld_ir::DeclKind;
use veld_rules::vectors::{Case, Produced, compare_produced, load_cases};

fn swift_dir() -> PathBuf {
    repo_root().join("tests/toolchain/swift")
}

fn work_dir() -> PathBuf {
    swift_dir().join(".work")
}

/// The generated modules the program uses.
fn modules() -> Vec<(&'static str, FileSet)> {
    vec![
        ("Orders", swift_module(&orders_ir("orders"), "Orders")),
        (
            "OrdersCopy",
            swift_module(&orders_ir("orders"), "OrdersCopy"),
        ),
        (
            "Hazards",
            swift_module(&contract_ir("hazards", "hazards.veld", "weird"), "Hazards"),
        ),
        ("Contracts", swift_module(&contracts_ir(), "Contracts")),
        ("Vectors", swift_module(&vectors_ir().0, "Vectors")),
    ]
}

/// `VectorModels.swift`: every model of the rule vectors with the forms it was generated in.
fn vector_models(vectors: &FileSet) -> String {
    let all: String = vectors
        .iter()
        .filter(|(p, _)| p.ends_with(".swift"))
        .map(|(_, b)| String::from_utf8_lossy(b))
        .collect();
    let (ir, _) = vectors_ir();
    let mut out = String::from(
        "import Vectors\n\nlet vectorModels: [String: VectorModel] = [\n",
    );
    for d in &ir.decls {
        let package = &ir.package(d.package).name;
        let ty = format!("{}API.{}", veld_codegen::naming::pascal(package), d.name);
        let ty = if all.contains(&format!("extension {ty}_: VeldValue")) {
            format!("{ty}_")
        } else {
            ty
        };
        if !matches!(d.kind, DeclKind::Model(_))
            || !all.contains(&format!("extension {ty}: VeldValue"))
        {
            continue;
        }
        out.push_str(&format!("    \"{package}/{}\": .init(full: {ty}.self", d.name));
        for (label, form) in [("input", "Input"), ("draft", "Draft")] {
            if all.contains(&format!("extension {ty}.{form}: ")) {
                out.push_str(&format!(", {label}: {ty}.{form}.self"));
            }
        }
        out.push_str("),\n");
    }
    out.push_str("]\n");
    out
}

/// Builds everything once per process and returns the program.
fn build() -> PathBuf {
    let work = work_dir();
    let mut packages: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut checks = dir_map(&swift_dir().join("Checks"));
    for (module, files) in modules() {
        if module == "Vectors" {
            let path = "Sources/Checks/VectorModels.swift".to_string();
            checks.insert(path, vector_models(&files).into_bytes());
        }
        for (path, bytes) in file_map(&files) {
            packages.insert(format!("{module}/{path}"), bytes);
        }
    }
    sync_dir(&work.join("packages"), &packages);
    sync_dir(&work.join("Checks"), &checks);
    run_ok(
        swift_command()
            .args(["build", "-j", "4", "--product", "Checks"])
            .args(["-Xswiftc", "-warnings-as-errors"])
            .arg("--package-path")
            .arg(work.join("Checks"))
            .arg("--scratch-path")
            .arg(work.join("build")),
        "swift build",
        Duration::from_secs(1500),
    );
    let exe = if cfg!(windows) {
        "Checks.exe"
    } else {
        "Checks"
    };
    work.join("build/debug").join(exe)
}

/// The program, or `None` (after a note) without a Swift compiler.
fn checks() -> Option<PathBuf> {
    static BUILT: OnceLock<Option<PathBuf>> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            if succeeds(swift_command().arg("--version")) {
                Some(build())
            } else {
                missing("`swift` is not on PATH and VELD_SWIFT is not set");
                None
            }
        })
        .clone()
}

/// Runs one group of checks, which must print `<name> ok`.
fn run_checks(name: &str, args: &[&str]) {
    let Some(exe) = checks() else {
        return;
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg(name).args(args);
    let out = run_ok(&mut cmd, name, Duration::from_secs(120));
    assert!(out.contains(&format!("{name} ok")), "{out}");
    print!("{out}");
}

/// One line of the program for a rule vector.
#[derive(serde::Deserialize)]
struct Line {
    name: String,
    #[serde(default)]
    violations: Vec<Produced>,
    #[serde(default)]
    computed: BTreeMap<String, serde_json::Value>,
    error: Option<String>,
}

fn compare(case: &Case, line: &Line) -> Result<(), String> {
    assert_eq!(case.name, line.name, "lines out of order");
    if let Some(e) = &line.error {
        return Err(format!("case `{}` threw {e}", case.name));
    }
    compare_produced(case, &line.violations).map_err(|m| m.to_string())?;
    for (path, want) in &case.computed {
        let found = line.computed.get(path).unwrap_or(&serde_json::Value::Null);
        if found != want {
            return Err(format!(
                "case `{}`: `{path}` is {found}, wanted {want}",
                case.name
            ));
        }
    }
    Ok(())
}

/// Every vector of `tests/rules/core` through the compiled code.
#[test]
fn rule_vectors() {
    let Some(exe) = checks() else {
        return;
    };
    let (mut passed, mut failures) = (0, Vec::new());
    for stem in vectors_ir().1 {
        let path = repo_root().join(format!("tests/rules/core/{stem}.json"));
        let cases = load_cases(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(["vectors", &stem]).arg(&path);
        let out = run_ok(&mut cmd, &stem, Duration::from_secs(60));
        let lines: Vec<Line> = out
            .lines()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l}: {e}")))
            .collect();
        assert_eq!(lines.len(), cases.len(), "{stem}");
        // A client has no output mode: a case about that of a server is not its own.
        for (case, line) in cases.iter().zip(&lines).filter(|(c, _)| !c.output_is_off()) {
            match compare(case, line) {
                Ok(()) => passed += 1,
                Err(why) => failures.push(format!("{stem}: {why}")),
            }
        }
    }
    println!("rule vectors: {passed} passed");
    assert!(failures.is_empty(), "{} failed:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn equality_across_packages() {
    run_checks("equality", &[]);
}

#[test]
fn wire_goldens() {
    let dir = repo_root().join("tests/wire");
    run_checks("wire", &[&dir.to_string_lossy()]);
}

#[test]
fn values() {
    run_checks("values", &[]);
}
