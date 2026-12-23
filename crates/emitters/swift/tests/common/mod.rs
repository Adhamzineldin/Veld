//! Shared helpers: compile contracts, run the generators, build with SwiftPM and start servers.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use veld_codegen::{DynGenerator, FileSet, GenDiagnostic, GenRequest, Role, check_capabilities};
use veld_compiler::{CompileInput, PackageInput, SourceFile, compile};
use veld_emit_swift::Swift;
use veld_ir::{Ir, PackageKind, ServiceId};
use veld_test_support::ProcessTree;

pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

pub fn read(path: &str) -> String {
    let path = repo_root().join(path);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

// ---------------------------------------------------------------------------
// Contracts
// ---------------------------------------------------------------------------

fn package(name: &str, files: &[(&str, String)]) -> PackageInput {
    PackageInput {
        name: name.into(),
        kind: PackageKind::Service,
        files: files
            .iter()
            .map(|(path, text)| SourceFile {
                path: (*path).to_string(),
                text: text.clone(),
            })
            .collect(),
        base_url: None,
    }
}

fn compiled(packages: Vec<PackageInput>, consumes: BTreeMap<String, Vec<String>>) -> Ir {
    let what = packages
        .iter()
        .map(|p| p.name.clone())
        .collect::<Vec<_>>()
        .join(", ");
    let out = compile(&CompileInput { packages, consumes });
    assert!(
        out.ir.is_some(),
        "{what} failed to compile:\n{}",
        out.render()
    );
    out.ir.unwrap_or_else(|| unreachable!())
}

/// Compiles `text` as the one file of the package `name`.
pub fn compile_text(text: &str, name: &str) -> Ir {
    compiled(
        vec![package(name, &[("api.veld", text.to_string())])],
        BTreeMap::new(),
    )
}

/// Compiles the one file at `path` (below the repository root) as the package `name`.
pub fn compile_path(path: &str, name: &str) -> Ir {
    compile_text(&read(path), name)
}

/// The orders contract: `orders`, under the package name `name`, consumes `iam`.
pub fn orders_ir(name: &str) -> Ir {
    let dir = "tests/toolchain/contract";
    let iam = read(&format!("{dir}/iam/users.veld"));
    let catalog = read(&format!("{dir}/orders/catalog.veld"));
    let orders = read(&format!("{dir}/orders/orders.veld"));
    compiled(
        vec![
            package("iam", &[("users.veld", iam)]),
            package(name, &[("catalog.veld", catalog), ("orders.veld", orders)]),
        ],
        BTreeMap::from([(name.to_string(), vec!["iam".to_string()])]),
    )
}

/// The contracts of `tests/toolchain/contract` and of this test, one package each, in one IR:
/// Swift compiles the runtime once for all of them.
const CONTRACTS: [(&str, &str); 29] = [
    ("app", "tests/toolchain/swift/app.veld"),
    ("audit", "tests/toolchain/contract/platform_p1/audit.veld"),
    (
        "capture",
        "tests/toolchain/contract/platform_p4/capture.veld",
    ),
    ("checkout", "tests/toolchain/contract/sagas/checkout.veld"),
    ("derived", "tests/toolchain/contract/derived/shop.veld"),
    ("drafts", "tests/toolchain/contract/readonly/drafts.veld"),
    ("edges", "tests/toolchain/contract/rules_edges/edges.veld"),
    ("equality", "tests/toolchain/contract/equality/shop.veld"),
    (
        "finder",
        "tests/toolchain/contract/platform_p1/tenancy_query.veld",
    ),
    ("flags", "tests/toolchain/contract/platform_p2/flags.veld"),
    (
        "flagsrules",
        "tests/toolchain/contract/platform_p2/flags_rules.veld",
    ),
    (
        "flagsstreams",
        "tests/toolchain/contract/platform_p2/flags_streams.veld",
    ),
    ("gated", "tests/toolchain/contract/derived/gated.veld"),
    ("greeter", "tests/toolchain/contract/validate/greeter.veld"),
    ("items", "tests/toolchain/contract/slash/items.veld"),
    (
        "levels",
        "tests/toolchain/contract/platform_p2/service_levels.veld",
    ),
    ("limits", "tests/toolchain/contract/platform_p1/limits.veld"),
    (
        "mixed",
        "tests/toolchain/contract/streaming_mixed/mixed.veld",
    ),
    ("names", "tests/toolchain/swift/names.veld"),
    ("nested", "tests/toolchain/contract/readonly/nested.veld"),
    ("rollout", "tests/toolchain/contract/rollout/rollout.veld"),
    ("rules", "tests/toolchain/contract/rules/bookings.veld"),
    ("ruleslive", "tests/toolchain/contract/rules_live/live.veld"),
    (
        "shelves",
        "tests/toolchain/contract/version_idempotency/shelves.veld",
    ),
    ("streaming", "tests/toolchain/contract/streaming/live.veld"),
    (
        "tenancy",
        "tests/toolchain/contract/platform_p1/tenancy.veld",
    ),
    ("timed", "tests/toolchain/contract/platform_p2/timed.veld"),
    (
        "visibility",
        "tests/toolchain/contract/platform_p1/visibility.veld",
    ),
    (
        "wsshapes",
        "tests/toolchain/contract/rust_align/ws_shapes.veld",
    ),
];

pub fn contracts_ir() -> Ir {
    let packages = CONTRACTS
        .iter()
        .map(|(name, path)| package(name, &[("api.veld", read(path))]));
    let mut ir = compiled(packages.collect(), BTreeMap::new());
    if let Some(app) = ir.packages.iter_mut().find(|p| p.name == "app") {
        app.messages = app_messages();
    }
    ir
}

/// `app.veld` alone, with its catalogs.
pub fn app_ir() -> Ir {
    let mut ir = compile_path("tests/toolchain/swift/app.veld", "app");
    for package in ir.packages.iter_mut().filter(|p| p.name == "app") {
        package.messages = app_messages();
    }
    ir
}

/// Catalogs of `app.veld`: the Portuguese one has no text for the policy.
fn app_messages() -> BTreeMap<String, BTreeMap<String, String>> {
    let table = |rows: &[(&str, &str)]| {
        rows.iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    };
    BTreeMap::from([
        (
            "ar".to_string(),
            table(&[
                (
                    "app/Booking.endAfterStart",
                    "يجب أن تنتهي الإقامة بعد بدايتها",
                ),
                ("app/Manage.forbid1", "الحساب موقوف"),
            ]),
        ),
        (
            "pt-br".to_string(),
            table(&[(
                "app/Booking.endAfterStart",
                "A reserva deve terminar depois de começar",
            )]),
        ),
    ])
}

/// The rule vectors `tests/rules/core`: one package per file. A probe service takes and answers
/// every model, so that all their forms are generated.
pub fn vectors_ir() -> (Ir, Vec<String>) {
    let mut sources = Vec::new();
    for entry in std::fs::read_dir(repo_root().join("tests/rules/core")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|x| x == "veld") {
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            sources.push((stem, std::fs::read_to_string(&path).unwrap()));
        }
    }
    sources.sort();
    let packages = sources.iter().map(|(stem, text)| {
        let models = text.lines().filter_map(|l| l.strip_prefix("model "));
        let names: Vec<&str> = models
            .map(|l| &l[..l.find(|c: char| !c.is_alphanumeric()).unwrap_or(l.len())])
            .collect();
        let mut probe = format!(
            "use vectors.{{{}}}\nservice Probe{} at \"/probe\" {{\n",
            names.join(", "),
            stem.replace('_', "")
        );
        for (i, name) in names.iter().enumerate() {
            probe.push_str(&format!("  post \"/{i}\" m{i}(body: {name}) -> {name}\n"));
        }
        probe.push_str("}\n");
        package(
            stem,
            &[("vectors.veld", text.clone()), ("probe.veld", probe)],
        )
    });
    let ir = compiled(packages.collect(), BTreeMap::new());
    (ir, sources.into_iter().map(|(stem, _)| stem).collect())
}

