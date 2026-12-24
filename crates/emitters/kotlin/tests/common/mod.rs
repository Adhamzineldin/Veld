//! Shared helpers: compile the fixture contracts and run the Kotlin generator.
#![allow(dead_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Value, json};
use veld_codegen::{DynGenerator, FileSet, GenDiagnostic, GenRequest, Role};
use veld_compiler::messages::{CatalogFile, Catalogs, MemberCatalogs, compile_with_catalogs};
use veld_compiler::{CompileInput, PackageInput, SourceFile, compile};
use veld_emit_kotlin::Kotlin;
use veld_ir::{Ir, PackageKind, ServiceId};

pub mod android;
pub mod fixtures;
pub mod kotlin;
pub mod node;

pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// The text of a file of the repository, with line feeds only.
pub fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

fn package(name: &str, files: &[(&str, String)], base_url: Option<&str>) -> PackageInput {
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
        base_url: base_url.map(str::to_string),
    }
}

/// Compiles the files of one package.
pub fn compile_files(name: &str, files: &[(&str, String)]) -> Ir {
    let input = CompileInput {
        packages: vec![package(name, files, None)],
        consumes: BTreeMap::new(),
    };
    let out = compile(&input);
    let rendered = out.render();
    out.ir
        .unwrap_or_else(|| panic!("{name} does not compile:\n{rendered}"))
}

/// Compiles `text` as the only file of the package `name`.
pub fn compile_source(name: &str, text: &str) -> Ir {
    compile_files(name, &[(&*format!("{name}.veld"), text.to_string())])
}

/// The realistic contract: the package `name` with the sources of `orders`, which `patch` may edit,
/// and `iam`, which it calls.
pub fn orders_ir(name: &str, patch: &dyn Fn(&str) -> String) -> Ir {
    let dir = "tests/toolchain/contract";
    let users = [("users.veld", read(&format!("{dir}/iam/users.veld")))];
    let orders =
        ["catalog.veld", "orders.veld"].map(|f| (f, patch(&read(&format!("{dir}/orders/{f}")))));
    let input = CompileInput {
        packages: vec![
            package("iam", &users, Some("http://iam:3001")),
            package(name, &orders, None),
        ],
        consumes: BTreeMap::from([(name.to_string(), vec!["iam".to_string()])]),
    };
    let out = compile(&input);
    let rendered = out.render();
    out.ir
        .unwrap_or_else(|| panic!("orders does not compile:\n{rendered}"))
}

/// The contract of the message goldens (`tests/wire/messages`) with its catalogs.
pub fn messages_ir() -> Ir {
    let dir = "tests/wire/messages/workspace";
    let files = ["ar.toml", "pt-br.toml"].map(|name| CatalogFile {
        name: name.into(),
        text: read(&format!("{dir}/messages/{name}")),
    });
    let member = MemberCatalogs {
        dir: "messages".into(),
        files: files.into(),
    };
    let text = read(&format!("{dir}/contracts/bookings.veld"));
    let input = CompileInput {
        packages: vec![package("bookings", &[("bookings.veld", text)], None)],
        consumes: BTreeMap::new(),
    };
    let catalogs = Catalogs::from([("bookings".to_owned(), member)]);
    compile_with_catalogs(&input, None, &BTreeMap::new(), &catalogs)
        .ir
        .unwrap()
}

/// `source` without its `ws` endpoints and their doc comments.
pub fn without_ws(source: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut docs: Vec<&str> = Vec::new();
    for line in source.lines() {
        let text = line.trim_start();
        if line.len() != text.len() && text.starts_with("///") {
            docs.push(line);
        } else if text.starts_with("ws ") {
            docs.clear();
        } else {
            out.append(&mut docs);
            out.push(line);
        }
    }
    out.join("\n")
}

pub fn all_services(ir: &Ir) -> Vec<ServiceId> {
    ir.services.iter().map(|s| s.id).collect()
}

/// Runs the generator for every service of `ir`.
pub fn try_generate(
    ir: &Ir,
    framework: Option<&str>,
    options: &Value,
) -> Result<FileSet, Vec<GenDiagnostic>> {
    let req = GenRequest {
        ir,
        role: Role::Client,
        services: all_services(ir),
        consumes: vec![],
        framework: framework.map(str::to_string),
    };
    Kotlin.generate_dyn(&req, options)
}

/// The client of every service of `ir`, in the base package `base`.
pub fn generate(ir: &Ir, framework: Option<&str>, base: &str) -> FileSet {
    try_generate(ir, framework, &json!({ "package": base }))
        .unwrap_or_else(|d| panic!("{base}: generation failed: {d:?}"))
}

/// The text of a generated file.
pub fn text(files: &FileSet, path: &str) -> String {
    let bytes = files.get(path).unwrap_or_else(|| {
        let all: Vec<&str> = files.paths().collect();
        panic!("no generated file {path} in {all:#?}")
    });
    String::from_utf8(bytes.to_vec()).unwrap()
}
