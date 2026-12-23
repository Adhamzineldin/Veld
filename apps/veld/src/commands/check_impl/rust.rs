//! `cargo check` over the application's own manifest.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use super::{CompileError, Compiled, Missing, Unavailable, run_tool};
use crate::app::{App, SourceFile, mentions, uses};
use crate::commands::tools::find_on_path;

pub(super) fn compile(app: &App<'_>, sources: &[SourceFile]) -> Result<Compiled, Unavailable> {
    let manifest = app.dir.join("Cargo.toml");
    if !manifest.is_file() {
        return Err(Unavailable(format!(
            "no Cargo.toml in `{}`",
            app.dir.display()
        )));
    }
    let cargo = find_on_path("cargo").ok_or(Unavailable("`cargo` is not on PATH".into()))?;
    let mut command = Command::new(cargo);
    command
        .args([
            "check",
            "--quiet",
            "--message-format=json",
            "--manifest-path",
        ])
        .arg(&manifest)
        .current_dir(&app.dir);
    let (stdout, stderr) = run_tool(&mut command, "cargo")?;
    let names: Vec<&str> = app
        .handlers
        .parts
        .iter()
        .map(|p| p.type_name.as_str())
        .collect();
    let errors = parse(&stdout, &app.dir, &names);
    // Without one compiler error, an `error:` on stderr is cargo's own: it compiled nothing.
    let own = stderr.lines().find(|l| l.starts_with("error"));
    if let (true, Some(line)) = (errors.is_empty(), own) {
        return Err(Unavailable(format!("cargo failed: {line}")));
    }
    Ok(Compiled {
        tool: "cargo check".into(),
        errors,
        unseen: unseen(app, sources),
    })
}

/// The files that implement something and that no `mod` line names, so the crate lacks them.
fn unseen(app: &App<'_>, sources: &[SourceFile]) -> Vec<PathBuf> {
    let src = app.dir.join("src");
    let mut out: Vec<PathBuf> = app
        .handlers
        .parts
        .iter()
        .flat_map(|p| uses(sources, p))
        .filter(|s| s.path.parent() == Some(&src))
        .filter(|s| {
            let stem = s
                .path
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            let root = matches!(stem, "main" | "lib");
            let named = |t: &str| {
                ["mod ", "mod r#"]
                    .iter()
                    .any(|m| mentions(t, &format!("{m}{stem}")))
            };
            !root && !sources.iter().any(|f| named(&f.text))
        })
        .map(|s| s.path.clone())
        .collect();
    out.sort();
    out.dedup();
    out
}

fn parse(stdout: &str, dir: &Path, types: &[&str]) -> Vec<CompileError> {
    let mut out: Vec<CompileError> = Vec::new();
    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let message = &v["message"];
        if v["reason"] != "compiler-message" || message["level"] != "error" {
            continue;
        }
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let mut error = CompileError {
            code: text(&message["code"]["code"]),
            message: text(&message["message"]),
            ..CompileError::default()
        };
        let spans = message["spans"].as_array().map_or(&[][..], Vec::as_slice);
        let Some(span) = spans.iter().find(|s| s["is_primary"] == true) else {
            // `aborting due to 2 previous errors` has no place and says nothing new.
            continue;
        };
        let number = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
        // Cargo gives paths relative to the root of the Cargo workspace, which is `dir` or above.
        let file = text(&span["file_name"]).replace('\\', "/");
        let root = dir
            .ancestors()
            .find(|d| crate::app::join(d, &file).is_file());
        error.file = Some(crate::app::join(root.unwrap_or(dir), &file));
        error.line = number(&span["line_start"]);
        error.col = number(&span["column_start"]);
        if error.code == "E0046" {
            let shown = text(&span["text"][0]["text"]);
            error.missing = missing(&error.message, &shown, types);
        }
        if !out.contains(&error) {
            out.push(error);
        }
    }
    out
}

/// `not all trait items implemented, missing: `a`, `b`` at the line `impl BookingsService for X`.
fn missing(message: &str, line: &str, types: &[&str]) -> Option<Missing> {
    let (_, names) = message.split_once("missing: ")?;
    let type_name = types.iter().find(|t| mentions(line, t))?;
    Some(Missing {
        type_name: (*type_name).to_string(),
        members: names
            .split(", ")
            .map(|n| n.trim_matches('`').to_string())
            .collect(),
        more: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn missing_trait_items_name_the_trait() {
        let line = json!({"reason": "compiler-message", "message": {
            "level": "error", "code": {"code": "E0046"},
            "message": "not all trait items implemented, missing: `lookup`, `list`",
            "spans": [{"is_primary": true, "file_name": "src/main.rs", "line_start": 5, "column_start": 1,
                       "text": [{"text": "impl CatalogService for Shelf {}"}]}]}});
        let done = json!({"reason": "compiler-message", "message": {
            "level": "error", "code": null, "message": "aborting due to 1 previous error", "spans": []}});
        let errors = parse(
            &format!("{line}\n{done}\n"),
            Path::new("app"),
            &["CatalogService"],
        );
        assert_eq!(errors.len(), 1);
        let missing = errors[0].missing.as_ref().unwrap();
        assert_eq!(missing.type_name, "CatalogService");
        assert_eq!(missing.members, ["lookup", "list"]);
    }
}
