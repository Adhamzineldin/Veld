//! The Kotlin toolchain: finds the compiler and OkHttp, compiles every fixture and the test
//! programs of `tests/toolchain/kotlin` once, and runs the programs.
//!
//! The compiler is `VELD_KOTLINC` (the script, or the folder that holds `bin/kotlinc`), else the one
//! on PATH. The result stays in `tests/toolchain/kotlin/.work` and is used again while the sources
//! are the same, because one run takes minutes.

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use veld_ir::DeclKind;
use veld_test_support::run_limited;

use super::fixtures::{Fixture, VECTORS, fixtures};
use super::repo_root;

const COMPILE_LIMIT: Duration = Duration::from_secs(1200);
const RUN_LIMIT: Duration = Duration::from_secs(180);

/// OkHttp from Maven Central, by the hash of the file: path, name and SHA-256.
const JARS: [(&str, &str, &str); 2] = [
    (
        "com/squareup/okhttp3/okhttp-jvm/5.5.1",
        "okhttp-jvm-5.5.1.jar",
        "4039527bd1f2e40b66e20b0e52c689cf56074b938ea02678141495f5160f1047",
    ),
    (
        "com/squareup/okio/okio-jvm/3.18.1",
        "okio-jvm-3.18.1.jar",
        "b97b640557a650d15411f2be29aef558c4e422a83653cb18ba494311dbed18be",
    ),
];

/// Why the toolchain cannot be used: it is missing (skip) or the build failed (panic).
#[derive(Clone, Debug)]
pub enum Unavailable {
    Missing(String),
    Failed(String),
}

/// The compiled fixtures and test programs.
pub struct Kotlin {
    classpath: String,
}

pub fn dir() -> PathBuf {
    repo_root().join("tests/toolchain/kotlin")
}

/// Fails when toolchains are required, else says that `test` is skipped.
pub fn skip<T>(test: &str, why: &Unavailable) -> Option<T> {
    match why {
        Unavailable::Failed(message) => panic!("{message}"),
        Unavailable::Missing(message) => {
            assert!(
                std::env::var("VELD_REQUIRE_TOOLCHAINS").as_deref() != Ok("1"),
                "toolchain required but unavailable: {message}"
            );
            eprintln!("SKIPPED {test}: {message}");
            None
        }
    }
}

/// The compiled code, or `None` when the toolchain is missing and not required.
pub fn kotlin(test: &str) -> Option<&'static Kotlin> {
    static BUILT: OnceLock<Result<Kotlin, Unavailable>> = OnceLock::new();
    let built = BUILT.get_or_init(|| {
        std::panic::catch_unwind(build).unwrap_or_else(|e| {
            let message = e.downcast_ref::<String>().cloned();
            Err(Unavailable::Failed(
                message.unwrap_or_else(|| "the build panicked".into()),
            ))
        })
    });
    match built {
        Ok(k) => Some(k),
        Err(why) => skip(test, why),
    }
}

impl Kotlin {
    /// Runs the `main` of a test program, or of a Java source file, and returns what it printed; it must succeed.
    pub fn run(&self, class: &str, args: &[&str]) -> String {
        let mut cmd = Command::new("java");
        cmd.args([
            "-Xmx256m",
            "-Dfile.encoding=UTF-8",
            "-Dstdout.encoding=UTF-8",
        ])
        .args(["-cp", &self.classpath, class])
        .args(args);
        let out = run_limited(&mut cmd, RUN_LIMIT).unwrap_or_else(|e| panic!("{class}: {e}"));
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "{class} failed\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        stdout
    }
}

