//! Generated publishers and subscribers of different languages over real brokers
//! (`spec/events.md` sections 10.1 and 10.5; the line of section 18 that says "a Node producer and
//! a Java consumer talk over both brokers").
//!
//! Every other broker test publishes and consumes with one language. Here the publisher is
//! generated for one language and the subscriber for another, from the same contract
//! (`tests/toolchain/cross/cross.veld`, the package `bookings`, the file `t.veld`), and a real
//! Kafka and a real RabbitMQ sit between them, for every ordered pair of Node, Java and Rust. Three
//! programs, `tests/toolchain/cross/node/cross.ts`, `tests/toolchain/cross/java/Cross.java` and
//! `tests/toolchain/cross/rust/cross.rs`, each have a `sender` and a `receiver` role; this
//! test starts the receiver, waits for `READY`, runs the sender, and compares what the receiver
//! decoded with what was sent: the canonical text of every event, the metadata (`id`, `source`,
//! `type`, `time`, key), the three dead-letter copies (an event whose handler throws, bytes that
//! are not an envelope, and an envelope whose data lacks a required field; the last two are written
//! past the generated publisher, with the broker's own client) and (Kafka) the partition of every
//! key, which must be the one of the Java client's `murmur2` partitioner.
//!
//! It runs when `VELD_KAFKA` (bootstrap servers) or `VELD_RABBITMQ` (an AMQP URL) name a broker,
//! the broker named; `VELD_REQUIRE_BROKERS=1` turns a missing variable into a failure. It needs
//! `javac`, the client jars, `node`, `tests/toolchain/ts/node_modules` and `cargo` (the Rust side is
//! a generated crate with a harness binary, built into the target folder of the Rust tests). Every wait has a limit:
//! a child that outlives it is killed and the test fails with what it printed.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::live::{class_path, require_javac, write_files};
use common::*;
use serde_json::{Value, json};
use veld_codegen::{DynGenerator, GenRequest, Role};
use veld_emit_node::Node;
use veld_emit_rust::Rust;
use veld_project::output::{WriteOptions, write};

const CONTRACT: &str = "tests/toolchain/cross/cross.veld";
const PARTITIONS: u32 = 6;
/// The longest a child may take to be ready, to send, and to finish.
const LIMIT: Duration = Duration::from_secs(120);

// -- the events -------------------------------------------------------------------------------

fn key(i: usize) -> String {
    format!("5d2b3a0e-1c11-4a52-8d0f-{:012x}", 0x1000 + i)
}

/// The events both senders publish, in wire form (what the generated decoders read): the first
/// three carry every kind of value, the fourth makes the handler throw, the rest give keys.
fn events() -> Vec<Value> {
    let mut all = vec![
        json!({
            "invoiceId": key(0), "total": "120.50", "settledAt": "2026-06-10T12:00:00.123Z",
            "big": "9007199254740993", "tier": "gold", "memo": "p\u{f8}st \u{2603}",
            "customer": "Zo\u{eb} \u{6771}\u{4eac} \u{1f600}",
            "lines": [{ "sku": "A-1", "qty": 3 }, { "sku": "\u{e9}\u{20ac}", "qty": 1 }],
        }),
        json!({
            "invoiceId": key(1), "total": "0.01", "settledAt": "2026-01-01T00:00:00Z",
            "big": "-9223372036854775808", "tier": "silver",
            "customer": "\u{dc}n\u{ef}", "lines": [],
        }),
        json!({
            "invoiceId": key(2), "total": "12345678901234567890.123456789",
            "settledAt": "2026-12-31T23:59:59.999Z", "big": "9223372036854775807",
            "tier": "gold", "memo": "", "customer": "x", "lines": [{ "sku": "B", "qty": 7 }],
        }),
        json!({
            "invoiceId": key(3), "total": "5", "settledAt": "2026-03-04T05:06:07Z",
            "big": "0", "tier": "silver", "memo": "boom", "customer": "boom", "lines": [],
        }),
    ];
    for i in 4..12 {
        all.push(json!({
            "invoiceId": key(i), "total": format!("{i}.25"), "settledAt": "2026-02-02T02:02:02Z",
            "big": format!("{}", i64::try_from(i).unwrap() * 1_000_000_007), "tier": "gold",
            "customer": format!("customer {i}"), "lines": [{ "sku": format!("s{i}"), "qty": i }],
        }));
    }
    all
}

