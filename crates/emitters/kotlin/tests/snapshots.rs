//! Snapshots of the generated files a reader sees first. The compiler and the round trips are in
//! `toolchain.rs`; these are for the eyes: layout, comments and names.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::{compile_source, generate, messages_ir, orders_ir, read, text};
use veld_codegen::FileSet;

fn snapshot(prefix: &str, files: &FileSet, paths: &[&str]) {
    let list: Vec<&str> = files.paths().collect();
    insta::assert_snapshot!(format!("{prefix}_files"), list.join("\n"));
    for path in paths {
        let name = path.rsplit('/').next().unwrap().replace('.', "_");
        insta::assert_snapshot!(format!("{prefix}_{name}"), text(files, path));
    }
}

#[test]
fn orders() {
    let files = generate(&orders_ir("orders", &|s| s.to_string()), None, "gen");
    snapshot(
        "orders",
        &files,
        &[
            "README.md",
            "gen/orders/Order.kt",
            "gen/orders/Status.kt",
            "gen/orders/Payment.kt",
            "gen/orders/OutOfStock.kt",
            "gen/orders/Constants.kt",
            "gen/orders/OrdersClient.kt",
        ],
    );
}

#[test]
fn streaming() {
    let ir = compile_source(
        "live",
        &read("tests/toolchain/contract/streaming/live.veld"),
    );
    let files = generate(&ir, Some("okhttp"), "gen");
    snapshot(
        "streaming",
        &files,
        &["README.md", "gen/live/LiveClient.kt"],
    );
}

#[test]
fn rules() {
    let ir = compile_source("shop", &read("tests/toolchain/contract/derived/shop.veld"));
    let files = generate(&ir, None, "gen");
    snapshot("derived", &files, &["gen/shop/Cart.kt"]);
    let ir = compile_source(
        "rooms",
        &read("tests/toolchain/contract/platform_p2/flags.veld"),
    );
    let files = generate(&ir, None, "gen");
    snapshot(
        "flags",
        &files,
        &[
            "gen/rooms/Phase.kt",
            "gen/rooms/Policies.kt",
            "gen/rooms/RoomsClient.kt",
        ],
    );
    let ir = compile_source("bookings", &read("tests/rules/endpoints/timed.veld"));
    let files = generate(&ir, None, "gen");
    snapshot("timed", &files, &["gen/bookings/BookingStatus.kt"]);
}

#[test]
fn messages() {
    let files = generate(&messages_ir(), None, "gen");
    snapshot(
        "messages",
        &files,
        &["README.md", "gen/bookings/Messages.kt"],
    );
}
