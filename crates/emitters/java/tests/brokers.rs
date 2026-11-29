//! The broker adapters of events phase E2 (`spec/events.md` sections 10.1 and 10.7,
//! `spec/targets/java.md` section 12) against real brokers.
//!
//! Two programs, `tests/toolchain/java/brokers/EventsKafka.java` and `EventsRabbitmq.java`, drive the
//! generated `KafkaTransport` and `RabbitMqTransport` through every row of the matrix. They run only
//! when `VELD_KAFKA` (bootstrap servers) and `VELD_RABBITMQ` (an AMQP URL) name a broker;
//! `VELD_REQUIRE_BROKERS=1` turns a missing variable into a failure. Both programs are always
//! compiled with `javac -Xlint:all -Werror` against the real client jars, so the adapters are
//! type-checked even where no broker runs. `tests/toolchain/brokers/README.md` says how to start the
//! two containers.
//!
//! The jars are found in `~/.m2/repository` (`kafka-clients` 4.1.2, `amqp-client` 5.27.1, `slf4j-api`
//! 2.0.17, and the Netty 4.2 jars `amqp-client` needs at run time) or through `VELD_KAFKA_CLIENTS_JAR`,
//! `VELD_AMQP_CLIENT_JAR`, `VELD_SLF4J_JAR` and `VELD_NETTY_DIR`. Without them the tests are skipped
//! unless `VELD_REQUIRE_TOOLCHAINS=1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::live::{require_javac, write_files};
use common::*;
use serde_json::json;
use veld_compiler::{CompileInput, PackageInput, SourceFile, compile};
use veld_ir::PackageKind;

const DELIVERY: &str = "tests/events/delivery.veld";

/// The contract as the package `bookings` from the file `t.veld`, with its three services.
fn contract() -> veld_ir::Ir {
    let text = std::fs::read_to_string(repo_root().join(DELIVERY))
        .unwrap()
        .replace("\r\n", "\n");
    let out = compile(&CompileInput {
        packages: vec![PackageInput {
            name: "bookings".into(),
            kind: PackageKind::Service,
            files: vec![SourceFile {
                path: "t.veld".into(),
                text,
            }],
            base_url: None,
        }],
        consumes: Default::default(),
    });
    assert!(out.ir.is_some(), "{}", out.render());
    out.ir.unwrap_or_else(|| unreachable!())
}

fn jar(variable: &str, relative: &str) -> Option<PathBuf> {
    let path = std::env::var(variable)
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default())
                .join(".m2/repository")
                .join(relative)
        });
    path.exists().then_some(path)
}

/// The class path of the two clients, or `None` (and a skip) when a jar is missing.
fn class_path(test: &str) -> Option<String> {
    let jars = [
        jar(
            "VELD_KAFKA_CLIENTS_JAR",
            "org/apache/kafka/kafka-clients/4.1.2/kafka-clients-4.1.2.jar",
        ),
        jar(
            "VELD_AMQP_CLIENT_JAR",
            "com/rabbitmq/amqp-client/5.27.1/amqp-client-5.27.1.jar",
        ),
        jar(
            "VELD_SLF4J_JAR",
            "org/slf4j/slf4j-api/2.0.17/slf4j-api-2.0.17.jar",
        ),
    ];
    // `amqp-client` 5.27 needs Netty at run time (its `ConnectionFactory` builds a Netty
    // configuration): its POM lists `netty-transport`, `netty-codec` and `netty-handler` as plain
    // dependencies, so they and what they need are on the class path too.
    let netty = netty_jars();
    if jars.iter().any(Option::is_none) || netty.is_none() {
        assert!(
            std::env::var("VELD_REQUIRE_TOOLCHAINS").as_deref() != Ok("1"),
            "toolchain required but a client jar is missing"
        );
        eprintln!("SKIPPED {test}: the Kafka and RabbitMQ client jars are not in ~/.m2");
        return None;
    }
    let sep = if cfg!(windows) { ";" } else { ":" };
    Some(
        jars.into_iter()
            .flatten()
            .chain(netty.into_iter().flatten())
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(sep),
    )
}

/// The Netty 4.2 jars `amqp-client` needs, of the newest 4.2 release in `~/.m2/repository`, or
/// from `VELD_NETTY_DIR` (a folder holding them); `None` when one is missing.
fn netty_jars() -> Option<Vec<PathBuf>> {
    const PARTS: [&str; 8] = [
        "common",
        "buffer",
        "resolver",
        "transport",
        "transport-native-unix-common",
        "codec-base",
        "codec",
        "handler",
    ];
    if let Ok(dir) = std::env::var("VELD_NETTY_DIR") {
        let files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .collect();
        return PARTS
            .iter()
            .map(|part| {
                let prefix = format!("netty-{part}-4");
                files
                    .iter()
                    .find(|f| {
                        f.file_name()
                            .is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
                    })
                    .cloned()
            })
            .collect();
    }
    let base =
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".m2/repository/io/netty");
    let mut versions: Vec<String> = std::fs::read_dir(base.join("netty-transport"))
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|v| v.starts_with("4.2."))
        .collect();
    versions.sort_by_key(|v| {
        v.split(['.', '-'])
            .filter_map(|n| n.parse::<u32>().ok())
            .collect::<Vec<_>>()
    });
    let version = versions.pop()?;
    PARTS
        .iter()
        .map(|part| {
            let path = base.join(format!("netty-{part}/{version}/netty-{part}-{version}.jar"));
            path.exists().then_some(path)
        })
        .collect()
}