/// Kafka's `murmur2` (`org.apache.kafka.common.utils.Utils.murmur2`).
fn murmur2(data: &[u8]) -> u32 {
    const M: u32 = 0x5bd1_e995;
    let mut h: u32 = 0x9747_b28c ^ u32::try_from(data.len()).unwrap();
    let (words, tail) = data.as_chunks::<4>();
    for c in words {
        let mut k = u32::from_le_bytes(*c);
        k = k.wrapping_mul(M);
        k ^= k >> 24;
        k = k.wrapping_mul(M);
        h = h.wrapping_mul(M) ^ k;
    }
    if !tail.is_empty() {
        for (i, b) in tail.iter().enumerate().rev() {
            h ^= u32::from(*b) << (8 * i);
        }
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^ (h >> 15)
}

/// The partition the Java client picks for a key: the positive `murmur2` modulo the count.
fn partition_of(key: &str, partitions: u32) -> u32 {
    (murmur2(key.as_bytes()) & 0x7fff_ffff) % partitions
}

#[test]
fn murmur2_gives_the_values_of_the_java_client() {
    // `UtilsTest.testMurmur2` of Kafka.
    let cases: [(&[u8], i32); 4] = [
        (b"21", -973_932_308),
        (b"foobar", -790_332_482),
        (b"a-little-bit-long-string", -985_981_536),
        (b"abc", 479_470_107),
    ];
    for (data, want) in cases {
        let got = i32::from_ne_bytes(murmur2(data).to_ne_bytes());
        assert_eq!(got, want, "murmur2({})", String::from_utf8_lossy(data));
    }
}

// -- building both sides ----------------------------------------------------------------------

/// What one wave of the test builds: a name of the run (so the topics and groups are new, and the
/// two directions of a wave are the only ones that use them) and the two languages it needs.
struct Build {
    dir: PathBuf,
    run: String,
    class_path: String,
    /// The direction on channel `a` and the one on channel `b`: (sender, receiver).
    rows: [(Lang, Lang); 2],
}

impl Drop for Build {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn ts_dir() -> PathBuf {
    repo_root().join("tests/toolchain/ts")
}

fn run_name() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{:x}{:x}", nanos % 0xff_ffff_ffff, std::process::id())
}

/// The contract as the package `bookings` from the file `t.veld`, with the topics and groups of `run`.
fn contract(run: &str) -> veld_ir::Ir {
    let text = std::fs::read_to_string(repo_root().join(CONTRACT))
        .unwrap()
        .replace("\r\n", "\n")
        .replace("@@RUN@@", run);
    compile_source_in(text, "bookings", "t", CONTRACT)
}

fn must(out: &std::process::Output, what: &str) {
    assert!(
        out.status.success(),
        "{what} failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn build_node(ir: &veld_ir::Ir, dir: &Path, tsc: &Path) {
    let ids = ir.services.iter().map(|s| s.id).collect();
    let req = GenRequest {
        ir,
        role: Role::Server,
        services: ids,
        consumes: vec![],
        framework: None,
    };
    let options = veld_codegen::with_target_name(
        &json!({ "typescript": "es2022", "messaging": ["kafka", "rabbitmq"] }),
        "t",
    );
    let files = Node.generate_dyn(&req, &options).unwrap();
    write(&dir.join("server"), &files, &WriteOptions::default()).unwrap();
    std::fs::copy(
        repo_root().join("tests/toolchain/cross/node/cross.ts"),
        dir.join("cross.ts"),
    )
    .unwrap();
    std::fs::write(
        dir.join("tsconfig.json"),
        serde_json::to_string_pretty(&json!({
            "compilerOptions": {
                "strict": true, "target": "ES2022", "lib": ["ES2022", "dom"], "types": ["node"],
                "module": "commonjs", "moduleResolution": "node10", "esModuleInterop": true,
                "skipLibCheck": true, "outDir": "out", "rootDir": "."
            },
            "include": ["*.ts", "server/**/*.ts"]
        }))
        .unwrap(),
    )
    .unwrap();
    let out = Command::new("node")
        .arg(tsc)
        .args(["-p", "tsconfig.json"])
        .current_dir(dir)
        .output()
        .unwrap();
    must(&out, "tsc of the Node side");
}

fn build_java(ir: &veld_ir::Ir, dir: &Path, class_path: &str) {
    let mut opts = options("gen.e", Some("17"));
    opts["messaging"] = json!(["kafka", "rabbitmq"]);
    let files = run(
        ir,
        Role::Server,
        ir.services.iter().map(|s| s.id).collect(),
        vec![],
        None,
        opts,
    );
    let mut sources = write_files(dir, &files);
    sources.push(repo_root().join("tests/toolchain/cross/java/Cross.java"));
    let list: Vec<String> = sources
        .iter()
        .map(|p| p.display().to_string().replace('\\', "/"))
        .collect();
    std::fs::write(dir.join("sources.args"), list.join("\n")).unwrap();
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
        .current_dir(dir)
        .output()
        .unwrap();
    must(&out, "javac of the Java side");
}

/// The waves of the test. Every pair of languages needs both directions, and a direction of one
/// pair on a channel must not meet the group of another (a group that has read before would start
/// after its committed offsets), so each wave has a run name of its own and two languages: Node
/// and Java, Node and Rust, Java and Rust. In a wave the first language sends on channel `a` and
/// the second on channel `b`.
const WAVES: [[(Lang, Lang); 2]; 3] = [
    [(Lang::Node, Lang::Java), (Lang::Java, Lang::Node)],
    [(Lang::Node, Lang::Rust), (Lang::Rust, Lang::Node)],
    [(Lang::Java, Lang::Rust), (Lang::Rust, Lang::Java)],
];

fn uses(rows: &[(Lang, Lang); 2], lang: Lang) -> bool {
    rows.iter().any(|(a, b)| *a == lang || *b == lang)
}

/// The cargo of the Rust side: the target folder and the scratch folder of the Rust tests
/// (`VELD_RUST_TARGET`, `VELD_RUST_WORK`), so that the C library of the Kafka adapter is built once.
fn rust_target() -> PathBuf {
    std::env::var("VELD_RUST_TARGET").map_or_else(|_| rust_work().join("target"), PathBuf::from)
}

fn rust_work() -> PathBuf {
    std::env::var("VELD_RUST_WORK").map_or_else(
        |_| repo_root().join("tests/toolchain/rust/.work"),
        PathBuf::from,
    )
}

/// The generated crate `cross-server` and the harness crate with the binary `cross`, built; the
/// binary is copied to `dir/cross`, so that another wave's build cannot replace it while it runs.
fn build_rust(ir: &veld_ir::Ir, dir: &Path) {
    let ids = ir.services.iter().map(|s| s.id).collect();
    let req = GenRequest {
        ir,
        role: Role::Server,
        services: ids,
        consumes: vec![],
        framework: None,
    };
    let options = veld_codegen::with_target_name(
        &json!({ "crate-name": "cross-server", "messaging": ["kafka", "rabbitmq"] }),
        "cross-server",
    );
    let files = Rust.generate_dyn(&req, &options).unwrap();
    write(&dir.join("server"), &files, &WriteOptions::default()).unwrap();
    let harness = dir.join("harness");
    std::fs::create_dir_all(harness.join("src/bin")).unwrap();
    // The same library features as the generated crate, so that the C library is built once.
    std::fs::write(
        harness.join("Cargo.toml"),
        "[package]\nname = \"cross-harness\"\nversion = \"0.0.0\"\nedition = \"2021\"\npublish = false\n\n[dependencies]\ncross-server = { path = \"../server\" }\nserde_json = \"1\"\nrdkafka = { version = \"0.38\", default-features = false, features = [\"cmake-build\", \"tokio\"] }\nlapin = { version = \"4\", default-features = false, features = [\"tokio\"] }\ntokio = { version = \"1\", features = [\"rt-multi-thread\", \"macros\", \"time\", \"sync\"] }\n",
    )
    .unwrap();
    std::fs::copy(
        repo_root().join("tests/toolchain/cross/rust/cross.rs"),
        harness.join("src/bin/cross.rs"),
    )
    .unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"server\", \"harness\"]\n",
    )
    .unwrap();
    let lock = repo_root().join("tests/toolchain/rust/Cargo.lock");
    if lock.exists() {
        std::fs::copy(&lock, dir.join("Cargo.lock")).unwrap();
    }
    let mut command = Command::new("cargo");
    command
        .args(["build", "--bins", "-p", "cross-harness"])
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", rust_target())
        .env("CARGO_TERM_COLOR", "never");
    // The first build compiles librdkafka: a generous limit, but a limit.
    let mut build = Proc::spawn("cargo build of the Rust side".into(), command);
    build.finish(Duration::from_secs(45 * 60));
    std::fs::copy(
        rust_target()
            .join("debug")
            .join(format!("cross{}", std::env::consts::EXE_SUFFIX)),
        dir.join(format!("cross{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
}

fn have_cargo() -> bool {
    Command::new("cargo")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Builds the sides of every wave (the Rust side only with `with_rust`), or `None` when a tool is missing and the test is skipped.
fn build(with_rust: bool) -> Option<Vec<Build>> {
    let test = "the cross-language broker test";
    if !require_javac(test) {
        return None;
    }
    let class_path = class_path(test)?;
    let tsc = ts_dir().join("node_modules/typescript/bin/tsc");
    if !tsc.exists() {
        assert!(
            std::env::var("VELD_REQUIRE_TOOLCHAINS").as_deref() != Ok("1"),
            "toolchain required but {} is missing",
            tsc.display()
        );
        eprintln!("SKIPPED {test}: run `npm ci` in tests/toolchain/ts");
        return None;
    }
    if with_rust && !have_cargo() {
        assert!(
            std::env::var("VELD_REQUIRE_TOOLCHAINS").as_deref() != Ok("1"),
            "toolchain required but `cargo` is unavailable"
        );
        eprintln!("SKIPPED {test}: `cargo` is not on PATH");
        return None;
    }
    let wire: Vec<Value> = events();
    let mut waves = Vec::new();
    for (n, rows) in WAVES.iter().enumerate() {
        let run = format!("{}w{n}", run_name());
        let dir = ts_dir().join(format!(".work/cross-{run}"));
        let _ = std::fs::remove_dir_all(&dir);
        for lang in ["node", "java", "rust"] {
            std::fs::create_dir_all(dir.join(lang)).unwrap();
        }
        // Pushed first, so that a failed build still removes the folder.
        waves.push(Build {
            dir,
            run,
            class_path: class_path.clone(),
            rows: *rows,
        });
        let build = &waves[n];
        let ir = contract(&build.run);
        if uses(rows, Lang::Node) {
            build_node(&ir, &build.dir.join("node"), &tsc);
        }
        if uses(rows, Lang::Java) {
            build_java(&ir, &build.dir.join("java"), &build.class_path);
        }
        if with_rust && uses(rows, Lang::Rust) {
            build_rust(&ir, &build.dir.join("rust"));
        }
        std::fs::write(
            build.dir.join("events.json"),
            serde_json::to_string(&wire).unwrap(),
        )
        .unwrap();
    }
    Some(waves)
}

// -- children ---------------------------------------------------------------------------------

/// A program of one side, with its output read by threads; killed when dropped.
struct Proc {
    what: String,
    child: veld_test_support::ProcessTree,
    lines: Receiver<String>,
    seen: Vec<String>,
    stderr: Arc<Mutex<String>>,
    stderr_reader: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.child.kill_tree();
    }
}

impl Proc {
    fn spawn(what: String, mut command: Command) -> Proc {
        // Its own process group, so that a kill reaches what the child started too (a shell's
        // `sleep`), and nothing keeps the pipes open after it.
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = veld_test_support::ProcessTree::spawn(&mut command).unwrap();
        let stdout = child.child_mut().stdout.take().unwrap();
        let mut err = child.child_mut().stderr.take().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&stderr);
        let stderr_reader = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = err.read_to_string(&mut text);
            if let Ok(mut s) = sink.lock() {
                *s = text;
            }
        });
        Proc {
            what,
            child,
            lines,
            seen: Vec::new(),
            stderr,
            stderr_reader: Some(stderr_reader),
        }
    }

    /// Kills the child, collects what it wrote and fails with it.
    fn fail(&mut self, why: &str) -> ! {
        self.child.kill_tree();
        if let Some(reader) = self.stderr_reader.take() {
            // The tree is dead, so the pipe is closed; if something escaped the group and holds
            // it, wait a few seconds, not for ever.
            let end = Instant::now() + Duration::from_secs(5);
            while !reader.is_finished() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            if reader.is_finished() {
                let _ = reader.join();
            }
        }
        self.seen.extend(self.lines.try_iter());
        let err = self.stderr.lock().map(|s| s.clone()).unwrap_or_default();
        panic!(
            "{}: {why}\nstdout:\n{}\nstderr:\n{err}",
            self.what,
            self.seen.join("\n")
        );
    }

    /// Reads until a line starts with `tag`; the output ending, or `limit` passing, is a failure.
    fn wait_for(&mut self, tag: &str, limit: Duration) {
        let end = Instant::now() + limit;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    let found = line == tag || line.starts_with(&format!("{tag} "));
                    self.seen.push(line);
                    if found {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.fail(&format!("no `{tag}` within {limit:?}"))
                }
                Err(RecvTimeoutError::Disconnected) => self.fail(&format!("ended before `{tag}`")),
            }
        }
    }

    /// Reads to the end of the output and requires a clean exit; the lines are in `seen`.
    fn finish(&mut self, limit: Duration) {
        let end = Instant::now() + limit;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => self.seen.push(line),
                Err(RecvTimeoutError::Timeout) => {
                    self.fail(&format!("still running after {limit:?}"))
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        let status = self.child.child_mut().wait().unwrap();
        if !status.success() {
            self.fail(&format!("exited with {status}"));
        }
    }

    /// The JSON after `tag` on every line that starts with it.
    fn tagged(&mut self, tag: &str) -> Vec<Value> {
        let mut out = Vec::new();
        for line in &self.seen {
            if let Some(json) = line.strip_prefix(&format!("{tag} ")) {
                match serde_json::from_str(json) {
                    Ok(v) => out.push(v),
                    Err(e) => {
                        let why = format!("bad JSON `{json}`: {e}");
                        self.fail(&why)
                    }
                }
            }
        }
        out
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Lang {
    Node,
    Java,
    Rust,
}

impl Lang {
    fn name(self) -> &'static str {
        match self {
            Lang::Node => "Node",
            Lang::Java => "Java",
            Lang::Rust => "Rust",
        }
    }
}

fn start(b: &Build, lang: Lang, role: &str, broker: &str, channel: &str) -> Proc {
    let events = b.dir.join("events.json");
    let mut command = match lang {
        Lang::Node => {
            let mut c = Command::new("node");
            c.arg("out/cross.js").current_dir(b.dir.join("node"));
            c
        }
        Lang::Java => {
            let sep = if cfg!(windows) { ";" } else { ":" };
            let mut c = Command::new("java");
            c.args([
                "-cp",
                &format!("classes{sep}{}", b.class_path),
                "veldtest.Cross",
            ])
            .current_dir(b.dir.join("java"));
            c
        }
        Lang::Rust => {
            let mut c = Command::new(
                b.dir
                    .join(format!("rust/cross{}", std::env::consts::EXE_SUFFIX)),
            );
            c.current_dir(b.dir.join("rust"));
            c
        }
    };
    command
        .args([role, broker, channel])
        .arg(events)
        .env("VELD_CROSS_RUN", &b.run);
    Proc::spawn(
        format!("{} {role} on {broker}, channel {channel}", lang.name()),
        command,
    )
}

// -- one direction ----------------------------------------------------------------------------

/// What one direction of one broker found: the partition of every key (Kafka).
type Partitions = BTreeMap<String, u32>;

/// The `type` of every event of a direction, by key.
type Types = BTreeMap<String, String>;

fn direction(b: &Build, broker: &str, from: Lang, to: Lang, channel: &str) -> (Partitions, Types) {
    let mut receiver = start(b, to, "receiver", broker, channel);
    receiver.wait_for("READY", LIMIT);
    let mut sender = start(b, from, "sender", broker, channel);
    sender.finish(LIMIT);
    receiver.finish(LIMIT);
    let label = format!("{} -> {} on {broker}", from.name(), to.name());
    let wire = events();
    let sent = sender.tagged("SENT");
    assert_eq!(sent.len(), wire.len(), "{label}: events sent");
    let mismatches = receiver.tagged("MISMATCH");
    assert!(
        mismatches.is_empty(),
        "{label}: the receiver saw another signature or rules digest than its own: {mismatches:?}"
    );
    check_events(&label, &wire, &sent, &receiver.tagged("EVENT"));
    check_dead_letter(
        &label,
        b,
        channel,
        &wire,
        &sent,
        &sender.tagged("RAW"),
        &receiver.tagged("DEAD"),
    );
    let mut parts = Partitions::new();
    if let Some(map) = receiver.tagged("PARTITIONS").first() {
        for (k, v) in map.as_object().unwrap() {
            parts.insert(k.clone(), u32::try_from(v.as_u64().unwrap()).unwrap());
        }
    }
    let types = sent
        .iter()
        .map(|s| {
            (
                field(s, "subject").unwrap().to_string(),
                field(s, "type").unwrap().to_string(),
            )
        })
        .collect();
    (parts, types)
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a str> {
    v.get(name).and_then(Value::as_str)
}

/// The receiver decoded what was sent: the same canonical text, and the metadata the sender's
/// publisher reported.
fn check_events(label: &str, wire: &[Value], sent: &[Value], got: &[Value]) {
    let handled: Vec<&Value> = wire.iter().filter(|e| e["memo"] != "boom").collect();
    assert_eq!(got.len(), handled.len(), "{label}: events received");
    for event in handled {
        let invoice = field(event, "invoiceId").unwrap();
        let sent = sent
            .iter()
            .find(|s| field(s, "subject") == Some(invoice))
            .unwrap_or_else(|| panic!("{label}: nothing was sent for {invoice}"));
        let got = got
            .iter()
            .find(|g| field(&g["meta"], "subject") == Some(invoice))
            .unwrap_or_else(|| panic!("{label}: nothing was received for {invoice}"));
        assert_eq!(
            field(got, "canonical"),
            Some(veld_codegen::canonical::canonical(event).as_str()),
            "{label}: the decoded value of {invoice}"
        );
        for name in ["id", "source", "type", "subject", "time"] {
            assert!(
                sent.get(name).is_some(),
                "{label}: the sender reported no `{name}`"
            );
            assert_eq!(
                got["meta"].get(name),
                sent.get(name),
                "{label}: the metadata `{name}` of {invoice}"
            );
        }
        assert_eq!(
            field(sent, "source"),
            Some("veld:bookings/Sender"),
            "{label}: source"
        );
        assert!(
            field(sent, "type").is_some_and(|t| t.starts_with("veld:bookings/InvoiceSettled@")),
            "{label}: type {sent}"
        );
        assert_eq!(
            got["meta"]["attempt"], 1,
            "{label}: first attempt of {invoice}"
        );
    }
}

/// The bytes of a hex string.
fn unhex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2), "odd hex: {text}");
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// The keys of the two raw messages the sender writes past its generated publisher: one that is
/// not an envelope and one whose data lacks a required field. The events use `key(0)` to `key(11)`.
const RAW_KEYS: [usize; 2] = [100, 101];

