//! A WebSocket endpoint that can send a `@visible` field or a tenant-scoped value in generated Rust
//! (`spec/platform.md` section 9.2, `spec/targets/rust.md` section 18.8): it is generated, not `E0801`;
//! each message the server sends is shown to the caller and tenant-checked as a response is; a
//! violation of a message the client sent has its `messageKey`. The contract is
//! `tests/toolchain/contract/rust_align/ws_shapes.veld` with one catalog `ar`; the production
//! handler runs in `tests/toolchain/rust/ws-shapes-harness`.
//!
//! Without `cargo` the toolchain test is skipped unless `VELD_REQUIRE_TOOLCHAINS=1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::collections::BTreeMap;

use common::*;
use serde_json::json;
use veld_codegen::{FileSet, Role};
use veld_compiler::messages::{CatalogFile, Catalogs, MemberCatalogs, compile_with_catalogs};
use veld_compiler::{CompileInput, PackageInput, SourceFile};
use veld_ir::{Ir, PackageKind};

const CONTRACT: &str = "tests/toolchain/contract/rust_align/ws_shapes.veld";

fn room_ir() -> Ir {
    let text = std::fs::read_to_string(repo_root().join(CONTRACT)).unwrap();
    let catalogs: Catalogs = [(
        "room".to_owned(),
        MemberCatalogs {
            dir: "messages".into(),
            files: vec![CatalogFile {
                name: "ar.toml".into(),
                text: "\"room/Note.shortText\" = \"demasiado largo\"\n".into(),
            }],
        },
    )]
    .into();
    let out = compile_with_catalogs(
        &CompileInput {
            packages: vec![PackageInput {
                name: "room".into(),
                kind: PackageKind::Service,
                files: vec![SourceFile {
                    path: "room.veld".into(),
                    text,
                }],
                base_url: None,
            }],
            consumes: BTreeMap::new(),
        },
        None,
        &BTreeMap::new(),
        &catalogs,
    );
    assert!(
        out.diagnostics.iter().all(|d| !d.is_error()),
        "{}",
        out.render()
    );
    out.ir.unwrap()
}

fn server(ir: &Ir) -> FileSet {
    run(
        ir,
        Role::Server,
        ir.services.iter().map(|s| s.id).collect(),
        vec![],
        None,
        json!({ "crate-name": "room-server" }),
    )
}

/// A `ws` endpoint with a `@visible` field and a tenant-scoped value is generated, with the
/// runtime that shows and tenant-checks each message and keys each violation; a server without a
/// `ws` endpoint and one without visibility or tenancy keep the runtime they had.
#[test]
fn a_ws_endpoint_that_can_send_a_visible_or_tenant_value_is_generated() {
    let ir = room_ir();
    let files = server(&ir);
    let core = text(&files, "src/veld/server.rs");
    for word in [
        "fn shape_message(",
        "fn with_caller(",
        "self.io.rules.shape_message(self.ep, schema, &wire, caller)",
        "io.with_caller(&ctx)",
    ] {
        assert!(core.contains(word), "`{word}` is missing");
    }
    // The clock the `@visible` rules read is there although the contract has no endpoint rule.
    assert!(text(&files, "src/veld/rules/mod.rs").contains("pub fn clock_ms("));
    // An audited `ws` endpoint is still refused.
    let plain = compile_path("tests/toolchain/contract/streaming/live.veld", "live");
    let core = text(&server_of(&plain), "src/veld/server.rs").to_string();
    assert!(
        !core.contains("fn shape_message("),
        "no shapes without visibility or tenancy"
    );
}

fn server_of(ir: &Ir) -> FileSet {
    run(
        ir,
        Role::Server,
        ir.services.iter().map(|s| s.id).collect(),
        vec![],
        None,
        json!({ "crate-name": "live-server" }),
    )
}

/// The production handler over real sockets (`tests/toolchain/rust/ws-shapes-harness`): the
/// secret for an admin only, a value of another tenant ends the conversation with `Internal`, and a
/// violation of a message has its `messageKey`.
#[test]
fn the_production_handler_shows_and_checks_each_message() {
    if !cargo_or_skip() {
        return;
    }
    let ir = room_ir();
    let files = server(&ir);
    let client = gen_client(&ir, "room-client", None);
    let ws = harness_workspace("ws-shapes-ws", &files, &client, "ws-shapes-harness");
    build_lint_and_run(
        &ws,
        ("room-server", "room-client", "ws-shapes-harness"),
        &[],
        "ws shapes ok",
    );
}
