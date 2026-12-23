//! The generated MCP server (`mcp = true` of the `typescript` client, `spec/mcp.md` section 5):
//! compiled strictly for every contract of the toolchain tests, and run against a fetch that
//! records what the generated client sends (`tests/toolchain/ts/mcp_server.ts`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::path::Path;
use std::process::Command;

use common::toolchain::{compile_path, run, scratch, toolchain_dir, tsc_path};
use common::*;
use serde_json::{Value, json};
use veld_ir::Ir;
use veld_project::output::{WriteOptions, write};

const CONTRACT: &str = "tests/toolchain/contract/mcp.veld";

fn client(ir: &Ir, edition: &str) -> veld_codegen::FileSet {
    gen_client_with(ir, &json!({ "typescript": edition, "mcp": true }))
}

fn tsc(tsc: &Path, work: &Path, options: &Value, include: &[&str]) {
    let config = json!({ "compilerOptions": options, "include": include });
    std::fs::write(work.join("tsconfig.json"), config.to_string()).unwrap();
    run(
        Command::new("node")
            .arg(tsc)
            .args(["-p", "tsconfig.json"])
            .current_dir(work),
        "tsc",
    );
}

#[test]
fn it_is_generated_only_when_asked_for_and_with_the_exported_tools() {
    let ir = compile_path(CONTRACT);
    let plain = gen_client(&ir);
    assert!(plain.get("mcp.ts").is_none() && plain.get("runtime/mcp.ts").is_none());
    let files = client(&ir, "es2020");
    let all: Vec<_> = ir.services.iter().map(|s| s.id).collect();
    let ts = text(&files, "mcp.ts").replace("\n      ", "\n");
    for tool in veld_codegen::mcp::tools(&ir, &all) {
        let json = serde_json::to_string_pretty(&tool.definition).unwrap();
        // The generated text has the document indented by two units and one property.
        let first = json.lines().nth(1).unwrap().trim();
        assert!(ts.contains(first), "{first}");
        let description = json
            .lines()
            .find(|l| l.contains("\"description\""))
            .unwrap();
        assert!(ts.contains(description.trim()), "{description}");
    }
}

/// No types package and only the language library, for the contracts with the awkward names, the
/// rules, the streams and the renamed fields.
#[test]
fn every_contract_compiles_strictly() {
    let Some(tsc_js) = tsc_path() else { return };
    let contracts = [
        ("standard", standard_ir()),
        ("hazards", hazards_ir()),
        ("streaming", streaming_ir()),
        ("rules", rules_ir()),
        ("equality", equality_ir()),
        ("mcp", compile_path(CONTRACT)),
        (
            "version",
            compile_path("tests/toolchain/contract/version_idempotency/shelves.veld"),
        ),
        (
            "derived",
            compile_path("tests/toolchain/contract/derived/shop.veld"),
        ),
        (
            "flags",
            compile_path("tests/toolchain/contract/platform_p2/flags.veld"),
        ),
    ];
    for (edition, target) in TARGETS {
        let guard = scratch("mcp-compile-");
        for (name, ir) in &contracts {
            let files = client(ir, edition);
            write(&guard.path().join(name), &files, &WriteOptions::default()).unwrap();
        }
        let options = json!({
            "strict": true, "target": target, "lib": [target],
            "types": [], "module": "commonjs", "moduleResolution": "node10", "noEmit": true,
            "skipLibCheck": false, "forceConsistentCasingInFileNames": true
        });
        tsc(&tsc_js, guard.path(), &options, &["**/*.ts"]);
    }
}

#[test]
fn an_agent_calls_the_endpoints_through_the_generated_client() {
    let Some(tsc_js) = tsc_path() else { return };
    for (edition, target) in TARGETS {
        let guard = scratch("mcp-run-");
        let work = guard.path();
        let files = client(&compile_path(CONTRACT), edition);
        write(&work.join("client"), &files, &WriteOptions::default()).unwrap();
        std::fs::copy(
            toolchain_dir().join("mcp_server.ts"),
            work.join("mcp_server.ts"),
        )
        .unwrap();
        let options = json!({
            "strict": true, "target": target, "lib": [target, "dom"], "types": ["node"],
            "module": "commonjs", "moduleResolution": "node10", "esModuleInterop": true,
            "skipLibCheck": true, "outDir": "dist", "rootDir": "."
        });
        tsc(&tsc_js, work, &options, &["**/*.ts"]);
        run(
            Command::new("node")
                .arg("dist/mcp_server.js")
                .current_dir(work),
            "mcp_server.ts",
        );
    }
}
