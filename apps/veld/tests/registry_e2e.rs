//! End to end against the REAL Go registry: a throwaway PostgreSQL cluster, the registry built
//! from `registry/`, and the real `veld` binary doing login, publish, add, check, generate,
//! and the tamper checks.
//!
//! Needs `go` and a PostgreSQL server, in one of two ways:
//!
//! * `VELD_PG_URL`: the admin DSN of a running server (for example a container, see
//!   `docs/guides/testing.md`). Each test creates a database of its own with a random name through
//!   `psql`, hands its DSN to the registry and drops it when the stack is dropped. No `initdb`.
//! * else the server binaries (`VELD_PG_BIN`, else the default install path): a throwaway cluster.
//!
//! With neither, the test is skipped with a message, unless `VELD_REQUIRE_TOOLCHAINS=1`.
//!
//! One test also runs against a registry that is already there (`VELD_STAGING_URL`, see `registry/README.md`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::*;
use predicates::prelude::*;
use serde_json::{Value, json};
use tempfile::tempdir;

const EXE: &str = std::env::consts::EXE_SUFFIX;

fn require() -> bool {
    std::env::var("VELD_REQUIRE_TOOLCHAINS").is_ok_and(|v| v == "1")
}

fn pg_bin() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = std::env::var_os("VELD_PG_BIN").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(p));
    }
    candidates.push(PathBuf::from(r"C:\Program Files\PostgreSQL\17\bin"));
    if let Ok(dirs) = fs::read_dir("/usr/lib/postgresql") {
        candidates.extend(dirs.flatten().map(|d| d.path().join("bin")));
    }
    candidates.into_iter().find(|d| {
        d.join(format!("initdb{EXE}")).is_file() && d.join(format!("pg_ctl{EXE}")).is_file()
    })
}

