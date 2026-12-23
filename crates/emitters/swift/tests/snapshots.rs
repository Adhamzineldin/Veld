//! Snapshots of the generated package.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{contract_ir, orders_ir, swift, text};
use serde_json::Value;
use veld_codegen::FileSet;

const SOURCES: &str = "Sources/VeldGenerated";

fn snapshot(name: &str, files: &FileSet, paths: &[&str]) {
    insta::assert_snapshot!(
        format!("{name}_files"),
        files.paths().collect::<Vec<_>>().join("\n")
    );
    for path in paths {
        let full = format!("{SOURCES}/{path}");
        let file = path.rsplit('/').next().unwrap();
        insta::assert_snapshot!(format!("{name}_{file}"), text(files, &full));
    }
}

#[test]
fn orders() {
    let files = swift(&orders_ir("orders"), &Value::Null);
    insta::assert_snapshot!("orders_Package.swift", text(&files, "Package.swift"));
    insta::assert_snapshot!("orders_README.md", text(&files, "README.md"));
    let paths = [
        "Aliases.swift",
        "Orders/OrdersAPI.swift",
        "Orders/OrdersAPI+CreateOrder.swift",
        "Orders/OrdersAPI+Order.swift",
        "Orders/OrdersAPI+Status.swift",
        "Orders/OrdersAPI+OutOfStock.swift",
        "Orders/OrdersAPI+Payment.swift",
        "Orders/OrdersClient.swift",
    ];
    snapshot("orders", &files, &paths);
}

/// Invariants, derived fields, a state machine, policies, catalogs, versions, keys and limits.
#[test]
fn rules() {
    let ir = common::app_ir();
    let paths = [
        "App/AppAPI.swift",
        "App/AppAPI+Booking.swift",
        "App/AppAPI+Status.swift",
        "App/DeskClient.swift",
    ];
    let files = swift(&ir, &Value::Null);
    insta::assert_snapshot!("rules_README.md", text(&files, "README.md"));
    snapshot("rules", &files, &paths);
}

#[test]
fn streaming() {
    let ir = contract_ir("streaming", "live.veld", "streaming");
    let files = swift(&ir, &Value::Null);
    insta::assert_snapshot!("streaming_README.md", text(&files, "README.md"));
    snapshot("streaming", &files, &["Streaming/LiveClient.swift"]);
}