/// A dead-letter copy as the receiver read it: the key and the bytes.
struct Copy {
    key: Option<String>,
    bytes: Vec<u8>,
}

impl Copy {
    fn of(line: &Value) -> Copy {
        Copy {
            key: field(line, "key").map(str::to_string),
            bytes: unhex(field(line, "hex").expect("a copy line has `hex`")),
        }
    }

    /// The copy as a JSON object, or `None` when the bytes are not one.
    fn object(&self) -> Option<Value> {
        let v: Value = serde_json::from_slice(&self.bytes).ok()?;
        v.is_object().then_some(v)
    }
}

/// Three messages must reach `<topic>.dlq` (`spec/events.md` section 10.5), each copied once:
///
/// - the event with the memo `boom`: its handler throws, and with `@retry(max: 1)` it runs twice,
///   then the original is copied with the reason `handler`;
/// - the bytes the sender wrote that are not an envelope: reason `malformed`, so the copy is
///   those bytes as they are, with nothing added, and no retry (the receiver is not asked twice);
/// - the envelope the sender wrote whose data lacks a required field: reason `shape`, so the copy
///   is the envelope with `veldreason`, `veldgroup`, `veldattempts` 0 and `veldissues`, written as
///   canonical JSON. The golden of each is in `tests/wire/events/dead-letter.json`.
///
/// None of the last two reaches the handler (`check_events` counts what the handler decoded).
fn check_dead_letter(
    label: &str,
    b: &Build,
    channel: &str,
    wire: &[Value],
    sent: &[Value],
    raw: &[Value],
    copies: &[Value],
) {
    assert_eq!(
        copies.len(),
        3,
        "{label}: three dead-letter copies (handler, malformed, shape): {copies:?}"
    );
    let copies: Vec<Copy> = copies.iter().map(Copy::of).collect();
    let group = format!("recv-{channel}-{}", b.run);
    let raw_of = |kind: &str| -> &Value {
        let found: Vec<&Value> = raw
            .iter()
            .filter(|r| field(r, "kind") == Some(kind))
            .collect();
        assert_eq!(
            found.len(),
            1,
            "{label}: one raw `{kind}` message sent: {raw:?}"
        );
        found[0]
    };
    check_handler_copy(label, &group, wire, sent, &copies);
    check_malformed_copy(label, raw_of("malformed"), &copies);
    check_shape_copy(label, &group, raw_of("shape"), &copies);
}

