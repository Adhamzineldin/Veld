//! `javac`, through the application's own build when it has one: Maven, Gradle, or the bare
//! compiler for an application without a build file.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::{CompileError, Compiled, Missing, Unavailable, run_tool};
use crate::app::{App, SourceFile, mentions};
use crate::commands::tools::find_on_path;

pub(super) fn compile(app: &App<'_>, sources: &[SourceFile]) -> Result<Compiled, Unavailable> {
    // Messages are read below, so they must be English whatever the machine speaks.
    const ENGLISH: (&str, &str) = ("JAVA_TOOL_OPTIONS", "-Duser.language=en");
    // The scratch directory of a plain `javac` lives until its output was read.
    let scratch = tempfile::tempdir()
        .map_err(|e| Unavailable(format!("cannot create a temporary directory: {e}")))?;
    let (mut command, tool) = command(app, scratch.path())?;
    command.env(ENGLISH.0, ENGLISH.1).current_dir(&app.dir);
    let (stdout, stderr) = run_tool(&mut command, tool)?;
    let mut errors = parse(&format!("{stdout}\n{stderr}"));
    for e in &mut errors {
        e.file = e.file.take().map(|f| below(&app.dir, f));
        e.missing = missing(app, e, sources);
    }
    // A build that fails without one compiler error (a dependency it cannot fetch) checked nothing.
    if errors.is_empty()
        && let Some(line) = failure(&format!("{stdout}\n{stderr}"))
    {
        return Err(Unavailable(format!("{tool} failed: {line}")));
    }
    Ok(Compiled {
        tool: tool.to_string(),
        errors,
        unseen: Vec::new(),
    })
}

fn command(app: &App<'_>, scratch: &Path) -> Result<(Command, &'static str), Unavailable> {
    let has = |name: &str| app.dir.join(name).is_file();
    let windows = cfg!(windows);
    if has("pom.xml") {
        let mut c = Command::new(tool(app, if windows { "mvnw.cmd" } else { "mvnw" }, "mvn")?);
        c.args(["-q", "-B", "compile"]);
        return Ok((c, "mvn compile"));
    }
    if has("build.gradle.kts") || has("build.gradle") {
        let wrapper = if windows { "gradlew.bat" } else { "gradlew" };
        let mut c = Command::new(tool(app, wrapper, "gradle")?);
        c.args(["-q", "--console=plain", "compileJava"]);
        return Ok((c, "gradle compileJava"));
    }
    let mut c = Command::new(tool(app, "", "javac")?);
    let list = scratch.join("sources.txt");
    let files = java_files(app);
    std::fs::write(&list, argument_file(&files))
        .map_err(|e| Unavailable(format!("cannot write `{}`: {e}", list.display())))?;
    c.args([
        "-proc:none",
        "-encoding",
        "UTF-8",
        "-Xmaxerrs",
        "1000",
        "-d",
    ])
    .arg(scratch.join("classes"))
    .arg(format!("@{}", list.display()));
    Ok((c, "javac"))
}

/// The wrapper of the project, or the program on PATH.
fn tool(app: &App<'_>, wrapper: &str, program: &str) -> Result<PathBuf, Unavailable> {
    let local = app.dir.join(wrapper);
    if !wrapper.is_empty() && local.is_file() {
        return Ok(local);
    }
    find_on_path(program).ok_or_else(|| Unavailable(format!("`{program}` is not on PATH")))
}

/// The application's sources and the generated ones.
fn java_files(app: &App<'_>) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = app.sources().into_iter().map(|s| s.path).collect();
    files.extend(app.generated_java());
    files.sort();
    files.dedup();
    files
}

/// The argument file of `javac`: one quoted path per line, with `/`.
fn argument_file(files: &[PathBuf]) -> String {
    files
        .iter()
        .map(|f| format!("\"{}\"\n", f.display().to_string().replace('\\', "/")))
        .collect()
}

/// `File.java:12: error: message` (javac; Gradle repeats it, indented, in its summary) and
/// `[ERROR] File.java:[12,8] message` (Maven, which prints each error twice).
fn parse(text: &str) -> Vec<CompileError> {
    let mut out: Vec<CompileError> = Vec::new();
    for line in text.lines() {
        if let Some(e) = maven_line(line).or_else(|| javac_line(line))
            && !out.contains(&e)
        {
            out.push(e);
        }
    }
    out
}

fn javac_line(line: &str) -> Option<CompileError> {
    let (at, message) = line.trim_start().split_once(": error: ")?;
    let (file, number) = at.rsplit_once(':')?;
    error(file, number, "1", message)
}

