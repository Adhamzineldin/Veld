//! The generated packages with the real Swift compiler: one SwiftPM build of several generated
//! modules and one program that uses them (`tests/toolchain/swift/Checks`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use common::{
    contract_ir, contracts_ir, dir_map, file_map, missing, orders_ir, repo_root, run_ok, succeeds,
    swift_command, swift_module, sync_dir, vectors_ir,
};
use veld_codegen::FileSet;

fn swift_dir() -> PathBuf {
    repo_root().join("tests/toolchain/swift")
}

fn work_dir() -> PathBuf {
    swift_dir().join(".work")
}

/// The generated modules the program uses.
fn modules() -> Vec<(&'static str, FileSet)> {
    vec![
        ("Orders", swift_module(&orders_ir("orders"), "Orders")),
        (
            "OrdersCopy",
            swift_module(&orders_ir("orders"), "OrdersCopy"),
        ),
        (
            "Hazards",
            swift_module(&contract_ir("hazards", "hazards.veld", "weird"), "Hazards"),
        ),
        ("Contracts", swift_module(&contracts_ir(), "Contracts")),
        ("Vectors", swift_module(&vectors_ir().0, "Vectors")),
    ]
}

/// Builds everything once per process and returns the program.
fn build() -> PathBuf {
    let work = work_dir();
    let mut packages: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (module, files) in modules() {
        for (path, bytes) in file_map(&files) {
            packages.insert(format!("{module}/{path}"), bytes);
        }
    }
    sync_dir(&work.join("packages"), &packages);
    sync_dir(&work.join("Checks"), &dir_map(&swift_dir().join("Checks")));
    run_ok(
        swift_command()
            .args(["build", "-j", "4", "--product", "Checks"])
            .args(["-Xswiftc", "-warnings-as-errors"])
            .arg("--package-path")
            .arg(work.join("Checks"))
            .arg("--scratch-path")
            .arg(work.join("build")),
        "swift build",
        Duration::from_secs(1500),
    );
    let exe = if cfg!(windows) {
        "Checks.exe"
    } else {
        "Checks"
    };
    work.join("build/debug").join(exe)
}

/// The program, or `None` (after a note) without a Swift compiler.
fn checks() -> Option<PathBuf> {
    static BUILT: OnceLock<Option<PathBuf>> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            if succeeds(swift_command().arg("--version")) {
                Some(build())
            } else {
                missing("`swift` is not on PATH and VELD_SWIFT is not set");
                None
            }
        })
        .clone()
}

/// Runs one group of checks, which must print `<name> ok`.
fn run_checks(name: &str, args: &[&str]) {
    let Some(exe) = checks() else {
        return;
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg(name).args(args);
    let out = run_ok(&mut cmd, name, Duration::from_secs(120));
    assert!(out.contains(&format!("{name} ok")), "{out}");
    print!("{out}");
}

#[test]
fn wire_goldens() {
    let dir = repo_root().join("tests/wire");
    run_checks("wire", &[&dir.to_string_lossy()]);
}

#[test]
fn values() {
    run_checks("values", &[]);
}