fn check_handler_copy(label: &str, group: &str, wire: &[Value], sent: &[Value], copies: &[Copy]) {
    let boom = wire.iter().find(|e| e["memo"] == "boom").unwrap();
    let invoice = field(boom, "invoiceId").unwrap();
    let found: Vec<&Copy> = copies
        .iter()
        .filter(|c| c.key.as_deref() == Some(invoice))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "{label}: one copy with the key of the failed event"
    );
    let copy = found[0]
        .object()
        .unwrap_or_else(|| panic!("{label}: the handler copy is not a JSON object"));
    let original = sent
        .iter()
        .find(|s| field(s, "subject") == Some(invoice))
        .unwrap();
    assert_eq!(
        field(&copy, "veldreason"),
        Some("handler"),
        "{label}: reason {copy}"
    );
    assert_eq!(copy["veldattempts"], 2, "{label}: runs of the handler");
    assert_eq!(field(&copy, "veldgroup"), Some(group), "{label}: group");
    for name in ["id", "source", "type", "time"] {
        assert_eq!(
            copy.get(name),
            original.get(name),
            "{label}: the copy keeps `{name}`"
        );
    }
    assert_eq!(
        veld_codegen::canonical::canonical(&copy["data"]),
        veld_codegen::canonical::canonical(boom),
        "{label}: the copy keeps the data"
    );
}

