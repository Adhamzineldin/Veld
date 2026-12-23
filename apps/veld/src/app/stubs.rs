//! `veld generate --stubs`: one file per generated interface that the application does not
//! implement yet. Each member fails until it is written; the `example` blocks of the contract are
//! the acceptance tests. The files are the application's: an existing one is never touched.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Value, json};
use veld_codegen::handlers::Part;
use veld_ir::Ir;
use veld_project::config::{Project, TargetSpec};

use super::{App, Language, join};
use crate::ui::{FileNames, Ui};

/// What happened to the stub of one interface.
struct Outcome {
    target: String,
    type_name: String,
    path: PathBuf,
    created: bool,
}

/// Writes the missing stubs of the server targets among `targets`, into `dir` or into each
/// application's own source directory. The `stubs` of the JSON result.
pub fn write(
    ui: &Ui,
    project: &Project,
    ir: &Ir,
    targets: &[&TargetSpec],
    (dir, dry_run): (Option<&Path>, bool),
) -> Result<Value> {
    let names = FileNames::of(project);
    let mut outcomes = Vec::new();
    let mut languages = Vec::new();
    for target in targets {
        let Some(app) = App::of(project, ir, target)? else {
            continue;
        };
        let base = match dir {
            None => app.source_dir.clone(),
            Some(dir) => std::env::current_dir()?.join(dir),
        };
        let sources = app.sources();
        for part in app.handlers.parts.iter().filter(|p| !p.members.is_empty()) {
            let used = sources.iter().find(|s| s.mentions(&part.type_name));
            let outcome = match used {
                Some(file) => outcome(&app, part, file.path.clone(), false),
                None => {
                    let path = join(&base, &part.stub.path);
                    let created = !path.exists();
                    if created && !dry_run {
                        create(&path, &part.stub.text)?;
                    }
                    outcome(&app, part, path, created)
                }
            };
            outcomes.push(outcome);
        }
        languages.push(app.language);
    }
    print(ui, &names, &outcomes, dry_run);
    if languages.contains(&Language::Rust) && outcomes.iter().any(|o| o.created) {
        ui.hint("name each new Rust file with `mod` in your crate, or it is not compiled");
    }
    Ok(outcomes.iter().map(|o| o.json(&names)).collect())
}

fn outcome(app: &App<'_>, part: &Part, path: PathBuf, created: bool) -> Outcome {
    Outcome {
        target: app.target.name.clone(),
        type_name: part.type_name.clone(),
        path,
        created,
    }
}

impl Outcome {
    fn json(&self, names: &FileNames) -> Value {
        json!({
            "target": self.target,
            "implements": self.type_name,
            "path": names.path(&self.path),
            "action": if self.created { "create" } else { "keep" },
        })
    }
}

fn print(ui: &Ui, names: &FileNames, outcomes: &[Outcome], dry_run: bool) {
    if outcomes.is_empty() {
        ui.info("no server target has something to implement");
    }
    for o in outcomes {
        let path = names.path(&o.path);
        match (o.created, dry_run) {
            (true, true) => ui.info(&format!("would create {path} ({})", o.type_name)),
            (true, false) => ui.ok(&format!("created {path} ({})", o.type_name)),
            (false, _) => ui.info(&format!("kept {path}: it already has {}", o.type_name)),
        }
    }
}

/// Creates a file that is not there. Never replaces one, not even one that appears meanwhile.
fn create(path: &Path, text: &str) -> Result<()> {
    let at = || format!("cannot create `{}`", path.display());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(at)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(at)?;
    file.write_all(text.as_bytes()).with_context(at)
}
