//! `veld generate --stubs` and `veld check --impl` with the real compilers of every server
//! target (`spec/agent-cli.md` sections 5 and 9): `tsc`, `javac` and `cargo check`.
//!
//! A missing toolchain skips the test with a message, unless `VELD_REQUIRE_TOOLCHAINS=1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::*;
use serde_json::{Value, json};
use tempfile::TempDir;

/// Every kind of member an application writes: plain, with facts, with a move that emits, with a
/// stream, a loader without a key type of its own, and event handlers.
const CONTRACT: &str = r#"event RoomClosed {
  roomId: uuid
}

channel Rooms {
  carries RoomClosed
  key roomId
}

enum Phase {
  open, closed
  flow open -> closed emits RoomClosed
  final closed
}

model Room {
  id: uuid
  phase: Phase = .open
  capacity: int
}

@auth(none)
service Hotel at "/hotel" {
  publishes Rooms
  subscribes Rooms as "hotel" {
    on RoomClosed -> tellGuests
  }

  /// Every room.
  get "/rooms" listRooms(@query limit?: int) -> Room[]
  post "/rooms/{id}/close" closeRoom(id: uuid) -> Room {
    fact room: Room = id
    transition room.phase: open -> closed
  }
  delete "/rooms/{id}" removeRoom(id: uuid) -> 204
  get "/rooms/changes" changes() -> stream Room
}
"#;