/// Bytes that are not a JSON object are copied as they are, under the key of the original.
fn check_malformed_copy(label: &str, raw: &Value, copies: &[Copy]) {
    let key = field(raw, "key").unwrap();
    let sent = unhex(field(raw, "hex").unwrap());
    assert!(
        serde_json::from_slice::<Value>(&sent).is_err(),
        "{label}: the malformed message is JSON after all"
    );
    let found: Vec<&Copy> = copies
        .iter()
        .filter(|c| c.key.as_deref() == Some(key))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "{label}: one copy with the key {key} of the malformed message"
    );
    assert_eq!(
        found[0].bytes, sent,
        "{label}: the malformed copy is the original bytes, as they are (section 10.5)"
    );
}

/// The envelope of the original with `veld*` members added, as canonical JSON.
fn check_shape_copy(label: &str, group: &str, raw: &Value, copies: &[Copy]) {
    let key = field(raw, "key").unwrap();
    let sent: Value = serde_json::from_slice(&unhex(field(raw, "hex").unwrap())).unwrap();
    let found: Vec<&Copy> = copies
        .iter()
        .filter(|c| c.key.as_deref() == Some(key))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "{label}: one copy with the key {key} of the shape message"
    );
    let mut want = sent.as_object().unwrap().clone();
    want.insert("veldreason".into(), json!("shape"));
    want.insert("veldgroup".into(), json!(group));
    want.insert("veldattempts".into(), json!(0));
    // `customer` is the field the sender left out; the golden of a missing field is
    // `{"code":"required","message":"is required","path":"$.<field>"}`.
    want.insert(
        "veldissues".into(),
        json!("[{\"code\":\"required\",\"message\":\"is required\",\"path\":\"$.customer\"}]"),
    );
    let want = veld_codegen::canonical::canonical(&Value::Object(want));
    assert_eq!(
        String::from_utf8_lossy(&found[0].bytes),
        want,
        "{label}: the shape copy is the envelope plus veldreason, veldgroup, veldattempts, veldissues"
    );
}

