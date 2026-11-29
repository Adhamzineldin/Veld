//! Message catalogs in the generated Rust server and client (`spec/targets/rust.md` section 19.3,
//! `spec/platform.md` section 22). The goldens are the workspace of `tests/wire/messages`, loaded the
//! way `crates/veld-rules/tests/messages.rs` loads it: through `compile_with_catalogs`, with the
//! catalogs of its `messages` directory.
//!
//! Without `cargo` the toolchain tests are skipped unless `VELD_REQUIRE_TOOLCHAINS=1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;

use common::*;
use serde_json::json;
use veld_codegen::{FileSet, Role};
use veld_compiler::messages::{CatalogFile, Catalogs, MemberCatalogs, compile_with_catalogs};
use veld_compiler::{CompileInput, PackageInput, SourceFile};
use veld_ir::{Ir, PackageKind};

fn workspace() -> PathBuf {
    repo_root().join("tests/wire/messages/workspace")
}

fn read(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

fn catalog_files() -> Vec<CatalogFile> {
    let mut files: Vec<CatalogFile> = std::fs::read_dir(workspace().join("messages"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .map(|p| CatalogFile {
            name: p.file_name().unwrap().to_str().unwrap().to_owned(),
            text: match p.file_name().and_then(|n| n.to_str()) {
                Some("ar.toml") => format!("{}\n{KEYS_AR}", read(&p)),
                Some("pt-br.toml") => format!("{}\n{KEYS_PT}", read(&p)),
                _ => read(&p),
            },
        })
        .collect();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    files
}

/// The service appended to the contract of the goldens: its body is a `Booking`, so that the
/// invariants of a `Booking` can be sent (they are only an output of the contract itself).
const INTAKE: &str = "
@auth(none)
service Intake at \"/intake\" {
  post \"/\" intake(body: Booking) -> 201 Booking
}
";

/// Added to the contract of the goldens for the alignment checks of the Rust target (they are not
/// part of the files the three targets share): a policy whose two `forbid`s have the same message,
/// so that the key of a denial can only come from the clause that denied, and a timed move that is
/// not due.
const KEYS: &str = "
policy Twin(user: User) {
  permit when true
  forbid when user.suspended
    message \"Twin\"
  forbid when user.banned
    message \"Twin\"
}

enum Stage {
  open, closed
  flow open -> closed after hours(1)
  final closed
}

model Ticket {
  id: uuid
  stage: Stage = .open
  openedAt: datetime
}

@auth(bearer)
service Tickets at \"/tickets\" {
  post \"/{id}/close\" close(id: uuid) -> Ticket {
    fact ticket: Ticket = id
    allow Twin(user)
    transition ticket.stage: open -> closed since ticket.openedAt
  }
}
";

/// An idempotent endpoint whose `require` fails after the key is held: its `422` is stored, and the
/// replay of it must be the answer that was stored, in the language it was stored in.
const REPLAY: &str = "
@auth(none)
service Notes at \"/notes\" {
  @idempotent
  post \"/{id}\" addNote(id: uuid, body: Payment) -> Booking {
    fact booking: Booking = id
    require body.amount > 0
      message \"The note must be positive\"
  }
}
";

/// What the catalog `ar` says of the second `Twin` clause (the first has no text in it) and of the
/// `require` of `addNote`.
const KEYS_AR: &str = "\"bookings/Twin.forbid2\" = \"the second twin\"\n\"bookings/Notes.addNote.require\" = \"ar: positive\"\n";

/// What the catalog `pt-br` says of the `require` of `addNote`.
const KEYS_PT: &str = "\"bookings/Notes.addNote.require\" = \"pt: positivo\"\n";