pub fn contract_ir(dir: &str, file: &str, name: &str) -> Ir {
    compile_path(&format!("tests/toolchain/contract/{dir}/{file}"), name)
}

/// The service `Orders`, or `orders:Orders` where several packages have one.
pub fn service_id(ir: &Ir, name: &str) -> ServiceId {
    let (package, name) = name.split_once(':').unwrap_or(("", name));
    let found = ir
        .services
        .iter()
        .find(|s| s.name == name && (package.is_empty() || ir.package(s.package).name == package));
    found.unwrap_or_else(|| panic!("no service {name}")).id
}

// ---------------------------------------------------------------------------
// Generators
// ---------------------------------------------------------------------------

/// A client for every service of the IR, or the diagnostics.
pub fn try_swift(ir: &Ir, options: &Value) -> Result<FileSet, Vec<GenDiagnostic>> {
    let req = GenRequest {
        ir,
        role: Role::Client,
        services: ir.services.iter().map(|s| s.id).collect(),
        consumes: vec![],
        framework: None,
    };
    let diags = check_capabilities(ir, &req, &Swift.capabilities(Role::Client));
    assert!(diags.is_empty(), "capability errors: {diags:?}");
    Swift.generate_dyn(&req, options)
}

pub fn swift(ir: &Ir, options: &Value) -> FileSet {
    try_swift(ir, options).unwrap_or_else(|d| panic!("generation failed: {d:?}"))
}