/// Where a target puts things, and how its application is built.
struct Lang {
    server: &'static str,
    /// The stubs, in the order of the interfaces: operations, facts, events.
    stubs: [&'static str; 3],
    /// One whole method of the operations stub, as a start and an end line.
    method: (&'static str, &'static str),
    /// Replaced by a value of another type.
    wrong: (&'static str, &'static str),
}

const NODE: Lang = Lang {
    server: "emitter = \"node\"\nframework = \"express\"\nout = \"src/generated\"\n",
    stubs: [
        "src/hotel-service.ts",
        "src/hotel-fact-loaders.ts",
        "src/hotel-event-handlers.ts",
    ],
    method: ("  async removeRoom()", "  },"),
    wrong: (
        "throw new Error('todo: Hotel.listRooms is not written yet');",
        "return 5;",
    ),
};

const JAVA: Lang = Lang {
    server: "emitter = \"java\"\nout = \"src/main/java\"\n[server.options]\npackage = \"com.example.hotel\"\n",
    stubs: [
        "src/main/java/com/example/hotel/app/HotelServiceImpl.java",
        "src/main/java/com/example/hotel/app/HotelFactLoadersImpl.java",
        "src/main/java/com/example/hotel/app/HotelEventHandlersImpl.java",
    ],
    method: ("  @Override\n  public void removeRoom(", "  }"),
    wrong: (
        "throw new UnsupportedOperationException(\"todo: Hotel.listRooms is not written yet\");",
        "return 5;",
    ),
};

const RUST: Lang = Lang {
    server: "emitter = \"rust\"\nframework = \"axum\"\nout = \"generated/server\"\n",
    stubs: [
        "src/hotel_service.rs",
        "src/hotel_fact_loaders.rs",
        "src/hotel_event_handlers.rs",
    ],
    method: ("    async fn remove_room(", "    }"),
    wrong: ("todo!(\"todo: Hotel.listRooms is not written yet\")", "5"),
};

fn missing(what: &str) -> bool {
    assert!(
        std::env::var("VELD_REQUIRE_TOOLCHAINS").as_deref() != Ok("1"),
        "toolchain required but unavailable: {what}"
    );
    eprintln!("SKIPPED: {what} is not available");
    true
}

fn runs(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// A directory below `tests/toolchain/<name>/.work`, where the toolchain of the repository is found.
fn work(name: &str) -> TempDir {
    let dir = repo_root().join("tests/toolchain").join(name).join(".work");
    fs::create_dir_all(&dir).unwrap();
    tempfile::Builder::new()
        .prefix("veld-impl-")
        .tempdir_in(dir)
        .unwrap()
}

fn project(dir: &Path, lang: &Lang, contract: &str) {
    write(
        dir,
        "veld.toml",
        &format!(
            "[service]\nname = \"hotel\"\n\n[server]\nname = \"api\"\n{}",
            lang.server
        ),
    );
    write(dir, "contracts/hotel.veld", contract);
}

/// The build files of an application in each language.
fn node_app(dir: &Path) {
    write(
        dir,
        "package.json",
        "{ \"name\": \"hotel\", \"private\": true }\n",
    );
    let config = json!({
        "compilerOptions": {
            "strict": true, "target": "ES2022", "lib": ["ES2022"], "types": ["node"],
            "module": "ESNext", "moduleResolution": "bundler", "esModuleInterop": true, "skipLibCheck": true,
            "paths": { "@veld/api": ["./src/generated/index.ts"] }
        },
        "include": ["src"]
    });
    write(dir, "tsconfig.json", &config.to_string());
}

fn rust_app(dir: &Path) {
    write(
        dir,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\n\n[package]\nname = \"hotel\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nhotel-server = { path = \"generated/server\" }\n",
    );
    let mods = [
        "hotel_event_handlers",
        "hotel_fact_loaders",
        "hotel_service",
    ];
    let lines: String = mods.iter().map(|m| format!("pub mod {m};\n")).collect();
    write(dir, "src/lib.rs", &lines);
    let lock = repo_root().join("tests/toolchain/rust/Cargo.lock");
    if lock.exists() {
        fs::copy(&lock, dir.join("Cargo.lock")).unwrap();
    }
}

/// `veld check --impl` as JSON: the exit code, the findings `(code, message)`, the document.
fn check(dir: &Path) -> (i32, Vec<(String, String)>, Value) {
    let target = std::env::var("VELD_RUST_TARGET").map_or_else(
        |_| repo_root().join("tests/toolchain/rust/.work/target"),
        PathBuf::from,
    );
    let out = veld(dir)
        .args(["check", "--impl", "--no-lint", "--format", "json"])
        .env("CARGO_TARGET_DIR", target)
        .output()
        .unwrap();
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let found = doc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["severity"] == "error")
        .map(|d| (text(&d["code"]), text(&d["message"])))
        .collect();
    (out.status.code().unwrap(), found, doc)
}

fn codes(found: &[(String, String)]) -> Vec<&str> {
    found.iter().map(|(c, _)| c.as_str()).collect()
}

/// Pretends the stubs were written: their bodies still fail, but they are no longer the stubs.
fn write_handlers(dir: &Path, lang: &Lang) {
    for stub in lang.stubs {
        let text = fs::read_to_string(dir.join(stub)).unwrap();
        write(dir, stub, &text.replace("veld stub: ", "todo: "));
    }
}

/// From stubs to a finished application, and every way it can be unfinished. `tool` is what the check
/// says it compiled with.
fn lifecycle(dir: &Path, lang: &Lang, tool: &str) {
    let out = veld(dir)
        .args(["generate", "--stubs", "--format", "json"])
        .output()
        .unwrap();
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    let paths: Vec<&str> = doc["result"]["stubs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, lang.stubs, "{doc:#}");

    // The stubs compile, and each member of them is reported in the contract's words.
    let (code, found, doc) = check(dir);
    assert_eq!(code, 1);
    assert_eq!(
        codes(&found),
        ["E1401", "E1401", "E1401", "E1401", "E1402", "E1401"],
        "{doc:#}"
    );
    assert!(
        found[0]
            .1
            .starts_with("operation `listRooms` of `Hotel` has no handler"),
        "{found:?}"
    );
    assert!(
        found[4]
            .1
            .starts_with("fact `room` of `Hotel` has no loader"),
        "{found:?}"
    );
    assert!(
        found[5]
            .1
            .starts_with("event handler `tellGuests` of `Hotel`"),
        "{found:?}"
    );
    let first = &doc["diagnostics"][0];
    assert_eq!(first["file"], lang.stubs[0]);
    let note = first["notes"][0].as_str().unwrap();
    assert!(
        note.starts_with("declared at contracts/hotel.veld:"),
        "{note}"
    );

    write_handlers(dir, lang);
    let (code, _, doc) = check(dir);
    assert_eq!(code, 0, "{doc:#}");
    let target = &doc["result"]["impl"]["targets"][0];
    assert_eq!(target["status"], "ok");
    assert_eq!(target["tool"], tool);

    // Written files are the application's: another run changes nothing.
    let before = fs::read_to_string(dir.join(lang.stubs[0])).unwrap();
    veld(dir).args(["generate", "--stubs"]).assert().success();
    assert_eq!(fs::read_to_string(dir.join(lang.stubs[0])).unwrap(), before);

    without_a_handler(dir, lang, &before);
    // A value of the wrong type is the compiler's error.
    let wrong = before.replace(lang.wrong.0, lang.wrong.1);
    assert_ne!(wrong, before);
    write(dir, lang.stubs[0], &wrong);
    let (code, found, doc) = check(dir);
    assert_eq!((code, codes(&found)), (1, vec!["E1403"]), "{doc:#}");
    assert_eq!(doc["diagnostics"][0]["file"], lang.stubs[0]);
    write(dir, lang.stubs[0], &before);

    // An interface that nothing implements compiles, and is reported all the same.
    fs::remove_file(dir.join(lang.stubs[1])).unwrap();
    let lib = dir.join("src/lib.rs");
    if lib.is_file() {
        let text = fs::read_to_string(&lib).unwrap();
        fs::write(&lib, text.replace("pub mod hotel_fact_loaders;\n", "")).unwrap();
    }
    let (code, found, doc) = check(dir);
    assert_eq!((code, codes(&found)), (1, vec!["E1402"]), "{doc:#}");

    // A changed contract is checked against the code it generates, not against the old one.
    write(
        dir,
        "contracts/hotel.veld",
        &CONTRACT.replace("capacity: int", "capacity: long"),
    );
    let (code, found, doc) = check(dir);
    assert_eq!((code, found.len()), (1, 0), "{doc:#}");
    assert!(
        doc["messages"][0]["text"]
            .as_str()
            .unwrap()
            .contains("run `veld generate` first")
    );
}

fn without_a_handler(dir: &Path, lang: &Lang, whole: &str) {
    let (start, end) = lang.method;
    let from = whole.find(start).unwrap();
    let to = from + whole[from..].find(&format!("\n{end}\n")).unwrap() + end.len() + 2;
    write(
        dir,
        lang.stubs[0],
        &format!("{}{}", &whole[..from], &whole[to..]),
    );
    let (code, found, doc) = check(dir);
    assert_eq!((code, codes(&found)), (1, vec!["E1401"]), "{doc:#}");
    assert!(found[0].1.contains("`removeRoom` of `Hotel`"), "{found:?}");
    write(dir, lang.stubs[0], whole);
}

/// The stubs of a contract full of dangerous names compile too.
fn hazards(dir: &Path, lang: &Lang) {
    let path = repo_root().join("tests/toolchain/contract/hazards/hazards.veld");
    project(dir, lang, &fs::read_to_string(path).unwrap());
    veld(dir).args(["generate", "--stubs"]).assert().success();
    let lib = dir.join("src/lib.rs");
    if lib.is_file() {
        fs::write(lib, "pub mod weird_service;\n").unwrap();
    }
    let (_, found, doc) = check(dir);
    assert!(
        found.len() > 15 && codes(&found).iter().all(|c| *c == "E1401"),
        "{doc:#}"
    );
}

fn no_node() -> bool {
    let tsc = repo_root().join("tests/toolchain/ts/node_modules/typescript/bin/tsc");
    (!runs("node") || !tsc.is_file()) && missing("node with tests/toolchain/ts/node_modules")
}

#[test]
fn a_node_server_from_stubs_to_done() {
    if no_node() {
        return;
    }
    let tmp = work("ts");
    project(tmp.path(), &NODE, CONTRACT);
    node_app(tmp.path());
    lifecycle(tmp.path(), &NODE, "tsc");
}

#[test]
fn node_stubs_of_dangerous_names_compile() {
    if no_node() {
        return;
    }
    let tmp = work("ts");
    node_app(tmp.path());
    hazards(tmp.path(), &NODE);
}

/// `tsc` says nothing about a file that its config leaves out: that is not a pass.
#[test]
fn a_file_outside_the_tsconfig_is_reported() {
    if no_node() {
        return;
    }
    let tmp = work("ts");
    let dir = tmp.path();
    project(dir, &NODE, CONTRACT);
    node_app(dir);
    veld(dir).args(["generate", "--stubs"]).assert().success();
    write_handlers(dir, &NODE);
    let config = fs::read_to_string(dir.join("tsconfig.json")).unwrap();
    write(
        dir,
        "tsconfig.json",
        &config.replace("[\"src\"]", "[\"src/generated\"]"),
    );
    let (code, _, doc) = check(dir);
    assert_eq!(code, 1);
    let first = doc["messages"][0]["text"].as_str().unwrap();
    assert!(
        first.contains("tsc does not compile `src/hotel-"),
        "{doc:#}"
    );
}

#[test]
fn a_java_server_from_stubs_to_done() {
    if !runs("javac") && missing("javac") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path(), &JAVA, CONTRACT);
    lifecycle(tmp.path(), &JAVA, "javac");
}

/// Copies the wrapper of a build tool, `script` with its folder `support`, from `from`.
fn wrapper(dir: &Path, from: &str, script: &str, support: &str) {
    let from = repo_root().join(from);
    for name in [
        script.to_string(),
        format!("{script}.{}", if script == "mvnw" { "cmd" } else { "bat" }),
    ] {
        fs::copy(from.join(&name), dir.join(&name)).unwrap();
    }
    fs::create_dir_all(dir.join(support)).unwrap();
    for entry in fs::read_dir(from.join(support)).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), dir.join(support).join(entry.file_name())).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.join(script), fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// The application is built by its own Maven, whose messages are not those of `javac`.
#[test]
fn a_java_server_with_a_maven_build() {
    if !runs("javac") && missing("javac") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path(), &JAVA, CONTRACT);
    wrapper(
        tmp.path(),
        "tests/toolchain/java/spring",
        "mvnw",
        ".mvn/wrapper",
    );
    let pom = r#"<project xmlns="http://maven.apache.org/POM/4.0.0">
  <modelVersion>4.0.0</modelVersion>
  <groupId>com.example</groupId>
  <artifactId>hotel</artifactId>
  <version>1</version>
  <properties>
    <maven.compiler.release>17</maven.compiler.release>
    <project.build.sourceEncoding>UTF-8</project.build.sourceEncoding>
  </properties>
</project>
"#;
    fs::write(tmp.path().join("pom.xml"), pom).unwrap();
    lifecycle(tmp.path(), &JAVA, "mvn compile");
}