fn succeeds(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// The folder that holds `lib/kotlin-stdlib.jar` and the script that starts the compiler.
fn compiler() -> Option<(PathBuf, PathBuf)> {
    let name = if cfg!(windows) {
        "kotlinc.bat"
    } else {
        "kotlinc"
    };
    let given = std::env::var_os("VELD_KOTLINC").map(PathBuf::from);
    let scripts = match given {
        Some(path) if path.is_dir() => vec![path.join("bin").join(name), path.join(name)],
        Some(path) => vec![path],
        None => std::env::split_paths(&std::env::var_os("PATH")?)
            .map(|dir| dir.join(name))
            .collect(),
    };
    let script = scripts.into_iter().find(|s| s.is_file())?;
    let home = std::fs::canonicalize(&script).ok()?;
    let home = home.parent()?.parent()?.to_path_buf();
    home.join("lib/kotlin-stdlib.jar")
        .is_file()
        .then(|| (PathBuf::from(plain(&home)), script))
}

/// A path as the JVM reads it: without the `\\?\` of Windows, with slashes.
fn plain(path: &Path) -> String {
    let text = path.display().to_string();
    text.trim_start_matches(r"\\?\").replace('\\', "/")
}

/// The OkHttp jars, fetched once into `.jars` and checked by hash every time.
fn jars() -> Result<Vec<String>, Unavailable> {
    let cache = dir().join(".jars");
    std::fs::create_dir_all(&cache).unwrap();
    JARS.iter()
        .map(|(path, name, sha256)| {
            let file = cache.join(name);
            if !file.is_file() {
                fetch(
                    &format!("https://repo1.maven.org/maven2/{path}/{name}"),
                    &file,
                )?;
            }
            let found = digest(&file)?;
            if found == *sha256 {
                Ok(plain(&file))
            } else {
                Err(Unavailable::Failed(format!(
                    "{} has the SHA-256 {found}, not {sha256}",
                    file.display()
                )))
            }
        })
        .collect()
}

/// Downloads to a file next to `to` first, so that a broken download is never taken for the jar.
fn fetch(url: &str, to: &Path) -> Result<(), Unavailable> {
    let part = to.with_extension(format!("part{}", std::process::id()));
    let out = Command::new("curl")
        .args(["-fsSL", "--max-time", "120", "-o"])
        .arg(&part)
        .arg(url)
        .output();
    match out {
        Ok(o) if o.status.success() => std::fs::rename(&part, to)
            .map_err(|e| Unavailable::Failed(format!("{}: {e}", to.display()))),
        _ => Err(Unavailable::Missing(format!(
            "{} is not there and {url} could not be fetched",
            to.display()
        ))),
    }
}

/// The SHA-256 of a file, by a program of the JDK that is needed anyway.
fn digest(file: &Path) -> Result<String, Unavailable> {
    let source = dir().join("Sha256.java");
    let out = Command::new("java").arg(source).arg(file).output();
    match out {
        Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
        _ => Err(Unavailable::Failed(format!(
            "cannot hash {}",
            file.display()
        ))),
    }
}

fn build() -> Result<Kotlin, Unavailable> {
    let Some((home, script)) = compiler() else {
        return Err(Unavailable::Missing(
            "no Kotlin compiler: set VELD_KOTLINC or put `kotlinc` on PATH".into(),
        ));
    };
    if !succeeds("java") {
        return Err(Unavailable::Missing("`java` is not on PATH".into()));
    }
    let okhttp = jars()?;
    let work = dir().join(".work");
    std::fs::create_dir_all(&work).unwrap();
    // Only one process builds; the others wait, find the same sources and use the result.
    let lock = File::create(work.join("lock")).unwrap();
    lock.lock().unwrap();
    let fixtures = fixtures();
    let mut generated = BTreeMap::new();
    for fixture in &fixtures {
        for (path, bytes) in fixture.files().iter() {
            let text = String::from_utf8(bytes.to_vec()).unwrap();
            let old = generated.insert(path.to_string(), text);
            assert!(
                old.is_none() || path == "README.md",
                "{path} comes from two fixtures"
            );
        }
    }
    generated.retain(|path, _| path.ends_with(".kt"));
    let compile = Compiler { script, work };
    // `-Xjdk-release` hides what the JDK got after Java 8, which `-jvm-target` alone does not.
    let strict = [
        "-jvm-target=1.8",
        "-Xjdk-release=8",
        "-Xexplicit-api=strict",
    ];
    let gen_jar = compile.jar("generated", &okhttp, &strict, &generated);
    let mut classpath = vec![gen_jar];
    classpath.extend(okhttp);
    let tests = compile.jar("programs", &classpath, &[], &programs(&fixtures));
    classpath.push(tests);
    classpath.push(plain(&home.join("lib/kotlin-stdlib.jar")));
    let separator = if cfg!(windows) { ";" } else { ":" };
    Ok(Kotlin {
        classpath: classpath.join(separator),
    })
}

/// The test programs. Some run on two clients: the one they name and its OkHttp twin.
fn programs(fixtures: &[Fixture]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(dir()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "kt") {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&path)
                .unwrap()
                .replace("\r\n", "\n");
            out.insert(format!("programs/{name}"), text);
        }
    }
    for (name, from, to) in [
        ("RoundTrip.kt", "gen.ca", "gen.cb"),
        ("Transport.kt", "gen.probe", "gen.probeok"),
        ("Streams.kt", "gen.sse", "gen.ws"),
    ] {
        let twin = out[&format!("programs/{name}")].replace(from, to).replace(
            "package veldtest",
            "package veldtest.okhttp\n\nimport veldtest.*",
        );
        out.insert(format!("programs/okhttp/{name}"), twin);
    }
    for group in VECTORS {
        let base = format!("gen.v_{group}");
        let fixture = fixtures.iter().find(|f| f.base == base).unwrap();
        out.insert(format!("programs/{group}.kt"), vector_types(group, fixture));
    }
    out
}

