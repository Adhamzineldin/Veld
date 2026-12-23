//! The generated Node servers the Kotlin client is called against: compiled once with the TypeScript
//! compiler of `tests/toolchain/ts`, started in a process of their own.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{Value, json};
use veld_codegen::{DynGenerator, GenRequest, Role};
use veld_emit_node::Node;
use veld_emit_typescript::TypeScript;
use veld_ir::{Ir, ServiceId};
use veld_project::output::{WriteOptions, write};
use veld_test_support::{ProcessTree, run_limited};

use super::kotlin::{Unavailable, skip};
use super::{compile_source, orders_ir, read, repo_root};

/// A server in another process; it dies with this value.
pub struct Server {
    _tree: ProcessTree,
    pub url: String,
}

impl Server {
    /// Starts a compiled script, and waits for the `PORT=<n>` it prints.
    pub fn start(work: &Path, script: &str, args: &[&str]) -> Server {
        let mut cmd = Command::new("node");
        cmd.arg(format!("out/{script}"))
            .args(args)
            .current_dir(work)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut tree = ProcessTree::spawn(&mut cmd).expect("cannot start the server");
        let mut line = String::new();
        BufReader::new(tree.child_mut().stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port = line
            .trim()
            .strip_prefix("PORT=")
            .unwrap_or_else(|| panic!("{script} did not report a port: {line:?}"));
        Server {
            url: format!("http://127.0.0.1:{port}"),
            _tree: tree,
        }
    }
}

/// The folder with the compiled servers, or `None` when Node or the packages are missing.
pub fn servers(test: &str) -> Option<&'static PathBuf> {
    static BUILT: OnceLock<Result<PathBuf, Unavailable>> = OnceLock::new();
    match BUILT.get_or_init(|| {
        std::panic::catch_unwind(build).unwrap_or_else(|e| {
            let message = e.downcast_ref::<String>().cloned();
            Err(Unavailable::Failed(message.unwrap_or_else(|| {
                "the build of the servers panicked".into()
            })))
        })
    }) {
        Ok(work) => Some(work),
        Err(why) => skip(test, why),
    }
}

fn put(dir: &Path, generator: &dyn DynGenerator, ir: &Ir, role: Role, services: &[&str]) {
    let ids = |keep: &dyn Fn(&str) -> bool| -> Vec<ServiceId> {
        let named = ir.services.iter().filter(|s| keep(&s.name));
        named.map(|s| s.id).collect()
    };
    let consumed = role == Role::Server && services == ["Orders"];
    let req = GenRequest {
        ir,
        role,
        services: ids(&|name| services.contains(&name)),
        consumes: ids(&|name| consumed && name == "Iam"),
        framework: None,
    };
    let options = veld_codegen::with_target_name(&Value::Null, "t");
    let files = generator
        .generate_dyn(&req, &options)
        .unwrap_or_else(|d| panic!("{}: {d:?}", dir.display()));
    write(dir, &files, &WriteOptions::default()).unwrap();
}

fn build() -> Result<PathBuf, Unavailable> {
    let ts = repo_root().join("tests/toolchain/ts");
    let tsc = ts.join("node_modules/typescript/bin/tsc");
    if !tsc.is_file() || !ts.join("node_modules/ws/package.json").is_file() {
        return Err(Unavailable::Missing(
            "run `npm ci` in tests/toolchain/ts".into(),
        ));
    }
    if Command::new("node").arg("--version").output().is_err() {
        return Err(Unavailable::Missing("`node` is not on PATH".into()));
    }
    let work = ts.join(".work/kotlin");
    let _ = std::fs::remove_dir_all(&work);
    let orders = orders_ir("orders", &|s| s.to_string());
    let live = compile_source(
        "live",
        &read("tests/toolchain/contract/streaming/live.veld"),
    );
    let shop = compile_source("shop", &read("tests/toolchain/contract/equality/shop.veld"));
    put(
        &work.join("orders/server"),
        &Node,
        &orders,
        Role::Server,
        &["Orders"],
    );
    put(
        &work.join("live/server"),
        &Node,
        &live,
        Role::Server,
        &["Live", "Vault"],
    );
    put(
        &work.join("live/client"),
        &TypeScript,
        &live,
        Role::Client,
        &["Live", "Vault"],
    );
    put(
        &work.join("shop/srv_alpha"),
        &Node,
        &shop,
        Role::Server,
        &["Alpha"],
    );
    put(
        &work.join("shop/srv_beta"),
        &Node,
        &shop,
        Role::Server,
        &["Beta"],
    );
    for (folder, script) in [
        ("orders", "serve.ts"),
        ("live", "stream_server.ts"),
        ("live", "flaky.ts"),
        ("live", "flaky_serve.ts"),
        ("shop", "eq_serve.ts"),
    ] {
        std::fs::copy(ts.join(script), work.join(folder).join(script)).unwrap();
    }
    let config = json!({
        "compilerOptions": {
            "strict": true, "target": "ES2022", "lib": ["ES2022"], "types": ["node"],
            "module": "commonjs", "moduleResolution": "node10", "esModuleInterop": true,
            "skipLibCheck": true, "outDir": "out", "rootDir": "."
        },
        "include": ["orders/**/*.ts", "live/**/*.ts", "shop/**/*.ts"]
    });
    std::fs::write(work.join("tsconfig.json"), config.to_string()).unwrap();
    let mut cmd = Command::new("node");
    cmd.arg(&tsc)
        .args(["-p", "tsconfig.json"])
        .current_dir(&work);
    let out = run_limited(&mut cmd, Duration::from_secs(300)).unwrap_or_else(|e| panic!("{e}"));
    assert!(
        out.status.success(),
        "tsc failed:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    Ok(work)
}