/// The same with Gradle.
#[test]
fn a_java_server_with_a_gradle_build() {
    if !runs("javac") && missing("javac") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path(), &JAVA, CONTRACT);
    wrapper(tmp.path(), "editors/jetbrains", "gradlew", "gradle/wrapper");
    let build = "plugins { java }\n\ntasks.withType<JavaCompile> {\n    options.release = 17\n    options.encoding = \"UTF-8\"\n}\n";
    fs::write(tmp.path().join("build.gradle.kts"), build).unwrap();
    fs::write(
        tmp.path().join("settings.gradle.kts"),
        "rootProject.name = \"hotel\"\n",
    )
    .unwrap();
    // A daemon would outlive the test and hold the directory.
    fs::write(
        tmp.path().join("gradle.properties"),
        "org.gradle.daemon=false\n",
    )
    .unwrap();
    lifecycle(tmp.path(), &JAVA, "gradle compileJava");
}

#[test]
fn java_stubs_of_dangerous_names_compile() {
    if !runs("javac") && missing("javac") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    hazards(tmp.path(), &JAVA);
}

#[test]
fn a_rust_server_from_stubs_to_done() {
    if !runs("cargo") && missing("cargo") {
        return;
    }
    let tmp = work("rust");
    project(tmp.path(), &RUST, CONTRACT);
    rust_app(tmp.path());
    lifecycle(tmp.path(), &RUST, "cargo check");
}

