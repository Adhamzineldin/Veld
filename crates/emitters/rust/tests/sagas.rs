//! Sagas in the generated Rust server (`spec/platform.md` sections 17 to 21,
//! `spec/targets/rust.md` section 20): snapshots of the generated files, what a contract without a
//! saga does not get, the option that opts in, and the toolchain tests: every case of the script
//! vectors and every saga example through the generated orchestrator, a saga over real requests
//! between generated services, and the gate of section 21 (stop after every save, resume).
//!
//! Without `cargo` the toolchain tests are skipped unless `VELD_REQUIRE_TOOLCHAINS=1`. They are
//! written to be run once, at the end.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use serde_json::json;
use veld_codegen::{FileSet, Role};
use veld_ir::Ir;

const CHECKOUT: &str = "tests/toolchain/contract/sagas/checkout.veld";
const SHOP: &str = "tests/toolchain/contract/sagas/shop.veld";

fn options(extra: serde_json::Value) -> serde_json::Value {
    let mut o = json!({ "crate-name": "checkout-server", "sagas": "experimental" });
    o.as_object_mut()
        .unwrap()
        .extend(extra.as_object().cloned().unwrap_or_default());
    o
}

fn checkout_ir() -> Ir {
    compile_path(CHECKOUT, "checkout")
}

fn shop_ir() -> Ir {
    compile_path(SHOP, "shop")
}

/// The server of `service`: the services its sagas call are consumed by the generator itself.
fn server(ir: &Ir, service: &str, extra: serde_json::Value) -> FileSet {
    run(
        ir,
        Role::Server,
        vec![service_id(ir, service)],
        vec![],
        None,
        options(extra),
    )
}

/// Writes the fixtures of the compile check below `VELD_SAGAS_OUT`. Not a test of anything: it
/// exists so that the generated crates can be compiled by hand.
#[test]
#[ignore = "writes the generated crates for a by-hand compile check"]
fn write_fixtures() {
    let Ok(out) = std::env::var("VELD_SAGAS_OUT") else {
        return;
    };
    let out = std::path::PathBuf::from(out);
    let ir = checkout_ir();
    write_files(&out.join("checkout"), &server(&ir, "Checkout", json!({})));
    let ir = shop_ir();
    write_files(
        &out.join("shop"),
        &server(&ir, "Shop", json!({ "crate-name": "shop-server" })),
    );
}