/// Writes the server with both adapters into `work/src` and compiles it with the programs.
fn build(work: &Path, class_path: &str) {
    let ir = contract();
    let mut opts = options("gen.e", Some("17"));
    opts["messaging"] = json!(["kafka", "rabbitmq"]);
    let files = run(
        &ir,
        veld_codegen::Role::Server,
        ir.services.iter().map(|s| s.id).collect(),
        vec![],
        None,
        opts,
    );
    let mut sources = write_files(work, &files);
    for program in ["EventsKafka.java", "EventsRabbitmq.java"] {
        sources.push(
            repo_root()
                .join("tests/toolchain/java/brokers")
                .join(program),
        );
    }
    let list: Vec<String> = sources
        .iter()
        .map(|p| p.display().to_string().replace('\\', "/"))
        .collect();
    std::fs::write(work.join("sources.args"), list.join("\n")).unwrap();
    let out = Command::new("javac")
        .args([
            "--release",
            "17",
            "-Xlint:all",
            "-Werror",
            "-encoding",
            "UTF-8",
        ])
        .args(["-cp", class_path, "-d", "classes", "@sources.args"])
        .current_dir(work)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "javac failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn java(work: &Path, class_path: &str, class: &str) -> Output {
    let sep = if cfg!(windows) { ";" } else { ":" };
    output_within(
        Command::new("java")
            .args(["-cp", &format!("classes{sep}{class_path}"), class])
            .current_dir(work),
        class,
        PROGRAM_LIMIT,
    )
}

/// The longest a broker program runs. A program that waits on a broker for ever is a failure
/// that shows what it printed, not a test that never ends.
const PROGRAM_LIMIT: std::time::Duration = std::time::Duration::from_secs(600);

/// Runs `cmd` like `output()`, but kills it after `limit` and fails with what it had written.
fn output_within(cmd: &mut Command, what: &str, limit: std::time::Duration) -> Output {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut readers = Vec::new();
    for pipe in [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    ] {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            let _ = tx.send(bytes);
        });
        readers.push(rx);
    }
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    // After a kill a grandchild may still hold a pipe: wait a few seconds for it, not for ever.
    let wait = if status.is_some() {
        Duration::from_secs(60)
    } else {
        Duration::from_secs(5)
    };
    let stderr = readers
        .pop()
        .and_then(|r| r.recv_timeout(wait).ok())
        .unwrap_or_default();
    let stdout = readers
        .pop()
        .and_then(|r| r.recv_timeout(wait).ok())
        .unwrap_or_default();
    let Some(status) = status else {
        panic!(
            "{what} did not end within {} s and was killed\nstdout:\n{}\nstderr:\n{}",
            limit.as_secs(),
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&stderr)
        );
    };
    Output {
        status,
        stdout,
        stderr,
    }
}

/// The broker named by `variable`, or `None` when it is not set (a failure with
/// `VELD_REQUIRE_BROKERS=1`).
fn broker(test: &str, variable: &str) -> Option<()> {
    if std::env::var(variable).is_ok_and(|v| !v.is_empty()) {
        return Some(());
    }
    assert!(
        std::env::var("VELD_REQUIRE_BROKERS").as_deref() != Ok("1"),
        "{test}: brokers are required but {variable} is not set"
    );
    eprintln!("SKIPPED {test}: {variable} is not set");
    None
}

fn run_program(test: &str, variable: &str, class: &str, ok: &str) {
    if !require_javac(test) {
        return;
    }
    let Some(class_path) = class_path(test) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    build(dir.path(), &class_path);
    if broker(test, variable).is_none() {
        return;
    }
    let out = java(dir.path(), &class_path, class);
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains(ok),
        "{class} failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn the_adapters_compile_against_the_real_clients_and_the_kafka_rows_hold() {
    run_program(
        "the_kafka_rows",
        "VELD_KAFKA",
        "veldtest.EventsKafka",
        "events kafka ok",
    );
}

#[test]
fn the_rabbitmq_rows_hold() {
    run_program(
        "the_rabbitmq_rows",
        "VELD_RABBITMQ",
        "veldtest.EventsRabbitmq",
        "events rabbitmq ok",
    );
}