/// Both directions of one broker run side by side (they use different channels).
fn broker_matrix(b: &Build, broker: &str) -> [(Partitions, Types); 2] {
    std::thread::scope(|s| {
        let [(from_a, to_a), (from_b, to_b)] = b.rows;
        let a = s.spawn(move || direction(b, broker, from_a, to_a, "a"));
        let c = s.spawn(move || direction(b, broker, from_b, to_b, "b"));
        [
            a.join().unwrap_or_else(|e| std::panic::resume_unwind(e)),
            c.join().unwrap_or_else(|e| std::panic::resume_unwind(e)),
        ]
    })
}

/// The broker named by `variable`, or `None` when it is not set (a failure with `VELD_REQUIRE_BROKERS=1`).
fn broker(variable: &str) -> bool {
    if std::env::var(variable).is_ok_and(|v| !v.is_empty()) {
        return true;
    }
    assert!(
        std::env::var("VELD_REQUIRE_BROKERS").as_deref() != Ok("1"),
        "brokers are required but {variable} is not set"
    );
    eprintln!("SKIPPED the cross-language test: {variable} is not set");
    false
}

#[test]
fn every_pair_of_node_java_and_rust_exchanges_events_over_kafka_and_rabbitmq() {
    let kafka = broker("VELD_KAFKA");
    let rabbit = broker("VELD_RABBITMQ");
    // The Node and Java sides are always built (cheap); the Rust side, which compiles librdkafka
    // from source, only when a broker is configured (CI sets none).
    let built = build(kafka || rabbit);
    let Some(waves) = built else {
        return;
    };
    let mut runs: Vec<(String, Types)> = Vec::new();
    for b in &waves {
        let (kafka_runs, rabbit_runs) = std::thread::scope(|s| {
            let k = s.spawn(|| kafka.then(|| broker_matrix(b, "kafka")));
            let r = s.spawn(|| rabbit.then(|| broker_matrix(b, "rabbitmq")));
            let joined = |h: std::thread::ScopedJoinHandle<'_, _>| {
                h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
            };
            (joined(k), joined(r))
        });
        for (broker, result) in [("kafka", kafka_runs), ("rabbitmq", rabbit_runs)] {
            for (n, (parts, types)) in result.into_iter().flatten().enumerate() {
                let (from, to) = b.rows[n];
                let label = format!("{} -> {} on {broker}", from.name(), to.name());
                if broker == "kafka" {
                    check_partitions(&label, &parts);
                }
                eprintln!(
                    "cross-language row compared: {label} ({} events)",
                    types.len()
                );
                runs.push((label, types));
            }
        }
    }
    // Three languages, two brokers: the publishers wrote one `type` (the signature of the event),
    // which a consumer does not check (`spec/events.md` section 8), so only this compares them.
    for (label, types) in &runs {
        assert_eq!(
            types, &runs[0].1,
            "the `type` of the events differs between runs ({label})"
        );
    }
}

