#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::collections::BTreeMap;
use veld_codegen::{DynGenerator, GenRequest, Role};
use veld_compiler::{CompileInput, PackageInput, SourceFile, compile};
use veld_emit_rust::Rust;
use veld_ir::PackageKind;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (path, package, role, out, opts) = (&a[1], &a[2], &a[3], &a[4], &a[5]);
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let text = std::fs::read_to_string(root.join(path)).unwrap();
    let o = compile(&CompileInput {
        packages: vec![PackageInput {
            name: package.clone(),
            kind: PackageKind::Service,
            files: vec![SourceFile {
                path: format!("{package}.veld"),
                text,
            }],
            base_url: None,
        }],
        consumes: BTreeMap::new(),
    });
    let ir = o.ir.clone().unwrap_or_else(|| panic!("{}", o.render()));
    let role = if role == "client" {
        Role::Client
    } else {
        Role::Server
    };
    let all: Vec<_> = ir.services.iter().map(|s| s.id).collect();
    let req = GenRequest {
        ir: &ir,
        role,
        services: all,
        consumes: vec![],
        framework: None,
    };
    let opts: serde_json::Value = serde_json::from_str(opts).unwrap();
    let target = opts["crate-name"].as_str().unwrap().to_string();
    let opts = veld_codegen::with_target_name(&opts, &target);
    let files = Rust
        .generate_dyn(&req, &opts)
        .unwrap_or_else(|d| panic!("{d:?}"));
    for (p, b) in files.iter() {
        let t = std::path::Path::new(out).join(p);
        std::fs::create_dir_all(t.parent().unwrap()).unwrap();
        std::fs::write(t, b).unwrap();
    }
}
