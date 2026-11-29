#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::collections::BTreeMap;
use veld_codegen::{DynGenerator, GenRequest, Role};
use veld_compiler::{CompileInput, PackageInput, SourceFile, compile};
use veld_emit_rust::Rust;
use veld_ir::PackageKind;

fn main() {
    let out = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let list = [
        "tests/rules/endpoints/policies.veld",
        "tests/rules/endpoints/bookings.veld",
        "tests/rules/endpoints/transitions.veld",
        "tests/toolchain/contract/platform_p1/audit.veld",
        "tests/toolchain/contract/platform_p1/all_four.veld",
        "tests/toolchain/contract/platform_p1/visibility.veld",
        "tests/toolchain/contract/platform_p1/tenancy.veld",
        "tests/toolchain/contract/platform_p1/limits.veld",
        "tests/toolchain/contract/platform_p2/all_four.veld",
        "tests/toolchain/contract/platform_p2/flags_events.veld",
        "tests/toolchain/contract/platform_p2/timed.veld",
        "tests/toolchain/contract/platform_p2/service_levels.veld",
        "tests/toolchain/contract/platform_p2/outbox_four.veld",
        "tests/toolchain/contract/platform_p4/capture.veld",
        "tests/toolchain/contract/platform_p4/no_values.veld",
        "tests/toolchain/contract/platform_p4/retention.veld",
        "tests/wire/redaction/contract.veld",
    ];
    for (i, path) in list.iter().enumerate() {
        let text = std::fs::read_to_string(root.join(path)).unwrap();
        let o = compile(&CompileInput {
            packages: vec![PackageInput {
                name: "pkg".into(),
                kind: PackageKind::Service,
                files: vec![SourceFile {
                    path: "pkg.veld".into(),
                    text,
                }],
                base_url: None,
            }],
            consumes: BTreeMap::new(),
        });
        let Some(ir) = o.ir else {
            eprintln!("skip {path}");
            continue;
        };
        for role in [Role::Server, Role::Client] {
            for testing in [false, true] {
                if testing && role == Role::Client {
                    continue;
                }
                let all: Vec<_> = ir.services.iter().map(|s| s.id).collect();
                let req = GenRequest {
                    ir: &ir,
                    role,
                    services: all,
                    consumes: vec![],
                    framework: None,
                };
                let opts = veld_codegen::with_target_name(
                    &serde_json::json!({"crate-name": "gen-x", "testing": testing}),
                    "gen-x",
                );
                match Rust.generate_dyn(&req, &opts) {
                    Ok(files) => {
                        let dir = out.join(format!("{i}-{}-{testing}", role.name()));
                        for (p, b) in files.iter() {
                            let t = dir.join(p);
                            std::fs::create_dir_all(t.parent().unwrap()).unwrap();
                            std::fs::write(t, b).unwrap();
                        }
                    }
                    Err(d) => eprintln!("{path} {} {testing}: {} diag", role.name(), d.len()),
                }
            }
        }
    }
}
