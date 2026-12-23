//! `veld guard`: generated files are changed through the contract, never by hand. The manifest
//! that `generate` leaves next to its output says which files those are and what they held.
//!
//! It needs `veld.toml` but does not compile, so it also works while a contract is broken.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::{Value, json};
use veld_project::config::{Project, TargetSpec};
use veld_project::output::{Manifest, sha256_hex};

use crate::cli::GuardArgs;
use crate::error::{Exit, user};
use crate::pipeline;
use crate::ui::{FileNames, Ui};

/// Why a file is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    /// Its content is not what Veld wrote.
    Edited,
    Deleted,
    /// It is about to be edited, and Veld generated it.
    Generated,
}

impl Reason {
    fn word(self) -> &'static str {
        match self {
            Reason::Edited => "edited",
            Reason::Deleted => "deleted",
            Reason::Generated => "generated",
        }
    }
}

#[derive(Debug)]
struct Violation {
    path: String,
    target: String,
    reason: Reason,
    hint: String,
}

/// The output of one target, as its manifest describes it.
struct Output<'a> {
    target: &'a TargetSpec,
    manifest: Manifest,
}

pub fn run(ui: &Ui, config: Option<&Path>, args: &GuardArgs) -> Result<Exit> {
    let project = pipeline::load_project(config)?;
    let outputs = outputs(&project)?;
    let guard = Guard {
        project: &project,
        names: FileNames::of(&project),
        outputs,
    };
    let (checked, found) = if !args.paths.is_empty() {
        (args.paths.len(), guard.about_to_edit(&args.paths)?)
    } else if args.staged {
        guard.staged()?
    } else {
        guard.working_tree()?
    };
    ui.result(|| {
        let violations: Vec<Value> = found.iter().map(Violation::json).collect();
        json!({ "checked": checked, "violations": violations })
    });
    if found.is_empty() {
        ui.ok(&format!(
            "{}, none edited by hand",
            pipeline::plural(checked, "file")
        ));
        return Ok(Exit::Ok);
    }
    for v in &found {
        ui.data(&format!("{}: {} ({})", v.path, v.reason.word(), v.target));
        ui.data(&format!("  {}", v.hint));
    }
    Ok(Exit::User)
}

impl Violation {
    fn json(&self) -> Value {
        json!({
            "path": self.path,
            "target": self.target,
            "reason": self.reason.word(),
            "contract_hint": self.hint,
        })
    }
}

/// Every output directory once, with its manifest. A target that was never generated has none.
fn outputs(project: &Project) -> Result<Vec<Output<'_>>> {
    let mut by_dir: BTreeMap<&Path, Output<'_>> = BTreeMap::new();
    for target in &project.targets {
        let manifest = Manifest::load(&target.out)
            .map_err(|e| user(format!("target `{}`: {e}", target.name)))?;
        if let Some(manifest) = manifest {
            by_dir
                .entry(target.out.as_path())
                .or_insert(Output { target, manifest });
        }
    }
    Ok(by_dir.into_values().collect())
}

struct Guard<'a> {
    project: &'a Project,
    names: FileNames,
    outputs: Vec<Output<'a>>,
}

