//! `veld check --impl`: whether the application implements what the contract asks for. The
//! compiler of the target judges the types; this module says what it found in the words of the
//! contract (`spec/agent-cli.md` section 5).

mod java;
mod rust;
mod typescript;

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::{Value, json};
use veld_codegen::handlers::{Handlers, Part, PartKind, stub_message};
use veld_ir::{Ir, Origin};
use veld_project::config::{Project, TargetSpec};
use veld_project::output;

use crate::app::{App, Language, SourceFile, uses};
use crate::error::user;
use crate::pipeline;
use crate::ui::{FileNames, Finding, Ui};

/// One error of a compiler.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CompileError {
    file: Option<PathBuf>,
    line: u32,
    col: u32,
    /// The compiler's own code (`TS2322`), empty when it has none.
    code: String,
    message: String,
    /// The members of a generated interface that are missing, when that is the error.
    missing: Option<Missing>,
}

/// Members of a generated interface that the code does not have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Missing {
    type_name: String,
    members: Vec<String>,
    /// How many more there are that the compiler did not name.
    more: usize,
}

/// What a compiler said.
struct Compiled {
    tool: String,
    errors: Vec<CompileError>,
    /// The files it did not look at, although they implement something.
    unseen: Vec<PathBuf>,
}

/// Why nothing was compiled.
struct Unavailable(String);

/// Checks every server target, or the one called `only`. Returns the number of problems.
pub fn check(ui: &Ui, project: &Project, ir: &Ir, only: &str) -> Result<(usize, Value)> {
    let targets: Vec<&TargetSpec> = project
        .targets
        .iter()
        .filter(|t| only.is_empty() || t.name == only)
        .collect();
    if targets.is_empty() && !only.is_empty() {
        return Err(user(format!("no target named `{only}`")));
    }
    let mut problems = 0;
    let mut results = Vec::new();
    for target in targets {
        let Some(app) = App::of(project, ir, target)? else {
            continue;
        };
        let mut run = Run {
            ui,
            project,
            ir,
            names: FileNames::of(project),
            sources: app.sources(),
            app,
            problems: 0,
        };
        results.push(run.check()?);
        problems += run.problems;
    }
    if results.is_empty() {
        ui.info("no server target to check: only servers have handlers to implement");
    }
    Ok((problems, json!({ "targets": results })))
}

struct Run<'a> {
    ui: &'a Ui,
    project: &'a Project,
    ir: &'a Ir,
    names: FileNames,
    sources: Vec<SourceFile>,
    app: App<'a>,
    problems: usize,
}

