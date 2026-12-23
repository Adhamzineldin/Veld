//! The JSON document of `--format json` (`spec/agent-cli.md`): everything a command reports is
//! collected here and printed once, when the command has ended.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use veld_compiler::{Diagnostic, FileId, SourceMap, Span};
use veld_ir::Origin;
use veld_project::config::Project;

/// The schema id of the document.
pub const SCHEMA: &str = "veld.cli/1";

#[derive(Debug, Default)]
struct State {
    diagnostics: Vec<Value>,
    messages: Vec<Value>,
    output: Vec<String>,
    result: Option<Value>,
}

/// What a command reported so far.
#[derive(Debug, Default)]
pub struct Report(Mutex<State>);

impl Report {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn diagnostic(&self, value: Value) {
        self.state().diagnostics.push(value);
    }

    pub fn message(&self, level: &str, text: &str) {
        let entry = json!({ "level": level, "text": text });
        self.state().messages.push(entry);
    }

    pub fn output(&self, text: &str) {
        let lines = text.lines().map(str::to_string);
        self.state().output.extend(lines);
    }

    pub fn result(&self, value: Value) {
        self.state().result = Some(value);
    }

    /// The document. A command that set no result but printed lines has them as `output`.
    pub fn document(&self, command: &str, exit_code: u8) -> Value {
        let mut state = self.state();
        let state = std::mem::take(&mut *state);
        let printed = || match state.output.is_empty() {
            true => Value::Null,
            false => json!({ "output": state.output }),
        };
        json!({
            "schema": SCHEMA,
            "command": command,
            "ok": exit_code == 0,
            "exit_code": exit_code,
            "diagnostics": state.diagnostics,
            "messages": state.messages,
            "result": state.result.clone().unwrap_or_else(printed),
        })
    }
}

/// Turns the paths of diagnostics (`<package>/<path in package>`) into paths of real files,
/// relative to the workspace root.
#[derive(Debug, Clone, Default)]
pub struct FileNames {
    root: PathBuf,
    packages: BTreeMap<String, PathBuf>,
}

impl FileNames {
    pub fn of(project: &Project) -> FileNames {
        FileNames {
            root: project.root.clone(),
            packages: project
                .packages
                .iter()
                .map(|p| (p.name.clone(), p.root.clone()))
                .collect(),
        }
    }

    /// The path of a file the compiler calls `<package>/<rel>`. A file that is not on disk (the
    /// prelude, a registry package) keeps the compiler's name.
    pub fn qualified(&self, name: &str) -> String {
        self.on_disk(name)
            .map_or_else(|| name.to_string(), |p| self.path(&p))
    }

    fn on_disk(&self, name: &str) -> Option<PathBuf> {
        self.packages.iter().find_map(|(package, root)| {
            let rel = name.strip_prefix(package.as_str())?.strip_prefix('/')?;
            Some(root.join(rel))
        })
    }

    /// `path` relative to the workspace root when it is inside it, with `/` separators.
    pub fn path(&self, path: &Path) -> String {
        let shown = path.strip_prefix(&self.root).unwrap_or(path);
        let text = shown.display().to_string().replace('\\', "/");
        text.trim_start_matches("//?/").to_string()
    }
}

/// A finding that knows a line and a column but no source span: lint, examples, `--prove`.
#[derive(Debug, Clone, Default)]
pub struct Finding {
    pub code: String,
    /// `error` or `warning`.
    pub severity: &'static str,
    pub message: String,
    /// `<package>/<path in package>`; empty when the finding is about the whole workspace.
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub notes: Vec<String>,
    /// The file on disk, for a file that is not a contract; `file` is then how it is shown.
    pub path: Option<PathBuf>,
}

impl Finding {
    pub fn at(mut self, file: String, origin: &Origin) -> Finding {
        self.file = file;
        self.line = origin.line;
        self.col = origin.col;
        self
    }

    /// The text of a compiler diagnostic without a source snippet.
    pub fn render(&self) -> String {
        let mut out = format!("{}[{}]: {}\n", self.severity, self.code, self.message);
        if !self.file.is_empty() {
            out.push_str(&format!(" --> {}:{}:{}\n", self.file, self.line, self.col));
        }
        for n in &self.notes {
            out.push_str(&format!("  = note: {n}\n"));
        }
        out
    }