fn have_go() -> bool {
    Command::new("go")
        .arg("version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The admin DSN of a running server (`VELD_PG_URL`), when one is given.
fn pg_url() -> Option<String> {
    std::env::var("VELD_PG_URL").ok().filter(|v| !v.is_empty())
}

/// `url` with its database name replaced (`postgres://u:p@h:5432/db?x=y` -> `.../name?x=y`).
fn with_database(url: &str, name: &str) -> String {
    let (base, query) = url.split_once('?').map_or((url, ""), |(b, q)| (b, q));
    let authority_start = base.find("://").map_or(0, |i| i + 3);
    let end = base[authority_start..]
        .find('/')
        .map_or(base.len(), |i| authority_start + i);
    let query = if query.is_empty() {
        String::new()
    } else {
        format!("?{query}")
    };
    format!("{}/{name}{query}", &base[..end])
}

/// Runs one SQL statement against `dsn` with `psql`.
fn psql(dsn: &str, sql: &str) -> std::io::Result<std::process::Output> {
    Command::new("psql")
        .args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", dsn, "-c", sql])
        .stdin(Stdio::null())
        .output()
}

/// A database of this test's own on a running server, dropped with the guard.
struct OwnDatabase {
    admin: String,
    name: String,
}

impl OwnDatabase {
    fn create(admin: &str) -> OwnDatabase {
        let name = format!(
            "veld_e2e_{}_{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        let out = psql(admin, &format!("CREATE DATABASE {name}"))
            .unwrap_or_else(|e| panic!("VELD_PG_URL is set but psql could not run: {e}"));
        assert!(
            out.status.success(),
            "CREATE DATABASE failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        OwnDatabase {
            admin: admin.to_string(),
            name,
        }
    }

    fn dsn(&self) -> String {
        with_database(&self.admin, &self.name)
    }
}

impl Drop for OwnDatabase {
    fn drop(&mut self) {
        let _ = psql(
            &self.admin,
            &format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", self.name),
        );
    }
}

/// Everything that must be torn down, whatever happens in the test.
struct Env {
    own_db: Option<OwnDatabase>,
    pg_bin: PathBuf,
    pg_data: PathBuf,
    pg_started: bool,
    registry: Option<veld_test_support::ProcessTree>,
}

impl Drop for Env {
    fn drop(&mut self) {
        drop(self.registry.take());
        if self.pg_started {
            let _ = Command::new(self.pg_bin.join(format!("pg_ctl{EXE}")))
                .args(["stop", "-m", "immediate", "-D"])
                .arg(&self.pg_data)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn run_ok(cmd: &mut Command, what: &str) {
    let out = cmd.output().unwrap_or_else(|e| panic!("{what}: {e}"));
    assert!(
        out.status.success(),
        "{what} failed\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn start_postgres(env: &mut Env, work: &Path, port: u16) {
    let initdb = env.pg_bin.join(format!("initdb{EXE}"));
    run_ok(
        Command::new(initdb)
            .args(["-U", "veld", "--auth=trust", "-E", "UTF8", "-D"])
            .arg(&env.pg_data)
            .stdin(Stdio::null()),
        "initdb",
    );
    let mut opts = format!("-p {port} -c listen_addresses=127.0.0.1 -c fsync=off");
    if !cfg!(windows) {
        opts.push_str(&format!(" -c unix_socket_directories={}", work.display()));
    }
    // pg_ctl must not inherit our pipes, or it would never return.
    let status = Command::new(env.pg_bin.join(format!("pg_ctl{EXE}")))
        .args(["start", "-w", "-t", "60", "-D"])
        .arg(&env.pg_data)
        .arg("-l")
        .arg(work.join("postgres.log"))
        .arg("-o")
        .arg(opts)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(
        status.success(),
        "pg_ctl start failed:\n{}",
        fs::read_to_string(work.join("postgres.log")).unwrap_or_default()
    );
    env.pg_started = true;
    run_ok(
        Command::new(env.pg_bin.join(format!("createdb{EXE}")))
            .args([
                "-h",
                "127.0.0.1",
                "-p",
                &port.to_string(),
                "-U",
                "veld",
                "veldtest",
            ])
            .stdin(Stdio::null()),
        "createdb",
    );
}

fn api(method: &str, url: &str, bearer: Option<&str>, body: Option<Value>) -> Value {
    let mut req = ureq::request(method, url);
    if let Some(t) = bearer {
        req = req.set("Authorization", &format!("Bearer {t}"));
    }
    let resp = match body {
        Some(b) => req
            .set("Content-Type", "application/json")
            .send_bytes(b.to_string().as_bytes()),
        None => req.call(),
    };
    match resp {
        Ok(r) => serde_json::from_reader(r.into_reader()).unwrap_or(Value::Null),
        Err(e) => panic!("{method} {url}: {e}"),
    }
}

fn wait_for_registry(base: &str, child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("the registry exited early: {status}");
        }
        if ureq::get(&format!("{base}/api/v1/stats")).call().is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!("the registry did not become ready");
}

const INVOICES: &str =
    "/// An invoice from the billing package.\nmodel Invoice {\n  id: uuid\n  total: decimal\n}\n";

const ORDERS: &str = r#"use @acme/billing:invoices.{Invoice}

model Order {
  id: uuid
  invoice?: Invoice
}

service Orders at "/orders" {
  get "/{id}" getOrder(id: uuid) -> Order | NotFound
}
"#;

fn lib_toml(base: &str) -> String {
    format!(
        "[library]\nname = \"billing\"\ncontracts = \"billing\"\npackage = \"@acme/billing\"\nversion = \"1.2.0\"\ndescription = \"Invoices\"\n\n[registry]\nurl = \"{base}\"\n"
    )
}

const APP_TOML: &str = r#"[service]
name = "app"
contracts = "contracts"

[server]
name = "api"
emitter = "node"
out = "generated/server"
"#;

fn cached(app: &Path, file: &str) -> PathBuf {
    app.join(".veld/packages/@acme/billing/1.2.0").join(file)
}
/// A running registry (real Go server, throwaway PostgreSQL) with a user, the `acme` org and a
/// write token. Dropping it tears everything down.
struct Stack {
    // Field order matters: the processes stop before the directory is removed.
    _env: Env,
    work: tempfile::TempDir,
    base: String,
    token: String,
}

/// Starts the stack; `None` when `go` or PostgreSQL is missing (unless they are required).
fn start_stack() -> Option<Stack> {
    let url = pg_url();
    let pg = if url.is_some() { None } else { pg_bin() };
    if !have_go() || (url.is_none() && pg.is_none()) {
        let why = format!(
            "go on PATH: {}, PostgreSQL (VELD_PG_URL or the binaries, VELD_PG_BIN): {}",
            have_go(),
            url.is_some() || pg.is_some()
        );
        assert!(!require(), "VELD_REQUIRE_TOOLCHAINS=1 but {why}");
        eprintln!("SKIPPED registry e2e ({why})");
        return None;
    }
    let work = tempdir().unwrap();
    let work_path = work.path().to_path_buf();
    let mut env = Env {
        own_db: None,
        pg_bin: pg.unwrap_or_default(),
        pg_data: work_path.join("pgdata"),
        pg_started: false,
        registry: None,
    };

    // 1. Build the registry.
    let registry_bin = work_path.join(format!("veld-registry{EXE}"));
    run_ok(
        Command::new("go")
            .args(["build", "-o"])
            .arg(&registry_bin)
            .arg("./cmd/veld-registry")
            .current_dir(repo_root().join("registry")),
        "go build",
    );

    // 2. A throwaway PostgreSQL cluster on a free port, trust auth on localhost only.
    let dsn = if let Some(admin) = &url {
        let db = OwnDatabase::create(admin);
        let dsn = db.dsn();
        env.own_db = Some(db);
        dsn
    } else {
        let pg_port = free_port();
        start_postgres(&mut env, &work_path, pg_port);
        format!("postgres://veld@127.0.0.1:{pg_port}/veldtest?sslmode=disable")
    };

    // 3. The registry on a free port.
    let port = free_port();
    let base = format!("http://127.0.0.1:{port}");
    let mut cmd = Command::new(&registry_bin);
    cmd.args(["--addr", &format!("127.0.0.1:{port}"), "--dsn", &dsn])
        .args(["--registration", "open"])
        .args(["--secret", "e2e-test-secret-0123456789abcdef", "--storage"])
        .arg(work_path.join("storage"))
        .current_dir(&work_path);
    let mut child = veld_test_support::ProcessTree::spawn_silent(&mut cmd).unwrap();
    wait_for_registry(&base, child.child_mut());
    env.registry = Some(child);

    // 4. A user, an org and a write token, through the API.
    let reg = api(
        "POST",
        &format!("{base}/api/v1/auth/register"),
        None,
        Some(
            json!({"email": "e2e@example.com", "username": "e2e", "password": "correct horse battery"}),
        ),
    );
    let jwt = reg["token"].as_str().unwrap().to_string();
    api(
        "POST",
        &format!("{base}/api/v1/orgs"),
        Some(&jwt),
        Some(json!({"name": "acme"})),
    );
    let tok = api(
        "POST",
        &format!("{base}/api/v1/tokens"),
        Some(&jwt),
        Some(json!({"name": "ci", "scopes": ["read", "write"]})),
    );
    let token = tok["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("vtk_"), "unexpected token shape");
    Some(Stack {
        _env: env,
        work,
        base,
        token,
    })
}

#[test]
fn publish_add_check_generate_and_tamper_against_the_real_registry() {
    let Some(stack) = start_stack() else {
        return;
    };
    let work_path = stack.work.path().to_path_buf();
    let (base, token) = (stack.base.clone(), stack.token.clone());

    let home = work_path.join("home");
    let lib = work_path.join("lib");
    let app = work_path.join("app");
    let veld_in = |dir: &Path| {
        let mut cmd = veld(dir);
        cmd.env("VELD_HOME", &home);
        cmd
    };

    // 5a. Login: the token is validated, stored, and never printed.
    fs::create_dir_all(&lib).unwrap();
    veld_in(&lib)
        .args([
            "login",
            "--registry",
            &base,
            "--token",
            "vtk_not_a_real_token",
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("rejected the token"));
    veld_in(&lib)
        .args(["login", "--registry", &base])
        .write_stdin(format!("{token}\n"))
        .assert()
        .success()
        .stdout(predicate::str::contains("logged in to").and(predicate::str::contains("as e2e")))
        .stdout(predicate::str::contains(&token).not())
        .stderr(predicate::str::contains(&token).not());
    let creds = fs::read_to_string(home.join("credentials.toml")).unwrap();
    assert!(creds.contains(&token) && creds.contains(&base));

    // 5b. Publish a library package.
    write(&lib, "veld.toml", &lib_toml(&base));
    write(&lib, "billing/invoices.veld", INVOICES);
    veld_in(&lib)
        .args(["publish", "--dry-run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("@acme/billing@1.2.0"))
        .stdout(predicate::str::contains("nothing was uploaded"));
    veld_in(&lib)
        .arg("publish")
        .assert()
        .success()
        .stdout(predicate::str::contains("published @acme/billing@1.2.0"));
    veld_in(&lib)
        .arg("publish")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("already published"));

    // 5c. In another project: add, check, generate.
    fs::create_dir_all(&app).unwrap();
    write(
        &app,
        "veld.toml",
        &format!("{APP_TOML}\n[registry]\nurl = \"{base}\"\n"),
    );
    write(&app, "contracts/orders.veld", ORDERS);
    veld_in(&app).arg("check").assert().code(1);
    veld_in(&app)
        .args(["add", "@acme/billing"])
        .assert()
        .success()
        .stdout(predicate::str::contains("added @acme/billing@1.2.0"));
    let toml = fs::read_to_string(app.join("veld.toml")).unwrap();
    assert!(
        toml.contains("[dependencies]") && toml.contains("\"@acme/billing\" = \"^1.2.0\""),
        "{toml}"
    );
    assert!(
        toml.contains("[server]"),
        "the rest of veld.toml is preserved"
    );
    let lock = fs::read_to_string(app.join("veld.lock")).unwrap();
    assert!(
        lock.contains("name = \"@acme/billing\"") && lock.contains("version = \"1.2.0\""),
        "{lock}"
    );
    assert!(cached(&app, "contracts/invoices.veld").is_file());
    assert!(!lock.contains(&token), "the lock never holds the token");

    veld_in(&app)
        .arg("check")
        .assert()
        .success()
        .stdout(predicate::str::contains("1 service"));
    veld_in(&app).arg("generate").assert().success();
    let generated = tree(&app.join("generated/server"));
    let has_invoice = generated
        .values()
        .any(|b| String::from_utf8_lossy(b).contains("Invoice"));
    assert!(
        has_invoice,
        "the dependency's types are generated: {:?}",
        generated.keys()
    );

    // A missing cache is reinstalled from the lock by `check` (and by `install`).
    fs::remove_dir_all(app.join(".veld")).unwrap();
    veld_in(&app)
        .arg("check")
        .assert()
        .success()
        .stdout(predicate::str::contains("installed @acme/billing@1.2.0"));
    fs::remove_dir_all(app.join(".veld")).unwrap();
    veld_in(&app)
        .arg("install")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "1 package installed from veld.lock",
        ));

    // 6. Tampering fails loudly.
    let original = fs::read_to_string(cached(&app, "contracts/invoices.veld")).unwrap();
    fs::write(
        cached(&app, "contracts/invoices.veld"),
        "model Invoice { id: uuid }\n",
    )
    .unwrap();
    veld_in(&app)
        .arg("check")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("checksum mismatch"));
    fs::write(cached(&app, "contracts/invoices.veld"), original).unwrap();
    veld_in(&app).arg("check").assert().success();

    let good_lock = fs::read_to_string(app.join("veld.lock")).unwrap();
    let sha_line = good_lock
        .lines()
        .find(|l| l.starts_with("sha256 = "))
        .unwrap()
        .to_string();
    let bad_lock = good_lock.replace(&sha_line, &format!("sha256 = \"{}\"", "0".repeat(64)));
    fs::write(app.join("veld.lock"), &bad_lock).unwrap();
    veld_in(&app)
        .arg("check")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("checksum mismatch"));
    fs::remove_dir_all(app.join(".veld")).unwrap();
    veld_in(&app)
        .arg("install")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("checksum mismatch"));
    assert!(
        !cached(&app, "contracts/invoices.veld").exists(),
        "a rejected package is never installed"
    );
    fs::write(app.join("veld.lock"), good_lock).unwrap();
    veld_in(&app).arg("install").assert().success();

    // Logout forgets the token; publishing then fails without touching the network.
    veld_in(&lib)
        .arg("logout")
        .assert()
        .success()
        .stdout(predicate::str::contains("logged out"));
    veld_in(&lib)
        .arg("publish")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("not logged in"));

    // 7. Teardown happens in `Env::drop`.
}

const MONEY: &str =
    "/// An amount of money.\nmodel Money {\n  amount: decimal\n  currency: string\n}\n";

const BILLING_INVOICES: &str = "use @acme/money:money.{Money}\n\n/// An invoice with a total in money.\nmodel Invoice {\n  id: uuid\n  total: Money\n}\n";

const PAYSLIPS: &str =
    "use @acme/money:money.{Money}\n\nmodel Payslip {\n  id: uuid\n  net: Money\n}\n";

/// A library project that publishes `package` at `version` from `contracts_dir`.
fn lib_project(base: &str, name: &str, version: &str) -> String {
    format!(
        "[library]\nname = \"{name}\"\ncontracts = \"{name}\"\npackage = \"@acme/{name}\"\nversion = \"{version}\"\n\n[registry]\nurl = \"{base}\"\n"
    )
}

fn package_versions(base: &str, name: &str) -> Value {
    api(
        "GET",
        &format!("{base}/api/v1/packages/acme/{name}/versions"),
        None,
        None,
    )
}

#[test]
fn transitive_dependencies_against_the_real_registry() {
    let Some(stack) = start_stack() else {
        return;
    };
    let work = stack.work.path().to_path_buf();
    let (base, token) = (stack.base.clone(), stack.token.clone());
    let home = work.join("home");
    let veld_in = |dir: &Path| {
        let mut cmd = veld(dir);
        cmd.env("VELD_HOME", &home);
        cmd
    };
    let money = work.join("money");
    let billing = work.join("billing");
    let payroll = work.join("payroll");
    let app = work.join("app");
    for d in [&money, &billing, &payroll, &app] {
        fs::create_dir_all(d).unwrap();
    }
    veld_in(&money)
        .args(["login", "--registry", &base])
        .write_stdin(format!("{token}\n"))
        .assert()
        .success();

    // 1. @acme/money 1.0.0 has no dependencies.
    write(&money, "veld.toml", &lib_project(&base, "money", "1.0.0"));
    write(&money, "money/money.veld", MONEY);
    veld_in(&money).arg("publish").assert().success();

    // 2. @acme/billing depends on money ^1 and uses its types.
    write(
        &billing,
        "veld.toml",
        &lib_project(&base, "billing", "1.0.0"),
    );
    write(&billing, "billing/invoices.veld", BILLING_INVOICES);
    veld_in(&billing)
        .args(["add", "@acme/money@^1"])
        .assert()
        .success();
    veld_in(&billing)
        .arg("publish")
        .assert()
        .success()
        .stdout(predicate::str::contains("published @acme/billing@1.0.0"));

    // The registry exposes the dependencies in its versions listing, so resolving never
    // downloads a package.
    let listed = package_versions(&base, "billing");
    assert_eq!(
        listed[0]["dependencies"],
        json!({"@acme/money": "^1"}),
        "{listed}"
    );
    assert_eq!(
        package_versions(&base, "money")[0]["dependencies"],
        json!({})
    );

    // 3. In a project, `veld add @acme/billing` installs money transitively.
    write(
        &app,
        "veld.toml",
        &format!("{APP_TOML}\n[registry]\nurl = \"{base}\"\n"),
    );
    write(&app, "contracts/orders.veld", ORDERS);
    veld_in(&app)
        .args(["add", "@acme/billing"])
        .assert()
        .success()
        .stdout(predicate::str::contains("added @acme/billing@1.0.0"))
        .stdout(predicate::str::contains("1 package it depends on"));
    let toml = fs::read_to_string(app.join("veld.toml")).unwrap();
    assert!(
        toml.contains("\"@acme/billing\" = \"^1.0.0\"") && !toml.contains("@acme/money"),
        "only the direct dependency is written to veld.toml:\n{toml}"
    );
    let lock = fs::read_to_string(app.join("veld.lock")).unwrap();
    assert!(
        lock.contains("name = \"@acme/money\"")
            && lock.contains("dependencies = [\"@acme/money\"]"),
        "the lock holds the whole graph:\n{lock}"
    );
    let installed = |pkg: &str, v: &str| app.join(".veld/packages/@acme").join(pkg).join(v);
    assert!(
        installed("billing", "1.0.0")
            .join("contracts/invoices.veld")
            .is_file()
    );
    assert!(
        installed("money", "1.0.0")
            .join("contracts/money.veld")
            .is_file()
    );

    veld_in(&app).arg("check").assert().success();
    veld_in(&app).arg("generate").assert().success();
    let generated = tree(&app.join("generated/server"));
    let all: String = generated
        .values()
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .collect();
    assert!(
        all.contains("Invoice") && all.contains("Money") && all.contains("currency"),
        "billing's types and the money types they reference are generated: {:?}",
        generated.keys()
    );

    // `veld install` restores exactly the locked graph.
    fs::remove_dir_all(app.join(".veld")).unwrap();
    veld_in(&app)
        .arg("install")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "2 packages installed from veld.lock",
        ));
    assert!(
        installed("money", "1.0.0")
            .join("contracts/money.veld")
            .is_file()
    );

    // 4. The project may only use packages it depends on directly.
    let orders_with_money = format!("use @acme/money:money.{{Money}}\n{ORDERS}");
    write(&app, "contracts/orders.veld", &orders_with_money);
    veld_in(&app)
        .arg("check")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("E0206"))
        .stderr(predicate::str::contains(
            "`@acme/money` is not a direct dependency of the project",
        ))
        .stderr(predicate::str::contains("veld add @acme/money"));
    write(&app, "contracts/orders.veld", ORDERS);
    veld_in(&app).arg("check").assert().success();

    // 5. A conflict: payroll needs money ^2, billing needs money ^1.
    write(&money, "veld.toml", &lib_project(&base, "money", "2.0.0"));
    veld_in(&money).arg("publish").assert().success();
    write(
        &payroll,
        "veld.toml",
        &lib_project(&base, "payroll", "1.0.0"),
    );
    write(&payroll, "payroll/payslips.veld", PAYSLIPS);
    veld_in(&payroll)
        .args(["add", "@acme/money@^2"])
        .assert()
        .success();
    veld_in(&payroll).arg("publish").assert().success();

    let toml_before = fs::read_to_string(app.join("veld.toml")).unwrap();
    let lock_before = fs::read_to_string(app.join("veld.lock")).unwrap();
    let out = veld_in(&app)
        .args(["add", "@acme/payroll"])
        .assert()
        .code(1);
    let stderr = String::from_utf8_lossy(&out.get_output().stderr).into_owned();
    assert!(
        stderr.contains("cannot resolve @acme/money")
            && stderr.contains("veld.toml → @acme/billing@1.0.0 → @acme/money@^1")
            && stderr.contains("veld.toml → @acme/payroll@1.0.0 → @acme/money@^2"),
        "the conflict shows both dependency paths:\n{stderr}"
    );
    assert_eq!(
        fs::read_to_string(app.join("veld.toml")).unwrap(),
        toml_before
    );
    assert_eq!(
        fs::read_to_string(app.join("veld.lock")).unwrap(),
        lock_before
    );
    assert!(
        !app.join(".veld/packages/@acme/payroll").exists(),
        "a failed add installs nothing"
    );
    veld_in(&app).arg("check").assert().success();

    // 6. Tampering with a transitive package is caught too.
    let money_file = installed("money", "1.0.0").join("contracts/money.veld");
    fs::write(&money_file, "model Money { amount: decimal }\n").unwrap();
    veld_in(&app)
        .arg("check")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("checksum mismatch"));
}