/// A client package whose module is `module`.
pub fn swift_module(ir: &Ir, module: &str) -> FileSet {
    swift(ir, &json!({ "module": module }))
}

/// A client package for one service of the IR.
pub fn swift_service(ir: &Ir, service: ServiceId, module: &str) -> FileSet {
    let req = GenRequest {
        ir,
        role: Role::Client,
        services: vec![service],
        consumes: vec![],
        framework: None,
    };
    Swift
        .generate_dyn(&req, &json!({ "module": module }))
        .unwrap_or_else(|d| panic!("generation failed: {d:?}"))
}

/// A Node server with the settings the TypeScript drivers expect.
pub fn node_server(ir: &Ir, services: &[&str], consumes: &[&str], options: &Value) -> FileSet {
    let ids = |names: &[&str]| names.iter().map(|n| service_id(ir, n)).collect::<Vec<_>>();
    let req = GenRequest {
        ir,
        role: Role::Server,
        services: ids(services),
        consumes: ids(consumes),
        framework: None,
    };
    veld_emit_node::Node
        .generate_dyn(&req, &veld_codegen::with_target_name(options, "t"))
        .unwrap_or_else(|d| panic!("generation failed: {d:?}"))
}

pub fn text<'a>(files: &'a FileSet, path: &str) -> &'a str {
    let bytes = files.get(path).unwrap_or_else(|| {
        let all: Vec<&str> = files.iter().map(|(p, _)| p).collect();
        panic!("missing generated file {path}; there are {all:?}")
    });
    std::str::from_utf8(bytes).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Files. Only what changed is written, so SwiftPM compiles only what changed.
// ---------------------------------------------------------------------------