impl Guard<'_> {
    fn violation(&self, o: &Output<'_>, rel: &str, reason: Reason) -> Violation {
        let contracts = self
            .project
            .member(&o.target.member)
            .and_then(|m| m.contracts.as_deref())
            .or_else(|| self.contracts_used_by(o.target));
        let place = contracts.map_or_else(
            || "the contract".to_string(),
            |dir| format!("the contract in `{}`", self.names.path(dir)),
        );
        Violation {
            path: self.names.path(&o.target.out.join(rel)),
            target: o.target.name.clone(),
            reason,
            hint: match reason {
                Reason::Deleted => "run `veld generate` to write it again".to_string(),
                Reason::Edited | Reason::Generated => {
                    format!("Veld generates this file: change {place} and run `veld generate`")
                }
            },
        }
    }

    /// The contracts of the first service an app's client is generated from.
    fn contracts_used_by(&self, target: &TargetSpec) -> Option<&Path> {
        let service = target.service.as_ref().or(target.services.first())?;
        self.project.member(service)?.contracts.as_deref()
    }

    /// Files an agent is about to write. What they hold now does not matter.
    fn about_to_edit(&self, paths: &[PathBuf]) -> Result<Vec<Violation>> {
        let cwd = std::env::current_dir()?;
        let mut out = Vec::new();
        for path in paths {
            let path = absolute(&cwd.join(path));
            for o in &self.outputs {
                let Ok(rel) = path.strip_prefix(absolute(&o.target.out)) else {
                    continue;
                };
                let rel = rel.display().to_string().replace('\\', "/");
                if o.manifest.files.contains_key(&rel) {
                    out.push(self.violation(o, &rel, Reason::Generated));
                }
            }
        }
        Ok(out)
    }

    fn working_tree(&self) -> Result<(usize, Vec<Violation>)> {
        let mut checked = 0;
        let mut out = Vec::new();
        for o in &self.outputs {
            for (rel, hash) in &o.manifest.files {
                checked += 1;
                let path = o.target.out.join(rel);
                match std::fs::read(&path) {
                    Ok(bytes) if same(&bytes, hash) => {}
                    Ok(_) => out.push(self.violation(o, rel, Reason::Edited)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        out.push(self.violation(o, rel, Reason::Deleted));
                    }
                    Err(e) => return Err(user(format!("cannot read `{}`: {e}", path.display()))),
                }
            }
        }
        Ok((checked, out))
    }

    /// The generated files among what is staged, judged by the staged content and the staged
    /// manifest, so a commit that regenerates passes and one that edits by hand does not.
    fn staged(&self) -> Result<(usize, Vec<Violation>)> {
        let mut checked = 0;
        let mut out = Vec::new();
        for o in &self.outputs {
            let dir = &o.target.out;
            let git = |args: &[&str]| super::diff::git(dir, args);
            let listed = git(&[
                "diff",
                "--cached",
                "--name-only",
                "-z",
                "--no-renames",
                "--relative",
            ])
            .map_err(|e| user(format!("`--staged` needs a git work tree: {e}")))?;
            let staged = git(&[
                "show",
                &format!(":./{}", veld_project::output::MANIFEST_NAME),
            ]);
            let manifest = staged.ok().and_then(|t| Manifest::parse(t.as_bytes()).ok());
            let manifest = manifest.as_ref().unwrap_or(&o.manifest);
            for rel in listed.split('\0').filter(|s| !s.is_empty()) {
                let Some(hash) = manifest.files.get(rel) else {
                    continue;
                };
                checked += 1;
                match git(&["show", &format!(":./{rel}")]) {
                    Ok(text) if same(text.as_bytes(), hash) => {}
                    Ok(_) => out.push(self.violation(o, rel, Reason::Edited)),
                    Err(_) => out.push(self.violation(o, rel, Reason::Deleted)),
                }
            }
        }
        Ok((checked, out))
    }
}

/// Whether `bytes` are what the manifest recorded. A checkout that turned `\n` into `\r\n` is
/// not an edit.
fn same(bytes: &[u8], hash: &str) -> bool {
    if sha256_hex(bytes) == hash {
        return true;
    }
    std::str::from_utf8(bytes)
        .is_ok_and(|t| t.contains("\r\n") && sha256_hex(t.replace("\r\n", "\n").as_bytes()) == hash)
}

/// The real path of a file that may not exist, by its deepest folder that does.
fn absolute(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) => absolute(dir).join(name),
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_ending_conversion_is_not_an_edit() {
        let hash = sha256_hex(b"a\nb\n");
        assert!(same(b"a\nb\n", &hash));
        assert!(same(b"a\r\nb\r\n", &hash));
        assert!(!same(b"a\nc\n", &hash));
    }
}
