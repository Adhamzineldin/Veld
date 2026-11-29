//! A declaration called like a type the generator emits itself generates and builds in Rust
//! (`spec/targets/rust.md`, "Names that clash"): the types of a service live in a module of their
//! own and name the contract's types by their full path.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;

#[test]
fn a_model_called_like_the_request_struct_of_an_endpoint_builds() {
    if !cargo_or_skip() {
        return;
    }
    let text = "model HoldRequest { roomId: string }\nmodel Hold { id: string }\nerror RoomFull 409 { capacity: int }\nmodel RoomsService { a: string }\nmodel RoomsHandler { a: string }\nmodel RoomsHooks { a: string }\nmodel RoomsClient { a: string }\n\nservice Rooms at \"/rooms\" {\n  post \"/hold\" hold(body: HoldRequest) -> Hold | RoomFull\n  post \"/s\" other(body: RoomsService) -> RoomsHandler\n  post \"/h\" more(body: RoomsHooks) -> RoomsClient\n}\n";
    let ir = compile_text(text, "rooms");
    let server = gen_server(&ir, "Rooms", &[], "clash-server");
    let client = gen_client(&ir, "clash-client", None);
    let ws = work_dir().join("name-clash");
    let _ = std::fs::remove_dir_all(&ws);
    write_files(&ws.join("server"), &server);
    write_files(&ws.join("client"), &client);
    std::fs::write(
        ws.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"server\", \"client\"]\n",
    )
    .unwrap();
    let lock = repo_root().join("tests/toolchain/rust/Cargo.lock");
    if lock.exists() {
        std::fs::copy(&lock, ws.join("Cargo.lock")).unwrap();
    }
    run_ok(&mut cargo(&ws, &["build", "--workspace"]), "cargo build");
    let clippy = [
        "clippy",
        "--all-targets",
        "-p",
        "clash-server",
        "-p",
        "clash-client",
        "--",
        "-D",
        "warnings",
    ];
    run_ok(&mut cargo(&ws, &clippy), "cargo clippy");
}