/// A child that does not say what it should is killed after the limit, and the failure carries
/// what it wrote on both streams.
#[test]
fn a_child_that_outlives_its_limit_is_killed_and_its_output_is_in_the_failure() {
    let mut command = Command::new("sh");
    command.args(["-c", "echo started; echo oops >&2; sleep 600"]);
    let mut child = Proc::spawn("a slow child".into(), command);
    // The shell can take longer than the limit below just to start (Git Bash on a Windows
    // runner): wait until the child has written, so the failure has something to carry.
    child.wait_for("started", Duration::from_secs(60));
    let start = Instant::now();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        child.wait_for("READY", Duration::from_millis(500));
    }));
    let message = *caught.unwrap_err().downcast::<String>().unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "the wait is bounded"
    );
    for want in ["no `READY` within", "started", "oops"] {
        assert!(message.contains(want), "{message}");
    }
}

/// One key goes to one partition, whichever language published it (`spec/events.md` section 10.1).
fn check_partitions(label: &str, got: &Partitions) {
    // The keys of the events and of the two raw messages, which the clients of Node, Java and
    // Rust each wrote with their own producer.
    let keys = events()
        .into_iter()
        .map(|e| field(&e, "invoiceId").unwrap().to_string())
        .chain(RAW_KEYS.iter().map(|i| key(*i)));
    let want: Partitions = keys
        .map(|k| {
            let p = partition_of(&k, PARTITIONS);
            (k, p)
        })
        .collect();
    assert_eq!(
        &want, got,
        "{label}: the partitions are not the murmur2 ones"
    );
    assert!(
        want.values()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            > 1,
        "the keys use more than one partition"
    );
}