fn write_changed(path: &Path, bytes: &[u8]) {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return;
    }
    std::fs::create_dir_all(path.parent().unwrap_or(path)).unwrap();
    std::fs::write(path, bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

fn files_below(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files_below(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// Makes `dir` hold exactly `files`, next to what a compiler wrote into `dir/out`.
pub fn sync_dir(dir: &Path, files: &BTreeMap<String, Vec<u8>>) {
    let wanted: BTreeSet<PathBuf> = files.keys().map(|p| dir.join(p)).collect();
    let mut there = Vec::new();
    files_below(dir, &mut there);
    let out = dir.join("out");
    let is_stale = |p: &&PathBuf| !wanted.contains(*p) && !p.starts_with(&out);
    for old in there.iter().filter(is_stale) {
        std::fs::remove_file(old).unwrap();
    }
    for (path, bytes) in files {
        write_changed(&dir.join(path), bytes);
    }
}

pub fn file_map(files: &FileSet) -> BTreeMap<String, Vec<u8>> {
    files
        .iter()
        .map(|(p, b)| (p.to_string(), b.to_vec()))
        .collect()
}

pub fn dir_map(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut paths = Vec::new();
    files_below(dir, &mut paths);
    paths
        .into_iter()
        .map(|p| {
            let name = p
                .strip_prefix(dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            (name, std::fs::read(&p).unwrap())
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

/// The `swift` command: `VELD_SWIFT`, then `PATH`.
pub fn swift_command() -> Command {
    Command::new(std::env::var("VELD_SWIFT").unwrap_or_else(|_| "swift".into()))
}

pub fn succeeds(cmd: &mut Command) -> bool {
    veld_test_support::run_limited(cmd, Duration::from_secs(60))
        .is_ok_and(|out| out.status.success())
}

/// Skips a test, or fails it with `VELD_REQUIRE_TOOLCHAINS=1`.
pub fn missing(what: &str) {
    assert!(
        std::env::var("VELD_REQUIRE_TOOLCHAINS").as_deref() != Ok("1"),
        "toolchain required: {what}"
    );
    eprintln!("SKIPPED: {what}");
}

/// Runs `cmd` with a time limit and returns its output, which must be a success.
pub fn run_ok(cmd: &mut Command, what: &str, limit: Duration) -> String {
    let out = veld_test_support::run_limited(cmd, limit)
        .unwrap_or_else(|e| panic!("{what} did not finish: {e:?}"));
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.status.success(),
        "{what} failed\n{}",
        tail(&text, 12_000)
    );
    text
}

/// The end of a long text, cut at a character boundary.
fn tail(text: &str, max: usize) -> &str {
    let mut at = text.len().saturating_sub(max);
    while !text.is_char_boundary(at) {
        at += 1;
    }
    &text[at..]
}

// ---------------------------------------------------------------------------
// The Node servers of tests/toolchain/ts
// ---------------------------------------------------------------------------

fn ts_dir() -> PathBuf {
    repo_root().join("tests/toolchain/ts")
}

/// Whether `node` and the packages of `tests/toolchain/ts` are there, else a reason.
pub fn node_missing() -> Option<String> {
    if !succeeds(Command::new("node").arg("--version")) {
        return Some("`node` is not on PATH".into());
    }
    let packages = ["typescript/bin/tsc", "ws/package.json"];
    let modules = ts_dir().join("node_modules");
    packages
        .iter()
        .find(|p| !modules.join(p).exists())
        .map(|p| {
            format!(
                "{} is missing; run `npm ci` in tests/toolchain/ts",
                modules.join(p).display()
            )
        })
}

/// Compiles the scripts and the generated trees below `ts/.work/<name>` and returns the folder.
pub fn build_node(name: &str, scripts: &[&str], trees: &[(&str, FileSet)]) -> PathBuf {
    let work = ts_dir().join(".work").join(name);
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (dir, tree) in trees {
        for (path, bytes) in file_map(tree) {
            files.insert(format!("{dir}/{path}"), bytes);
        }
    }
    for script in scripts {
        let path = repo_root().join("tests/toolchain").join(script);
        let file = path.file_name().unwrap().to_string_lossy().into_owned();
        files.insert(file, std::fs::read(&path).unwrap());
    }
    let mut include = vec!["*.ts".to_string()];
    include.extend(trees.iter().map(|(dir, _)| format!("{dir}/**/*.ts")));
    let config = json!({
        "compilerOptions": {
            "strict": true, "target": "ES2022", "lib": ["ES2022"], "types": ["node"],
            "module": "commonjs", "moduleResolution": "node10", "esModuleInterop": true,
            "skipLibCheck": true, "outDir": "out", "rootDir": "."
        },
        "include": include
    });
    files.insert("tsconfig.json".into(), config.to_string().into_bytes());
    sync_dir(&work, &files);
    run_ok(
        Command::new("node")
            .arg(ts_dir().join("node_modules/typescript/bin/tsc"))
            .args(["-p", "tsconfig.json"])
            .current_dir(&work),
        "tsc",
        Duration::from_secs(300),
    );
    work
}

/// A client for TypeScript, which `flaky.ts` takes a signature from.
pub fn typescript_client(ir: &Ir, services: &[&str]) -> FileSet {
    let req = GenRequest {
        ir,
        role: Role::Client,
        services: services.iter().map(|n| service_id(ir, n)).collect(),
        consumes: vec![],
        framework: None,
    };
    veld_emit_typescript::TypeScript
        .generate_dyn(&req, &veld_codegen::with_target_name(&Value::Null, "t"))
        .unwrap_or_else(|d| panic!("generation failed: {d:?}"))
}

/// A running server. Dropping it ends the process.
pub struct Server {
    _tree: ProcessTree,
    pub url: String,
}

/// Starts `node out/<script>.js`, which prints `PORT=<n>` and serves until its stdin closes.
pub fn start_node(work: &Path, script: &str) -> Server {
    let log = work.join(format!("{script}.log"));
    let mut cmd = Command::new("node");
    cmd.arg(format!("out/{script}.js"))
        .current_dir(work)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(&log).unwrap());
    let mut tree = ProcessTree::spawn(&mut cmd).unwrap_or_else(|e| panic!("{script}: {e}"));
    let mut line = String::new();
    BufReader::new(tree.child_mut().stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line
        .trim()
        .strip_prefix("PORT=")
        .unwrap_or_else(|| panic!("{script} gave no port: {line:?}; log: {}", log.display()));
    Server {
        url: format!("http://127.0.0.1:{port}"),
        _tree: tree,
    }
}