fn compile_member(text: String, package: &str, files: Vec<CatalogFile>) -> Ir {
    let catalogs: Catalogs = if files.is_empty() {
        Catalogs::new()
    } else {
        [(
            package.to_owned(),
            MemberCatalogs {
                dir: "messages".into(),
                files,
            },
        )]
        .into()
    };
    let out = compile_with_catalogs(
        &CompileInput {
            packages: vec![PackageInput {
                name: package.into(),
                kind: PackageKind::Service,
                files: vec![SourceFile {
                    path: format!("{package}.veld"),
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

fn workspace_ir(with_catalogs: bool) -> Ir {
    let text = format!(
        "{}{INTAKE}{KEYS}{REPLAY}",
        read(&workspace().join("contracts/bookings.veld"))
    );
    compile_member(
        text,
        "bookings",
        if with_catalogs {
            catalog_files()
        } else {
            Vec::new()
        },
    )
}

fn server(ir: &Ir) -> FileSet {
    run(
        ir,
        Role::Server,
        ir.services.iter().map(|s| s.id).collect(),
        vec![],
        None,
        json!({ "crate-name": "bookings-server" }),
    )
}

/// The 29 header rows and the 15 text rows through the runtime of the server and the client, the
/// catalogs the data holds against the IR's, and one request per kind of rule over the production
/// handler (an invariant with and without a message, two violations of which one is translated, a
/// shape issue, a named and an unnamed `require`, the version guard, a move, the three kinds of
/// denial, an `ensure` and the target check through the hook), with the text, the `messageKey` and
/// `Content-Language` of each language; and the client (its keys, the keys of its local check, a
/// response that carries `messageKey`).
#[test]
fn the_goldens_hold_over_the_production_handler_and_the_client() {
    if !cargo_or_skip() {
        return;
    }
    let ir = workspace_ir(true);
    let files = server(&ir);
    let client = gen_client(&ir, "bookings-client", None);
    let ws = harness_workspace("messages-http-ws", &files, &client, "messages-harness");
    let embedded = &ir
        .packages
        .iter()
        .find(|p| p.name == "bookings")
        .unwrap()
        .messages;
    let catalogs = ws.join("catalogs.json");
    std::fs::write(&catalogs, serde_json::to_string(embedded).unwrap()).unwrap();
    let cases = repo_root().join("tests/wire/messages/cases.json");
    build_lint_and_run(
        &ws,
        ("bookings-server", "bookings-client", "messages-harness"),
        &[cases.to_str().unwrap(), catalogs.to_str().unwrap()],
        "messages http ok",
    );
}

/// What a member with catalogs gets: the data file with the catalogs, the keys, the keys of the
/// denials and the fixed keys, the module in the package, the runtime file, and in a server the
/// catalogs of the dispatch.
#[test]
fn a_member_with_catalogs_gets_the_data_and_the_runtime() {
    let ir = workspace_ir(true);
    let files = server(&ir);
    let data = text(&files, "src/bookings/veld_messages.rs");
    for word in [
        "pub static CATALOGS: veld::messages::Catalogs",
        "(\"ar\", &[",
        "(\"pt-br\", &[",
        "\"bookings/Booking.endAfterStart\"",
        "\"bookings/Manage.forbid1\"",
        "\"bookings/Manage.forbid3\"",
        "fixed: [\"veld/transition\", \"veld/transition-not-due\", \"veld/version\", \"veld/not-permitted\"],",
    ] {
        assert!(data.contains(word), "`{word}` is missing:\n{data}");
    }
    assert!(text(&files, "src/bookings/mod.rs").contains("pub mod veld_messages;"));
    assert!(text(&files, "src/veld/mod.rs").contains("pub mod messages;"));
    let bookings = text(&files, "src/bookings/bookings_server.rs");
    assert!(
        bookings.contains("fn catalogs(&self) -> Option<&'static veld::messages::Catalogs>"),
        "{bookings}"
    );
    let core = text(&files, "src/veld/server.rs");
    for word in ["fn localized(", "fn accept_language(", "fn keyed("] {
        assert!(core.contains(word), "`{word}`");
    }
    // The client: the catalogs and the keys of its local check, no server code.
    let client = gen_client(&ir, "bookings-client", None);
    assert!(text(&client, "src/bookings/veld_messages.rs").contains("pub static CATALOGS"));
    assert!(
        text(&client, "src/bookings/intake_client.rs")
            .contains(".with_keys(&crate::bookings::veld_messages::CATALOGS)")
    );
    assert!(!text(&client, "src/veld/messages.rs").contains("pub fn localize("));
    assert!(text(&client, "src/veld/rules/mod.rs").contains("pub message_key: Option<String>"));
}

/// The key of a denial is the key of the clause that denied, carried by the verdict (`spec/platform.md`
/// section 22): two `forbid`s with one message are two keys, the server does not look a key up by the
/// text, and a move that is not due has its fixed key set where the refusal is made. Without catalogs the
/// verdict is a plain `Result<(), String>`.
#[test]
fn a_denial_carries_the_clause_that_denied() {
    let ir = workspace_ir(true);
    let files = server(&ir);
    let policies = text(&files, "src/bookings/bookings_policies.rs");
    for word in [
        "-> Result<(), veld::rules::Denied>",
        "return Err(vr::Denied::forbid(1, \"Twin\"));",
        "return Err(vr::Denied::forbid(2, \"Twin\"));",
        "return Err(vr::Denied::not_permitted());",
    ] {
        assert!(policies.contains(word), "`{word}` is missing:\n{policies}");
    }
    let data = text(&files, "src/bookings/veld_messages.rs");
    assert!(data.contains(", 1, \"bookings/Twin.forbid1\"),"), "{data}");
    assert!(data.contains(", 2, \"bookings/Twin.forbid2\"),"), "{data}");
    let tickets = text(&files, "src/bookings/tickets_server.rs");
    assert!(
        tickets.contains(".with_key(Some(crate::bookings::veld_messages::CATALOGS.denial_key("),
        "{tickets}"
    );
    assert!(
        tickets.contains(".with_key(Some(crate::bookings::veld_messages::CATALOGS.fixed[1]))"),
        "the key of a move that is not due is set at the refusal:\n{tickets}"
    );
    let core = text(&files, "src/veld/messages.rs");
    assert!(
        !core.contains("denials.iter().find(|(policy, text"),
        "no key is found again from a text"
    );
    // Without catalogs the verdict is what it was.
    let plain = server(&workspace_ir(false));
    let policies = text(&plain, "src/bookings/bookings_policies.rs");
    assert!(policies.contains("-> Result<(), String>"));
    assert!(!policies.contains("Denied"));
}

/// A replayed idempotent answer is the one that was stored (`spec/platform.md` section 22): the
/// server stores the answer as it is sent, with its language, and the replay is not written again.
#[test]
fn a_stored_answer_is_stored_as_sent_and_replayed_as_stored() {
    let files = server(&workspace_ir(true));
    let core = text(&files, "src/veld/server.rs");
    for word in [
        "fn stored_as_sent(",
        "let answer = self.stored_as_sent(&resp, ctx);",
        "language: find(\"content-language\"),",
        "k == \"veld-idempotent-replay\" || k == \"content-language\"",
    ] {
        assert!(core.contains(word), "`{word}` is missing");
    }
    assert!(text(&files, "src/veld/idempotency.rs").contains("pub language: Option<String>"));
}

/// The orders contract with a catalog for `iam`, the service `orders` consumes.
fn orders_with_iam_catalogs() -> Ir {
    let read = |dir: &str, file: &str| SourceFile {
        path: file.to_owned(),
        text: read(
            &repo_root()
                .join("tests/toolchain/contract")
                .join(dir)
                .join(file),
        ),
    };
    let catalogs: Catalogs = [(
        "iam".to_owned(),
        MemberCatalogs {
            dir: "messages".into(),
            files: vec![CatalogFile {
                name: "ar.toml".into(),
                text: "\"veld/not-permitted\" = \"ar: not permitted\"\n".into(),
            }],
        },
    )]
    .into();
    let out = compile_with_catalogs(
        &CompileInput {
            packages: vec![
                PackageInput {
                    name: "iam".into(),
                    kind: PackageKind::Service,
                    files: vec![read("iam", "users.veld")],
                    base_url: Some("http://iam:3001".into()),
                },
                PackageInput {
                    name: "orders".into(),
                    kind: PackageKind::Service,
                    files: vec![
                        read("orders", "catalog.veld"),
                        read("orders", "orders.veld"),
                    ],
                    base_url: None,
                },
            ],
            consumes: BTreeMap::from([("orders".to_owned(), vec!["iam".to_owned()])]),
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

/// A server's clients of the services it consumes embed those services' catalogs, as a client target
/// of them would (`spec/platform.md` section 22): the data, the module, the keys of the local check.
/// The served member has none, so the server answers in no language.
#[test]
fn the_clients_of_a_server_have_the_catalogs_of_the_consumed_services() {
    let ir = orders_with_iam_catalogs();
    let files = gen_server(&ir, "Orders", &["Iam"], "orders-server");
    let data = text(&files, "src/clients/iam/iam/veld_messages.rs");
    assert!(
        data.contains("pub static CATALOGS: veld::messages::Catalogs"),
        "{data}"
    );
    assert!(data.contains("(\"ar\", &["), "{data}");
    assert!(text(&files, "src/clients/iam/iam/mod.rs").contains("pub mod veld_messages;"));
    assert!(
        text(&files, "src/clients/iam/iam/iam_client.rs")
            .contains(".with_keys(&crate::clients::iam::iam::veld_messages::CATALOGS)")
    );
    assert!(
        files.contains("src/veld/messages.rs"),
        "the runtime has the language rule"
    );
    let core = text(&files, "src/veld/server.rs");
    assert!(
        !core.contains("fn localized("),
        "the served member has no catalogs"
    );
    // The client target of `iam` has the same data.
    let client = gen_client(&ir, "iam-client", None);
    assert!(client.contains("src/iam/veld_messages.rs"));
    if !cargo_or_skip() {
        return;
    }
    let ws = work_dir().join("messages-consumed-ws");
    let _ = std::fs::remove_dir_all(&ws);
    write_files(&ws.join("server"), &files);
    std::fs::write(
        ws.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"server\"]\n",
    )
    .unwrap();
    let lock = repo_root().join("tests/toolchain/rust/Cargo.lock");
    if lock.exists() {
        std::fs::copy(&lock, ws.join("Cargo.lock")).unwrap();
    }
    let clippy = [
        "clippy",
        "--all-targets",
        "-p",
        "orders-server",
        "--",
        "-D",
        "warnings",
    ];
    run_ok(
        &mut cargo(&ws, &clippy),
        "the server of a consumer of catalogs",
    );
}

/// A contract without catalogs has none of the words, in any file, and is what it was.
#[test]
fn a_contract_without_catalogs_has_none_of_the_words() {
    let ir = workspace_ir(false);
    let mut all = vec![
        ("server", server(&ir)),
        ("client", gen_client(&ir, "c", None)),
    ];
    all.push((
        "testing",
        run(
            &ir,
            Role::Server,
            ir.services.iter().map(|s| s.id).collect(),
            vec![],
            None,
            json!({ "crate-name": "bookings-server", "testing": true }),
        ),
    ));
    for (what, files) in all {
        assert!(!files.contains("src/veld/messages.rs"), "{what}");
        for (path, bytes) in files.iter() {
            let body = String::from_utf8_lossy(bytes);
            for word in [
                "message_key",
                "veld_messages",
                "messageKey",
                "veld::messages",
                "Accept-Language",
                "accept-language",
                "with_keys",
                "fn localized",
                "content-language",
                "stored_as_sent",
                "pub language: Option<String>",
            ] {
                assert!(!body.contains(word), "{what}: `{word}` in {path}");
            }
        }
    }
}

/// A member with catalogs and no rule has the data and none of the code that answers.
#[test]
fn a_member_with_catalogs_and_no_rule_has_the_data_only() {
    let ir = compile_member(
        std::fs::read_to_string(repo_root().join("tests/toolchain/contract/slash/items.veld"))
            .unwrap(),
        "items",
        vec![CatalogFile {
            name: "ar.toml".into(),
            text: "\"veld/version\" = \"x\"\n".into(),
        }],
    );
    let files = run(
        &ir,
        Role::Server,
        ir.services.iter().map(|s| s.id).collect(),
        vec![],
        None,
        json!({ "crate-name": "items-server" }),
    );
    assert!(files.contains("src/items/veld_messages.rs"));
    assert!(!files.contains("src/veld/rules/mod.rs"), "no rules runtime");
    let core = text(&files, "src/veld/server.rs");
    assert!(
        core.contains("fn localized("),
        "the server answers in a language"
    );
    assert!(
        !core.contains("fn keyed("),
        "but there is no violation to key"
    );
}

#[test]
fn snapshots_of_a_server_and_a_client_with_catalogs() {
    let ir = workspace_ir(true);
    let files = server(&ir);
    insta::assert_snapshot!(
        "messages_data",
        text(&files, "src/bookings/veld_messages.rs")
    );
    insta::assert_snapshot!(
        "messages_server",
        text(&files, "src/bookings/bookings_server.rs")
    );
    insta::assert_snapshot!("messages_runtime", text(&files, "src/veld/messages.rs"));
    let client = gen_client(&ir, "bookings-client", None);
    insta::assert_snapshot!(
        "messages_client",
        text(&client, "src/bookings/intake_client.rs")
    );
}

/// The combination with the other features: captures, the test handler and the platform features
/// build and pass `clippy -D warnings`. Nothing is run.
#[test]
fn catalogs_compile_next_to_the_other_features() {
    if !cargo_or_skip() {
        return;
    }
    let ir = workspace_ir(true);
    for extra in [
        json!({ "capture-violations": true }),
        json!({ "testing": true }),
        json!({ "testing": true, "capture-violations": true }),
    ] {
        let mut options = json!({ "crate-name": "bookings-server" });
        for (k, v) in extra.as_object().unwrap() {
            options[k] = v.clone();
        }
        let files = run(
            &ir,
            Role::Server,
            ir.services.iter().map(|s| s.id).collect(),
            vec![],
            None,
            options,
        );
        let ws = work_dir().join("messages-next-ws");
        let _ = std::fs::remove_dir_all(&ws);
        write_files(&ws.join("server"), &files);
        std::fs::write(
            ws.join("Cargo.toml"),
            "[workspace]\nresolver = \"2\"\nmembers = [\"server\"]\n",
        )
        .unwrap();
        let lock = repo_root().join("tests/toolchain/rust/Cargo.lock");
        if lock.exists() {
            std::fs::copy(&lock, ws.join("Cargo.lock")).unwrap();
        }
        let clippy = [
            "clippy",
            "--all-targets",
            "-p",
            "bookings-server",
            "--",
            "-D",
            "warnings",
        ];
        run_ok(&mut cargo(&ws, &clippy), &extra.to_string());
    }
}