impl Run<'_> {
    fn check(&mut self) -> Result<Value> {
        if self.is_stale()? {
            self.message("its generated code is out of date: run `veld generate` first");
            return Ok(self.result("stale", ""));
        }
        let handlers = self.app.handlers.clone();
        for member in unwritten(&handlers, &self.sources) {
            self.missing(member.part, member.name, &member.why, member.at);
        }
        let compiled = match self.app.language {
            Language::TypeScript => typescript::compile(&self.app, &self.sources),
            Language::Java => java::compile(&self.app, &self.sources),
            Language::Rust => rust::compile(&self.app, &self.sources),
        };
        let compiled = match compiled {
            Ok(c) => c,
            Err(Unavailable(why)) => {
                self.message(&format!("the application was not compiled: {why}"));
                return Ok(self.result("not-compiled", ""));
            }
        };
        for path in &compiled.unseen {
            let file = self.names.path(path);
            self.message(&format!("{} does not compile `{file}`", compiled.tool));
        }
        for e in &compiled.errors {
            self.compile_error(&handlers, &compiled.tool, e);
        }
        if self.problems == 0 {
            let members: usize = handlers.parts.iter().map(|p| p.members.len()).sum();
            self.ui.ok(&format!(
                "{}: {} implemented ({})",
                self.app.target.name,
                pipeline::plural(members, "member"),
                compiled.tool
            ));
        }
        let status = if self.problems == 0 { "ok" } else { "failed" };
        Ok(self.result(status, &compiled.tool))
    }

    fn result(&self, status: &str, tool: &str) -> Value {
        json!({
            "target": self.app.target.name,
            "status": status,
            "tool": Some(tool).filter(|t| !t.is_empty()),
            "problems": self.problems,
        })
    }

    fn message(&mut self, text: &str) {
        self.problems += 1;
        self.ui
            .error(&format!("target `{}`: {text}", self.app.target.name));
    }

    fn is_stale(&self) -> Result<bool> {
        let target = self.app.target;
        let job =
            pipeline::build_job(self.project, self.ir, target).map_err(|e| user(e.join("\n")))?;
        let files = pipeline::run_job(self.ir, &job).map_err(|e| user(e.join("\n")))?;
        let plan = output::check(&target.out, &files)
            .map_err(|e| user(format!("target `{}`: {e}", target.name)))?;
        Ok(plan.is_stale())
    }

    /// `E1401` or `E1402` for one member of an interface.
    fn missing(&mut self, part: &Part, member: &str, why: &str, at: Option<(PathBuf, u32, u32)>) {
        let (code, what) = match part.kind {
            PartKind::Operations => (
                "E1401",
                format!("operation `{member}` of `{}` has no handler", part.service),
            ),
            PartKind::Events => (
                "E1401",
                format!(
                    "event handler `{member}` of `{}` is not implemented",
                    part.service
                ),
            ),
            PartKind::Facts => (
                "E1402",
                format!("fact `{member}` of `{}` has no loader", part.service),
            ),
        };
        let mut notes = Vec::new();
        if let Some(place) = self.declared(part, member) {
            notes.push(format!("declared at {place}"));
        }
        notes.push(format!("the generated interface is `{}`", part.type_name));
        self.report(code, format!("{what}: {why}"), at, notes);
    }

    /// Where the contract declares a member: `contracts/bookings.veld:41`.
    fn declared(&self, part: &Part, member: &str) -> Option<String> {
        let svc = self.ir.services.iter().find(|s| s.name == part.service)?;
        let endpoint = || svc.endpoints.iter().find(|e| e.name == member);
        let on_line = || svc.subscriptions.iter().flat_map(|s| &s.handlers);
        let origin: &Origin = match part.kind {
            PartKind::Operations => &endpoint()?.origin,
            PartKind::Events => &on_line().find(|h| h.name == member)?.origin,
            PartKind::Facts => {
                let mut facts = svc.endpoints.iter().flat_map(|e| &e.rules.facts);
                &facts.find(|f| f.name == member)?.origin
            }
        };
        let package = &self.ir.package(svc.package).name;
        let file = self.names.qualified(&format!("{package}/{}", origin.file));
        Some(format!("{file}:{}", origin.line))
    }

    fn compile_error(&mut self, handlers: &Handlers, tool: &str, e: &CompileError) {
        let at = e.file.clone().map(|f| (f, e.line, e.col));
        let known = e.missing.as_ref().and_then(|m| {
            let part = handlers.parts.iter().find(|p| p.type_name == m.type_name)?;
            Some((part, m))
        });
        let Some((part, missing)) = known else {
            let code = Some(e.code.as_str()).filter(|c| !c.is_empty());
            let code = code.map_or(String::new(), |c| format!(" {c}"));
            let mut notes = Vec::new();
            if e.file.as_deref().is_some_and(|f| self.app.is_generated(f)) {
                notes.push("the file is generated: change the contract, not the file".to_string());
            }
            self.report("E1403", format!("{tool}{code}: {}", e.message), at, notes);
            return;
        };
        for code in &missing.members {
            let found = part.members.iter().find(|m| same_name(&m.code, code));
            let member = found.map_or(code.as_str(), |m| &m.contract);
            self.missing(
                part,
                member,
                "the implementation does not have it",
                at.clone(),
            );
        }
        if missing.more > 0 {
            let more = pipeline::plural(missing.more, "more member");
            let text = format!(
                "{tool} reports {more} of `{}` that it does not name",
                part.type_name
            );
            self.report(
                "E1403",
                text,
                at,
                vec!["fix the ones above and check again".into()],
            );
        }
    }

    fn report(
        &mut self,
        code: &str,
        message: String,
        at: Option<(PathBuf, u32, u32)>,
        notes: Vec<String>,
    ) {
        self.problems += 1;
        let (path, line, col) = at.map_or((None, 0, 0), |(p, l, c)| (Some(p), l, c));
        let finding = Finding {
            code: code.to_string(),
            severity: "error",
            message,
            file: path
                .as_deref()
                .map_or(String::new(), |p| self.names.path(p)),
            path,
            line,
            col,
            notes,
        };
        self.ui.finding(&self.names, &finding);
    }
}

/// A member of a generated interface that the application does not implement.
struct Unwritten<'h> {
    part: &'h Part,
    name: &'h str,
    why: String,
    at: Option<(PathBuf, u32, u32)>,
}

/// What no compiler reports: an interface that nothing mentions, and a stub that still fails.
fn unwritten<'h>(handlers: &'h Handlers, sources: &[SourceFile]) -> Vec<Unwritten<'h>> {
    let mut out = Vec::new();
    for part in &handlers.parts {
        let used = uses(sources, part);
        for m in &part.members {
            let stub = stub_message(&part.service, &m.contract);
            let file = used
                .iter()
                .find(|s| s.mentions(&part.type_name) && s.text.contains(&stub));
            let (why, at) = if let Some(file) = file {
                let line = file.line_of(&stub).unwrap_or(1);
                let at = Some((file.path.clone(), line, 1));
                ("only the stub is there".to_string(), at)
            } else if used.is_empty() {
                let why = format!("nothing in the application uses `{}`", part.type_name);
                (why, None)
            } else {
                continue;
            };
            out.push(Unwritten {
                part,
                name: &m.contract,
                why,
                at,
            });
        }
    }
    out
}

/// A member name as a compiler prints it: without the quotes of a name that is no identifier.
fn same_name(code: &str, printed: &str) -> bool {
    let bare = |s: &str| s.trim_matches(['\'', '"', '`']).to_string();
    bare(code) == bare(printed)
}

/// Runs a compiler and returns what it wrote to stdout and stderr.
fn run_tool(
    command: &mut std::process::Command,
    name: &str,
) -> Result<(String, String), Unavailable> {
    let out = command
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| Unavailable(format!("cannot start `{name}`: {e}")))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    Ok((text(&out.stdout), text(&out.stderr)))
}

/// Whether two paths name the same file, however they are spelled.
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