/// A table of the models and unions of a vector fixture, for `Vectors.kt`.
fn vector_types(group: &str, fixture: &Fixture) -> String {
    let base = &fixture.base;
    let files = fixture.files();
    let mut rows = String::new();
    for d in &fixture.ir.decls {
        let codec = matches!(d.kind, DeclKind::Model(_) | DeclKind::Union(_));
        let file = format!("{}/t/{}.kt", base.replace('.', "/"), d.name);
        if codec && files.get(&file).is_some() {
            rows.push_str(&format!("    \"{0}\" to subject({base}.t.{0}),\n", d.name));
        }
    }
    format!(
        "package veldtest.v_{group}

import {base}.runtime.Json
import {base}.runtime.VeldType
import {base}.runtime.VeldValue
import veldtest.Subject

private fun <T : VeldValue> subject(type: VeldType<T>) = Subject(
    check = {{ text, request, flags ->
        val value = type.fromJson(text)
        val found = if (request) type.checkRequest(value, flags) else type.check(value, flags)
        found.map {{ veldtest.Found(it.rule, it.path, it.fields, it.message, it.error) }}
    }},
    draft = {{ text ->
        type.checkDraft(Json.parse(text) as Json.Obj)
            .map {{ veldtest.Found(it.rule, it.path, it.fields, it.message, it.error) }}
    }},
    derive = {{ text -> type.toJson(type.derive(type.fromJson(text))) }},
)

val subjects: Map<String, Subject> = mapOf(
{rows})
"
    )
}

struct Compiler {
    script: PathBuf,
    work: PathBuf,
}

impl Compiler {
    /// Compiles `sources` into `<name>.jar`, warnings as errors, unless the jar already comes from
    /// the same sources.
    fn jar(
        &self,
        name: &str,
        classpath: &[String],
        options: &[&str],
        sources: &BTreeMap<String, String>,
    ) -> String {
        let jar = self.work.join(format!("{name}.jar"));
        let stamp = self.work.join(format!("{name}.stamp"));
        let mut hasher = DefaultHasher::new();
        (&self.script, classpath, options, sources).hash(&mut hasher);
        if name == "programs" {
            std::fs::read(self.work.join("generated.stamp"))
                .unwrap()
                .hash(&mut hasher);
        }
        let key = format!("{:016x}", hasher.finish());
        if jar.is_file() && std::fs::read_to_string(&stamp).is_ok_and(|s| s == key) {
            return plain(&jar);
        }
        let _ = std::fs::remove_file(&stamp);
        let root = self.work.join(name);
        let _ = std::fs::remove_dir_all(&root);
        let separator = if cfg!(windows) { ";" } else { ":" };
        // An argument file: the script of Windows splits a class path at its semicolons.
        let mut args = vec![
            "-Werror".to_string(),
            format!("-d \"{}\"", plain(&jar)),
            format!("-classpath \"{}\"", classpath.join(separator)),
        ];
        args.extend(options.iter().map(|o| (*o).to_string()));
        for (path, text) in sources {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, text).unwrap();
            args.push(format!("\"{}\"", plain(&file)));
        }
        let list = self.work.join(format!("{name}.args"));
        std::fs::write(&list, args.join("\n")).unwrap();
        let mut cmd = Command::new(&self.script);
        cmd.arg("-J-Xmx1500m").arg(format!("@{}", plain(&list)));
        let out = run_limited(&mut cmd, COMPILE_LIMIT).unwrap_or_else(|e| panic!("kotlinc: {e}"));
        assert!(
            out.status.success(),
            "kotlinc failed for {name}:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        std::fs::write(&stamp, key).unwrap();
        plain(&jar)
    }
}
