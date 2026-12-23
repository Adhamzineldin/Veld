//! The contracts the toolchain tests compile, all in one run of the compiler.

use std::path::{Path, PathBuf};

use veld_codegen::FileSet;
use veld_ir::{Ir, Method};
use veld_rules::vectors::{Case, load_cases};

use super::{
    compile_files, compile_source, messages_ir, orders_ir, read, repo_root, try_generate,
    without_ws,
};

/// A contract, and how its client is generated.
pub struct Fixture {
    /// The base package.
    pub base: String,
    pub ir: Ir,
    pub framework: Option<&'static str>,
    pub validate: bool,
}

impl Fixture {
    fn new(base: &str, ir: Ir) -> Self {
        let ws = ir
            .services
            .iter()
            .flat_map(|s| &s.endpoints)
            .any(|e| e.method == Method::Ws);
        Fixture {
            base: format!("gen.{base}"),
            ir,
            framework: ws.then_some("okhttp"),
            validate: true,
        }
    }

    fn okhttp(mut self) -> Self {
        self.framework = Some("okhttp");
        self
    }

    pub fn files(&self) -> FileSet {
        let options = serde_json::json!({ "package": self.base, "validate": self.validate });
        try_generate(&self.ir, self.framework, &options)
            .unwrap_or_else(|d| panic!("{}: {d:?}", self.base))
    }
}

/// The groups of vector files. The files of a group share a package, so two files that declare a
/// model of the same name are in different groups.
pub const VECTORS: [&str; 5] = ["core", "derived", "flags", "rollout", "rollout_off"];

fn in_group(group: &str, stem: &str) -> bool {
    if group == "core" {
        !VECTORS[1..].contains(&stem)
    } else {
        stem == group
    }
}

/// The stems of the vector files of a group.
fn vector_files(group: &str) -> Vec<String> {
    let dir = repo_root().join("tests/rules/core");
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .filter(|stem| in_group(group, stem))
        .collect();
    out.sort();
    assert!(!out.is_empty(), "no vectors in {group}");
    out
}

/// Every case of a group.
pub fn vector_cases(group: &str) -> Vec<Case> {
    vector_files(group)
        .iter()
        .flat_map(|stem| load_cases(&read(&format!("tests/rules/core/{stem}.json"))).unwrap())
        .collect()
}

/// The contracts of a group, and a service that takes each of their models and unions.
pub fn vector_ir(group: &str) -> Ir {
    let mut files = Vec::new();
    let mut uses = String::new();
    let mut probes = String::new();
    for stem in vector_files(group) {
        let text = read(&format!("tests/rules/core/{stem}.veld"));
        let names: Vec<String> = text.lines().filter_map(declared).collect();
        if !names.is_empty() {
            uses.push_str(&format!("use {stem}.{{{}}}\n", names.join(", ")));
        }
        for name in names {
            let n = probes.lines().count();
            probes.push_str(&format!("  post \"/p{n}\" probe{n}(body: {name}) -> 204\n"));
        }
        files.push((format!("{stem}.veld"), text));
    }
    let probe = format!("{uses}\nservice Probe at \"/probe\" {{\n{probes}}}\n");
    files.push(("zz_probe.veld".into(), probe));
    let files: Vec<(&str, String)> = files.iter().map(|(p, t)| (p.as_str(), t.clone())).collect();
    compile_files("t", &files)
}

/// The name of the model or union a line declares.
fn declared(line: &str) -> Option<String> {
    let mut words = line.split_whitespace();
    matches!(words.next(), Some("model" | "union")).then(|| words.next().map(str::to_string))?
}

/// Every contract of the toolchain tests: the ones the test programs call, under a short name, and
/// every other one of `tests/toolchain/contract` and `tests/rules/endpoints`.
pub fn fixtures() -> Vec<Fixture> {
    let same = |s: &str| s.to_string();
    let changed = |s: &str| {
        s.replace(
            "error OutOfStock 409 {\n  sku: string\n}",
            "error OutOfStock 409 {\n  sku: string\n  warehouse: string\n}",
        )
    };
    let shop = || compile_source("shop", &read("tests/toolchain/contract/equality/shop.veld"));
    let live = read("tests/toolchain/contract/streaming/live.veld");
    let probe = || compile_source("probe", &read("tests/toolchain/kotlin/probe.veld"));
    let bookings = read("tests/toolchain/contract/rules/bookings.veld");
    let names = read("tests/toolchain/kotlin/names.veld");
    let greeter = read("tests/toolchain/contract/validate/greeter.veld");
    let mut out = vec![
        Fixture::new("ca", orders_ir("orders", &same)),
        Fixture::new("cb", orders_ir("orders", &same)).okhttp(),
        Fixture::new("cc", orders_ir("orders", &changed)),
        Fixture::new("cd", orders_ir("warehouse", &same)),
        Fixture::new("ma", shop()),
        Fixture::new("mb", shop()),
        Fixture::new("sse", compile_source("live", &without_ws(&live))),
        Fixture::new("ws", compile_source("live", &live)),
        Fixture::new("probe", probe()),
        Fixture::new("probeok", probe()).okhttp(),
        Fixture::new("names", compile_source("names", &names)),
        Fixture::new("msg", messages_ir()),
        Fixture::new("book", compile_source("bookings", &bookings)),
        Fixture {
            validate: false,
            ..Fixture::new("nv", compile_source("greeter", &greeter))
        },
    ];
    for group in VECTORS {
        out.push(Fixture::new(&format!("v_{group}"), vector_ir(group)));
    }
    for dir in ["toolchain/contract", "rules/endpoints"] {
        let mut found = Vec::new();
        contracts(&repo_root().join("tests").join(dir), &mut found);
        found.sort();
        for (path, name) in found {
            let text = std::fs::read_to_string(&path).unwrap();
            out.push(Fixture::new(&name, compile_source(&name, &text)));
        }
    }
    out
}

/// The `.veld` files under `dir` that are a package on their own, each with a name made of folder
/// and file.
fn contracts(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if stem != "orders" && stem != "iam" {
                contracts(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "veld") {
            let folder = dir.file_name().unwrap().to_string_lossy().into_owned();
            out.push((path, format!("{folder}_{stem}")));
        }
    }
}