/// Where [`publishing_depending_and_impact_against_the_real_registry`] runs.
struct Target {
    base: String,
    token: String,
    org: String,
    /// The local registry and its directory; none for a running one.
    _stack: Option<Stack>,
}

/// The running registry of `VELD_STAGING_URL`, with `VELD_STAGING_TOKEN` (scopes `read` and
/// `write`) and `VELD_STAGING_ORG`; else a registry of this test's own.
fn target() -> Option<Target> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    if let Some(url) = var("VELD_STAGING_URL") {
        let need = |name| var(name).unwrap_or_else(|| panic!("VELD_STAGING_URL needs {name}"));
        return Some(Target {
            base: url.trim_end_matches('/').to_string(),
            token: need("VELD_STAGING_TOKEN"),
            org: need("VELD_STAGING_ORG"),
            _stack: None,
        });
    }
    let stack = start_stack()?;
    Some(Target {
        base: stack.base.clone(),
        token: stack.token.clone(),
        org: "acme".to_string(),
        _stack: Some(stack),
    })
}

/// A published version, withdrawn at the end also when the test fails: nobody resolves to it later.
struct Published {
    url: String,
    token: String,
}

impl Drop for Published {
    fn drop(&mut self) {
        let done = ureq::post(&format!("{}/yank", self.url))
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("Content-Type", "application/json")
            .send_bytes(br#"{"reason":"integration test"}"#);
        if let Err(e) = done {
            eprintln!("could not yank {}: {e}", self.url);
        }
    }
}

/// Two packages, one of which depends on the other, and what `veld impact` says before the first
/// one changes. It creates nothing else, so it can run against a registry that others use.
#[test]
fn publishing_depending_and_impact_against_the_real_registry() {
    let Some(target) = target() else {
        return;
    };
    let (base, org) = (&target.base, &target.org);
    let work = tempdir().unwrap();
    let home = work.path().join("home");
    let (money, billing) = (work.path().join("money"), work.path().join("billing"));
    let veld_in = |dir: &Path| {
        let mut cmd = veld(dir);
        cmd.env("VELD_HOME", &home).env_remove("VELD_REGISTRY");
        cmd
    };
    // A version is published once, so each run has its own.
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let version = format!("1.0.{seconds}");
    let config = |name: &str| {
        format!(
            "[library]\nname = \"{name}\"\ncontracts = \"{name}\"\npackage = \"@{org}/veldit_{name}\"\nversion = \"{version}\"\ndescription = \"Written by the integration test of Veld\"\n\n[registry]\nurl = \"{base}\"\n"
        )
    };
    let publish = |dir: &Path, name: &str| {
        veld_in(dir)
            .arg("publish")
            .assert()
            .success()
            .stdout(predicate::str::contains(format!(
                "published @{org}/veldit_{name}@{version}"
            )));
        Published {
            url: format!("{base}/api/v1/packages/{org}/veldit_{name}/{version}"),
            token: target.token.clone(),
        }
    };

    write(&money, "veld.toml", &config("money"));
    write(&money, "money/money.veld", MONEY);
    veld_in(&money)
        .args(["login", "--registry", base])
        .write_stdin(format!("{}\n", target.token))
        .assert()
        .success()
        .stdout(predicate::str::contains(&target.token).not());
    let _money = publish(&money, "money");

    write(&billing, "veld.toml", &config("billing"));
    let invoices = BILLING_INVOICES.replace("@acme/money", &format!("@{org}/veldit_money"));
    write(&billing, "billing/invoices.veld", &invoices);
    let wanted = format!("@{org}/veldit_money@^{version}");
    veld_in(&billing)
        .args(["add", &wanted])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "@{org}/veldit_money@{version}"
        )));
    veld_in(&billing).arg("check").assert().success();
    let _billing = publish(&billing, "billing");

    // The first package loses a field: the registry says who depends on it.
    git(&money, &["init", "-q"]);
    git(&money, &["add", "-A"]);
    git(&money, &["commit", "-q", "-m", "published"]);
    write(
        &money,
        "money/money.veld",
        &MONEY.replace("  currency: string\n", ""),
    );
    let out = veld_in(&money)
        .args(["impact", "--against", "HEAD", "--format", "json"])
        .output()
        .unwrap();
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["result"]["breaking"], true, "{doc:#}");
    assert_eq!(
        doc["result"]["registry"],
        json!({
            "consulted": true,
            "asked": [format!("@{org}/veldit_money")],
            "reason": null,
            "dependents": [{
                "on": format!("@{org}/veldit_money"),
                "package": format!("@{org}/veldit_billing"),
                "version": version,
                "range": format!("^{version}"),
            }],
        }),
        "{doc:#}"
    );
}

/// Runs `git` as a user of the test's own.
fn git(dir: &Path, args: &[&str]) {
    let mut cmd = Command::new("git");
    cmd.args(["-c", "user.name=veld", "-c", "user.email=veld@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir);
    run_ok(&mut cmd, "git");
}
