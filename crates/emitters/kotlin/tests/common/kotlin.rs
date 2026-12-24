//! The Kotlin toolchain: finds the compiler and OkHttp, compiles every fixture and the test
//! programs of `tests/toolchain/kotlin` once, and runs the programs.
//!
//! The compiler is `VELD_KOTLINC` (the script, or the folder that holds `bin/kotlinc`), else the one
//! on PATH. `VELD_KOTLIN_JAVA` runs the programs on another JVM and `VELD_OKHTTP=4` takes the oldest
//! OkHttp: together with an old compiler they test the lowest versions the README promises. The
//! result stays in `tests/toolchain/kotlin/.work` and is used again while the sources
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

use super::android::Android;
use super::fixtures::{Fixture, VECTORS, fixtures};
use super::repo_root;

const COMPILE_LIMIT: Duration = Duration::from_secs(1200);
/// Between the entries of a class path.
const SEPARATOR: &str = if cfg!(windows) { ";" } else { ":" };
const RUN_LIMIT: Duration = Duration::from_secs(180);

/// A file of Maven Central: path, name and SHA-256.
type Jar = (&'static str, &'static str, &'static str);

/// The newest OkHttp the client is tested with.
const OKHTTP_5: [Jar; 2] = [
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

/// The oldest, for `VELD_OKHTTP=4`.
const OKHTTP_4: [Jar; 2] = [
    (
        "com/squareup/okhttp3/okhttp/4.12.0",
        "okhttp-4.12.0.jar",
        "b1050081b14bb7a3a7e55a4d3ef01b5dcfabc453b4573a4fc019767191d5f4e0",
    ),
    (
        "com/squareup/okio/okio-jvm/3.6.0",
        "okio-jvm-3.6.0.jar",
        "67543f0736fc422ae927ed0e504b98bc5e269fda0d3500579337cb713da28412",
    ),
];

/// What the example of the README that cancels a call needs.
const COROUTINES: [Jar; 1] = [(
    "org/jetbrains/kotlinx/kotlinx-coroutines-core-jvm/1.8.1",
    "kotlinx-coroutines-core-jvm-1.8.1.jar",
    "f3d4f5de1c391bbcc20f3b3435ccbac013521e76b6902d7d59635ec15c1f797e",
)];

/// What `ApiLevel.java` needs: the API of Android 8.0 (level 26), and what compares with it.
const ANDROID: [Jar; 3] = [
    (
        "net/sf/androidscents/signature/android-api-level-26/8.0.0_r2",
        "android-api-level-26-8.0.0_r2.signature",
        "0a66815b03fc99ab4e3deaaf470deeb3799070e373358db166e91d16be5ddd36",
    ),
    (
        "org/codehaus/mojo/animal-sniffer/1.24",
        "animal-sniffer-1.24.jar",
        "65d028de87134f0955e3a964fe438fc3e99e77b237a77e5e165869a8ff59db5f",
    ),
    (
        "org/ow2/asm/asm/9.7",
        "asm-9.7.jar",
        "adf46d5e34940bdf148ecdd26a9ee8eea94496a72034ff7141066b3eea5c4e9d",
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
    /// The generated code, then the libraries it uses.
    libraries: Vec<String>,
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
    /// Runs the `main` of a test program and returns what it printed; it must succeed. The JVM is
    /// `VELD_KOTLIN_JAVA`, else the one on PATH; with `VELD_ANDROID` it is that device.
    pub fn run(&self, class: &str, args: &[&str]) -> String {
        let jars: Vec<&str> = self.classpath.split(SEPARATOR).collect();
        if let Some(device) = Android::with(&jars) {
            return device.run(class, args);
        }
        let java = std::env::var("VELD_KOTLIN_JAVA").unwrap_or_else(|_| "java".into());
        Self::java(&java, &self.classpath, class, args)
    }

    /// The same for a Java source file, which takes the JDK on PATH.
    pub fn run_source(&self, file: &str, args: &[&str]) -> String {
        let source = plain(&dir().join(file));
        Self::java("java", &self.classpath, &source, args)
    }

    /// The classes, methods and fields the generated code uses and Android 8.0 does not have.
    pub fn missing_on_android(&self) -> Result<String, Unavailable> {
        let tools = jars(&ANDROID)?;
        let mut args = vec![tools[0].as_str()];
        args.extend(self.libraries.iter().map(String::as_str));
        let source = plain(&dir().join("ApiLevel.java"));
        let classpath = tools[1..].join(SEPARATOR);
        Ok(Self::java("java", &classpath, &source, &args))
    }

    fn java(program: &str, classpath: &str, class: &str, args: &[&str]) -> String {
        let mut cmd = Command::new(program);
        cmd.args([
            "-Xmx256m",
            "-Dfile.encoding=UTF-8",
            "-Dstdout.encoding=UTF-8",
        ])
        .args(["-cp", classpath, class])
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

/// Files of Maven Central, fetched once into `.jars` and checked by hash every time.
fn jars(wanted: &[Jar]) -> Result<Vec<String>, Unavailable> {
    let cache = dir().join(".jars");
    std::fs::create_dir_all(&cache).unwrap();
    wanted
        .iter()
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
        .args(["-fsSL", "--max-time", "120"])
        .args(["--retry", "4", "--retry-all-errors", "-o"])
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
    let oldest = std::env::var("VELD_OKHTTP").as_deref() == Ok("4");
    let okhttp = jars(if oldest { &OKHTTP_4 } else { &OKHTTP_5 })?;
    let mut work = dir().join(".work");
    if oldest {
        work.push("okhttp4");
    }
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
    // The fixtures share nothing, so two compilers with half of them each are done sooner, and
    // neither needs much memory.
    let halves = halves(generated);
    let gen_jars: Vec<String> = std::thread::scope(|s| {
        let jobs: Vec<_> = ["generated_a", "generated_b"]
            .into_iter()
            .zip(&halves)
            .map(|(name, half)| s.spawn(|| compile.jar(name, &okhttp, &strict, half, &[])))
            .collect();
        jobs.into_iter()
            .map(|j| j.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    });
    let coroutines = jars(&COROUTINES)?;
    let mut classpath = gen_jars;
    classpath.extend(okhttp);
    let with_coroutines = [classpath.clone(), coroutines.clone()].concat();
    let tests = compile.jar(
        "programs",
        &with_coroutines,
        &[],
        &programs(&fixtures),
        &["generated_a", "generated_b"],
    );
    classpath.push(plain(&home.join("lib/kotlin-stdlib.jar")));
    let libraries = classpath.clone();
    classpath.extend(coroutines);
    classpath.push(tests);
    Ok(Kotlin {
        classpath: classpath.join(SEPARATOR),
        libraries,
    })
}

/// The files by fixture (`gen/<fixture>/...`), in two halves of about the same size.
fn halves(files: BTreeMap<String, String>) -> [BTreeMap<String, String>; 2] {
    let mut fixtures: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (path, text) in files {
        let fixture = path.split('/').nth(1).unwrap_or_default().to_string();
        fixtures.entry(fixture).or_default().insert(path, text);
    }
    let size = |half: &BTreeMap<String, String>| half.values().map(String::len).sum::<usize>();
    let mut out = [BTreeMap::new(), BTreeMap::new()];
    for files in fixtures.into_values() {
        let smaller = usize::from(size(&out[0]) > size(&out[1]));
        out[smaller].extend(files);
    }
    out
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
    for fixture in fixtures {
        let files = fixture.files();
        let readme = String::from_utf8_lossy(files.get("README.md").unwrap()).into_owned();
        let name = fixture.base.trim_start_matches("gen.");
        for (i, code) in examples(&readme).enumerate() {
            let package = format!("package readme.{name}.example{i}");
            let text = format!("@file:Suppress(\"DEPRECATION\")\n\n{package}\n\n{code}");
            out.insert(format!("readme/{name}_{i}.kt"), text);
        }
    }
    for group in VECTORS {
        let base = format!("gen.v_{group}");
        let fixture = fixtures.iter().find(|f| f.base == base).unwrap();
        out.insert(format!("programs/{group}.kt"), vector_types(group, fixture));
    }
    out
}

/// The Kotlin files of a README: its examples that say what they import.
fn examples(readme: &str) -> impl Iterator<Item = &str> {
    let blocks = readme.split("```kotlin\n").skip(1);
    blocks
        .filter_map(|b| b.split("```").next())
        .filter(|code| code.starts_with("import "))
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
    /// the same sources and `needed`, the jars before it, are the same.
    fn jar(
        &self,
        name: &str,
        classpath: &[String],
        options: &[&str],
        sources: &BTreeMap<String, String>,
        needed: &[&str],
    ) -> String {
        let jar = self.work.join(format!("{name}.jar"));
        let stamp = self.work.join(format!("{name}.stamp"));
        let mut hasher = DefaultHasher::new();
        (&self.script, classpath, options, sources).hash(&mut hasher);
        for before in needed {
            let stamp = self.work.join(format!("{before}.stamp"));
            std::fs::read(stamp).unwrap().hash(&mut hasher);
        }
        let key = format!("{:016x}", hasher.finish());
        if jar.is_file() && std::fs::read_to_string(&stamp).is_ok_and(|s| s == key) {
            return plain(&jar);
        }
        let _ = std::fs::remove_file(&stamp);
        let root = self.work.join(name);
        let _ = std::fs::remove_dir_all(&root);
        // An argument file: the script of Windows splits a class path at its semicolons.
        let mut args = vec![
            "-Werror".to_string(),
            format!("-d \"{}\"", plain(&jar)),
            format!("-classpath \"{}\"", classpath.join(SEPARATOR)),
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
