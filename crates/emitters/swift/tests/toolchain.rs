//! The generated packages with the real Swift compiler: one SwiftPM build of several generated
//! modules and one program that uses them (`tests/toolchain/swift/Checks`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use common::{
    Server, build_node, contract_ir, contracts_ir, dir_map, file_map, missing, node_server,
    orders_ir, repo_root, run_ok, start_node, succeeds, swift_command, swift_module, swift_service,
    sync_dir, text, typescript_client, vectors_ir,
};
use serde_json::json;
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
    let mut out = String::from("import Vectors\n\nlet vectorModels: [String: VectorModel] = [\n");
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
        out.push_str(&format!(
            "    \"{package}/{}\": .init(full: {ty}.self",
            d.name
        ));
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

/// The examples of the READMEs as files of the program: of the modules, and of every service of
/// `Contracts` alone. Each example becomes a function, so that no two share a name.
fn readme_examples(modules: &[(&'static str, FileSet)]) -> BTreeMap<String, Vec<u8>> {
    let mut readmes: Vec<(String, String)> = Vec::new();
    for (module, files) in modules {
        readmes.push(((*module).to_string(), text(files, "README.md").to_string()));
    }
    let all = readmes
        .iter()
        .find(|(m, _)| m == "Contracts")
        .unwrap()
        .1
        .clone();
    let ir = contracts_ir();
    for service in &ir.services {
        let package = swift_service(&ir, service.id, "Contracts");
        let readme = text(&package, "README.md").to_string();
        // Two packages have a service of this name, so its client has another name in the module.
        let is_client = |l: &&str| l.starts_with("| `") && l.ends_with("Client` |");
        if all.contains(readme.lines().find(is_client).unwrap()) {
            readmes.push((format!("Service{}", service.id.0), readme));
        }
    }
    assert!(readmes.len() > 25, "only {} READMEs", readmes.len());
    let mut out = BTreeMap::new();
    for (name, readme) in readmes {
        let blocks = readme.split("```swift\n").skip(1);
        let codes = blocks.map(|b| b.split("```").next().unwrap());
        for (i, code) in codes.filter(|c| c.starts_with("import ")).enumerate() {
            let (imports, body) = code.split_once("\n\n").unwrap();
            let file = format!("{imports}\n\nfunc readme{name}{i}() async throws {{\n{body}}}\n");
            out.insert(
                format!("Sources/Checks/Readme{name}{i}.swift"),
                file.into_bytes(),
            );
        }
    }
    out
}

fn is_before_swift_6() -> bool {
    let version = swift_command().arg("--version").output().unwrap();
    let text = String::from_utf8_lossy(&version.stdout).into_owned();
    text.contains("Swift version 5.")
}

/// `VELD_IOS_SIMULATOR` is a booted simulator (`booted` or its id): the program is built for iOS 15
/// and runs there, with the Foundation and the network code of iOS.
fn simulator() -> Option<String> {
    std::env::var("VELD_IOS_SIMULATOR").ok()
}

/// The options that build for the simulator.
fn for_simulator() -> Vec<String> {
    let mut xcrun = std::process::Command::new("xcrun");
    xcrun.args(["--sdk", "iphonesimulator", "--show-sdk-path"]);
    let sdk = run_ok(&mut xcrun, "xcrun", Duration::from_secs(60));
    let arch = std::env::consts::ARCH.replace("aarch64", "arm64");
    let triple = format!("{arch}-apple-ios15.0-simulator");
    vec!["--triple".into(), triple, "--sdk".into(), sdk.trim().into()]
}

/// Builds everything once per process and returns the program.
fn build() -> PathBuf {
    let work = work_dir();
    let mut packages: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut checks = dir_map(&swift_dir().join("Checks"));
    let modules = modules();
    checks.extend(readme_examples(&modules));
    for (module, files) in modules {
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
    let mut swift = swift_command();
    swift.args(["build", "-j", "4", "--product", "Checks"]);
    // A compiler before Swift 6 warns about the open Foundation itself, whose types were not
    // `Sendable` then; for that one it is enough to build and run.
    if !is_before_swift_6() {
        swift.args(["-Xswiftc", "-warnings-as-errors"]);
    }
    let out = if simulator().is_some() {
        swift.args(for_simulator());
        work.join("build-ios")
    } else {
        work.join("build")
    };
    run_ok(
        swift
            .arg("--package-path")
            .arg(work.join("Checks"))
            .arg("--scratch-path")
            .arg(&out),
        "swift build",
        Duration::from_secs(1500),
    );
    let exe = if cfg!(windows) {
        "Checks.exe"
    } else {
        "Checks"
    };
    out.join("debug").join(exe)
}

/// The program, or `None` (after a note) without a Swift compiler. A build that failed is not tried
/// again by the next test.
fn checks() -> Option<PathBuf> {
    static BUILT: OnceLock<Result<Option<PathBuf>, String>> = OnceLock::new();
    let built = BUILT.get_or_init(|| {
        if !succeeds(swift_command().arg("--version")) {
            return Ok(None);
        }
        std::panic::catch_unwind(build).map(Some).map_err(|e| {
            let text = e.downcast_ref::<String>().cloned();
            text.unwrap_or_else(|| "the build failed".into())
        })
    });
    match built {
        Ok(Some(exe)) => Some(exe.clone()),
        Ok(None) => {
            missing("`swift` is not on PATH and VELD_SWIFT is not set");
            None
        }
        Err(why) => panic!("{why}"),
    }
}

/// The command that starts the program where it was built for.
fn program(exe: &std::path::Path) -> std::process::Command {
    let Some(device) = simulator() else {
        return std::process::Command::new(exe);
    };
    let mut simctl = std::process::Command::new("xcrun");
    simctl.args(["simctl", "spawn", &device]).arg(exe);
    simctl
}

/// Runs one group of checks, which must print `<name> ok`.
fn run_checks(name: &str, args: &[&str]) {
    let Some(exe) = checks() else {
        return;
    };
    let out = run_ok(
        program(&exe).arg(name).args(args),
        name,
        Duration::from_secs(120),
    );
    assert!(out.contains(&format!("{name} ok")), "{out}");
    print!("{out}");
}

/// The Node servers, compiled once: `(folder, script)`.
fn node_server_of(name: &'static str) -> Option<Server> {
    static MISSING: OnceLock<Option<String>> = OnceLock::new();
    if let Some(why) = MISSING.get_or_init(common::node_missing) {
        missing(why);
        return None;
    }
    let work = match name {
        "serve" => {
            static BUILT: OnceLock<PathBuf> = OnceLock::new();
            BUILT.get_or_init(|| {
                let ir = orders_ir("orders");
                let server = node_server(&ir, &["Orders"], &["Iam"], &json!({}));
                build_node("swift-orders", &["ts/serve.ts"], &[("server", server)])
            })
        }
        "app_server" => {
            static BUILT: OnceLock<PathBuf> = OnceLock::new();
            BUILT.get_or_init(|| {
                let server = node_server(&contracts_ir(), &["app:Desk"], &[], &json!({}));
                build_node("swift-app", &["swift/app_server.ts"], &[("server", server)])
            })
        }
        _ => {
            static BUILT: OnceLock<PathBuf> = OnceLock::new();
            BUILT.get_or_init(|| {
                let ir = contracts_ir();
                let services = ["streaming:Live", "streaming:Vault"];
                let server = node_server(&ir, &services, &[], &json!({}));
                let client = typescript_client(&ir, &services);
                build_node(
                    "swift-stream",
                    &["ts/stream_server.ts", "ts/flaky.ts", "ts/flaky_serve.ts"],
                    &[("server", server), ("client", client)],
                )
            })
        }
    };
    Some(start_node(work, name))
}

/// Runs one group of checks against a fresh server.
fn run_against(group: &str, server: &'static str) {
    if checks().is_none() {
        return;
    }
    if let Some(server) = node_server_of(server) {
        run_checks(group, &[&server.url]);
    }
}

/// The calls of the shared orders contract, as every other client makes them.
#[test]
fn calls_the_node_server() {
    run_against("orders", "serve");
}

/// Versions, idempotency, limits, deadlines, every way to sign in, and answers no generated server
/// gives.
#[test]
fn covers_the_platform_features() {
    run_against("platform", "app_server");
}

#[test]
fn streams_from_the_node_server() {
    run_against("streams", "stream_server");
}

#[test]
fn talks_over_websockets() {
    run_against("sockets", "stream_server");
}

/// The flaky server drops connections on purpose.
#[test]
fn connects_again_after_a_drop() {
    run_against("reconnect", "flaky_serve");
}

/// Everything a client does without a network.
#[test]
fn works_offline() {
    let cases = repo_root().join("tests/wire/messages/cases.json");
    run_checks("offline", &[&cases.to_string_lossy()]);
}

#[test]
fn reads_event_streams_as_the_golden_says() {
    let golden = repo_root().join("tests/wire/streaming/sse.json");
    run_checks("sse", &[&golden.to_string_lossy()]);
}

/// The requests as they leave the client, through an injected transport.
#[test]
fn builds_requests() {
    run_checks("requests", &[]);
}

/// What only the server sets, and defaults, at every depth.
#[test]
fn nested_requests_and_answers() {
    run_checks("nested", &[]);
}

#[test]
fn streams_and_sockets_give_their_connections_back() {
    run_checks("cleanup", &[]);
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
        let mut cmd = program(&exe);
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
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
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