#[test]
fn rust_stubs_of_dangerous_names_compile() {
    if !runs("cargo") && missing("cargo") {
        return;
    }
    let tmp = work("rust");
    rust_app(tmp.path());
    hazards(tmp.path(), &RUST);
}

/// Without a compiler the check cannot pass.
#[test]
fn an_application_that_cannot_be_compiled_is_not_a_pass() {
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path(), &RUST, CONTRACT);
    veld(tmp.path())
        .args(["generate", "--stubs"])
        .assert()
        .success();
    write_handlers(tmp.path(), &RUST);
    let (code, found, doc) = check(tmp.path());
    assert_eq!((code, found.len()), (1, 0));
    assert_eq!(
        doc["result"]["impl"]["targets"][0]["status"],
        "not-compiled"
    );
    assert!(
        doc["messages"][0]["text"]
            .as_str()
            .unwrap()
            .contains("no Cargo.toml"),
        "{doc:#}"
    );
}

#[test]
fn a_client_has_nothing_to_implement() {
    let tmp = tempfile::tempdir().unwrap();
    let toml = "[service]\nname = \"hotel\"\n\n[client]\nname = \"web\"\nemitter = \"typescript\"\nout = \"web\"\n";
    write(tmp.path(), "veld.toml", toml);
    write(tmp.path(), "contracts/hotel.veld", CONTRACT);
    let out = veld(tmp.path())
        .args(["generate", "--stubs"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("no server target has something to implement"),
        "{text}"
    );
    veld(tmp.path())
        .args(["check", "--impl", "--no-lint"])
        .assert()
        .success();
}