    pub fn json(&self, names: &FileNames) -> Value {
        let known = !self.file.is_empty();
        let on_disk = self.path.clone().or_else(|| names.on_disk(&self.file));
        let text = on_disk.and_then(|p| std::fs::read_to_string(p).ok());
        let at = json!({
            "line": self.line,
            "column": self.col,
            "offset": text.and_then(|t| offset_of(&t, self.line, self.col)),
        });
        json!({
            "code": self.code,
            "severity": self.severity,
            "message": self.message,
            "file": known.then(|| match &self.path {
                Some(path) => names.path(path),
                None => names.qualified(&self.file),
            }),
            "range": known.then(|| json!({ "start": at, "end": at })),
            "labels": [],
            "notes": self.notes,
            "help": null,
            "fixes": [],
        })
    }
}

/// The byte offset of a 1-based line and column (in characters).
fn offset_of(text: &str, line: u32, col: u32) -> Option<usize> {
    let mut start = 0;
    for _ in 1..line {
        start += text.get(start..)?.find('\n')? + 1;
    }
    let column = usize::try_from(col.saturating_sub(1)).ok()?;
    let rest = text.get(start..)?;
    let within = rest
        .char_indices()
        .nth(column)
        .map_or(rest.len(), |(i, _)| i);
    Some(start + within)
}

/// A compiler diagnostic with its fix-its.
pub fn diagnostic_json(names: &FileNames, sources: &SourceMap, d: &Diagnostic) -> Value {
    let place = Place { names, sources };
    let labels: Vec<Value> = d
        .labels
        .iter()
        .map(|(span, text)| {
            json!({ "file": place.file(span.file), "range": place.range(*span), "message": text })
        })
        .collect();
    json!({
        "code": d.code,
        "severity": d.severity.as_str(),
        "message": d.message,
        "file": place.file(d.primary.file),
        "range": place.range(d.primary),
        "labels": labels,
        "notes": d.notes,
        "help": d.help,
        "fixes": place.fixes(d),
    })
}

struct Place<'a> {
    names: &'a FileNames,
    sources: &'a SourceMap,
}

impl Place<'_> {
    fn file(&self, file: FileId) -> Option<String> {
        self.sources.path(file).map(|p| self.names.qualified(p))
    }

    fn range(&self, span: Span) -> Option<Value> {
        let position = |offset: u32| {
            let (line, column) = self.sources.line_col(span.file, offset)?;
            Some(json!({ "line": line, "column": column, "offset": offset }))
        };
        Some(json!({ "start": position(span.start)?, "end": position(span.end)? }))
    }

    fn fixes(&self, d: &Diagnostic) -> Vec<Value> {
        let edit = |e: &veld_compiler::fixes::Edit| {
            json!({
                "file": self.file(e.span.file),
                "range": self.range(e.span),
                "old_text": e.old_text,
                "new_text": e.new_text,
            })
        };
        self.sources
            .fixes(d)
            .iter()
            .map(|f| {
                json!({
                    "title": f.title,
                    "applicability": f.applicability.as_str(),
                    "edits": f.edits.iter().map(edit).collect::<Vec<_>>(),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_document_has_every_member_and_printed_lines_as_a_fallback_result() {
        let r = Report::default();
        r.message("warning", "careful");
        r.output("one\ntwo");
        let doc = r.document("fmt", 1);
        assert_eq!(doc["schema"], SCHEMA);
        assert_eq!(doc["ok"], false);
        assert_eq!(doc["exit_code"], 1);
        assert_eq!(doc["diagnostics"], json!([]));
        assert_eq!(doc["messages"][0]["text"], "careful");
        assert_eq!(doc["result"], json!({ "output": ["one", "two"] }));
        r.output("ignored");
        r.result(json!({ "n": 1 }));
        assert_eq!(r.document("fmt", 0)["result"], json!({ "n": 1 }));
        assert_eq!(r.document("fmt", 0)["result"], Value::Null);
    }

    #[test]
    fn offsets_count_bytes_and_columns_count_characters() {
        assert_eq!(offset_of("ab\ncé x\n", 1, 1), Some(0));
        assert_eq!(offset_of("ab\ncé x\n", 2, 4), Some(7));
        assert_eq!(offset_of("ab", 3, 1), None);
    }

    #[test]
    fn a_finding_renders_like_a_diagnostic() {
        let f = Finding {
            code: "L001".into(),
            severity: "warning",
            message: "unused".into(),
            file: "app/a.veld".into(),
            line: 2,
            col: 3,
            notes: vec!["x (lint rule `y`)".into()],
            path: None,
        };
        assert_eq!(
            f.render(),
            "warning[L001]: unused\n --> app/a.veld:2:3\n  = note: x (lint rule `y`)\n"
        );
    }
}