fn maven_line(line: &str) -> Option<CompileError> {
    let rest = line.strip_prefix("[ERROR] ")?;
    let (file, rest) = rest.split_once(":[")?;
    let (position, message) = rest.split_once("] ")?;
    let (number, col) = position.split_once(',')?;
    // Maven writes `/C:/work/App.java` on Windows.
    let file = match file.as_bytes() {
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => file.trim_start_matches('/'),
        _ => file,
    };
    error(file, number, col, message)
}

fn error(file: &str, line: &str, col: &str, message: &str) -> Option<CompileError> {
    if !file.ends_with(".java") {
        return None;
    }
    Some(CompileError {
        file: Some(
            file.split(['/', '\\'])
                .collect::<Vec<_>>()
                .join(std::path::MAIN_SEPARATOR_STR)
                .into(),
        ),
        line: line.parse().ok()?,
        col: col.parse().ok()?,
        message: message.trim().to_string(),
        ..CompileError::default()
    })
}

/// `file` as a path below `dir`. A build tool follows links and writes out short Windows names
/// (`C:\Users\RUNNER~1`), so the same file can start in another way than the application does.
fn below(dir: &Path, file: PathBuf) -> PathBuf {
    if file.starts_with(dir) {
        return file;
    }
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    let (Some(real_dir), Some(real_file)) = (real(dir), real(&dir.join(&file))) else {
        return file;
    };
    match real_file.strip_prefix(&real_dir) {
        Ok(rest) => dir.join(rest),
        Err(_) => file,
    }
}

/// The first line that says why a build stopped.
fn failure(text: &str) -> Option<String> {
    let lines = text.lines().map(str::trim);
    let mut told = lines.filter(|l| {
        l.starts_with("[ERROR]") || l.starts_with("error:") || l.starts_with("* What went wrong")
    });
    told.next()
        .map(|l| l.trim_start_matches("[ERROR]").trim().to_string())
}

/// `X is not abstract and does not override abstract method f(A,B) in BookingsService`: `javac`
/// names the first method only. The others are the members that the class never names; a class that
/// extends another may inherit them, so there only the first one is reported.
fn missing(app: &App<'_>, e: &CompileError, sources: &[SourceFile]) -> Option<Missing> {
    let (_, rest) = e.message.split_once("does not override abstract method ")?;
    let (method, type_name) = rest.rsplit_once(" in ")?;
    let first = method.split('(').next().unwrap_or(method).to_string();
    let type_name = type_name
        .rsplit('.')
        .next()
        .unwrap_or(type_name)
        .to_string();
    let part = app
        .handlers
        .parts
        .iter()
        .find(|p| p.type_name == type_name)?;
    let mut members = vec![first.clone()];
    let source = sources.iter().find(|s| Some(&s.path) == e.file.as_ref());
    if let Some(source) = source.filter(|s| !s.mentions("extends")) {
        let others = part.members.iter().map(|m| m.code.clone());
        members.extend(others.filter(|m| *m != first && !mentions(&source.text, m)));
    }
    Some(Missing {
        type_name,
        members,
        more: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_spellings_of_an_error_are_read_once() {
        let text = "Picked up JAVA_TOOL_OPTIONS: -Duser.language=en
src/main/java/a/B.java:7: error: B is not abstract and does not override abstract method f(R,C) in S
public class B implements S {
       ^
  src/main/java/a/B.java:7: error: B is not abstract and does not override abstract method f(R,C) in S
[ERROR] /C:/w/a/B.java:[7,8] a.B is not abstract and does not override abstract method f(R,C) in g.S
[ERROR] /C:/w/a/B.java:[7,8] a.B is not abstract and does not override abstract method f(R,C) in g.S
2 errors
";
        let errors = parse(text);
        assert_eq!(errors.len(), 2);
        assert_eq!((errors[0].line, errors[1].col), (7, 8));
        let shown = errors[1]
            .file
            .as_ref()
            .map(|f| f.display().to_string().replace('\\', "/"));
        assert_eq!(shown.as_deref(), Some("C:/w/a/B.java"));
    }

    #[test]
    fn a_build_that_never_compiled_says_why() {
        let text = "[ERROR] Failed to execute goal: Could not resolve dependencies\n[ERROR] more\n";
        assert!(parse(text).is_empty());
        assert_eq!(
            failure(text).as_deref(),
            Some("Failed to execute goal: Could not resolve dependencies")
        );
    }
}
