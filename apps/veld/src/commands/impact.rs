//! `veld impact`: what a contract change touches before it is made final. The consumers in this
//! workspace, the packages in the registry that depend on a published one, and the generated
//! files that change (`docs/proposals/rules-and-events.md` section 14).

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;
use serde_json::{Value, json};
use veld_codegen::FileSet;
use veld_ir::Ir;
use veld_registry_client::RegistryError;
use veld_tools::{Change, Severity};

use super::consumers::{Affected, severity_word};
use crate::cli::ImpactArgs;
use crate::error::Exit;
use crate::pipeline::{self, Compiled};
use crate::ui::{Style, Ui};

pub fn run(ui: &Ui, config: Option<&Path>, args: &ImpactArgs) -> Result<Exit> {
    ui.header("impact", &format!("against {}", args.against));
    let project = pipeline::load_project(config)?;
    let Some(done) = pipeline::compile_or_report(ui, project)? else {
        return Ok(Exit::User);
    };
    let old = super::diff::ir_at_ref(ui, &done.project, &args.against)?;
    let changes = veld_tools::diff(&old, &done.ir);
    if changes.is_empty() {
        ui.ok(&format!("no contract changes against {}", args.against));
    }
    let affected = Affected::of(&done, &old, &changes);
    let registry = Registry::ask(&done, &affected, config, args);
    let files = generated(ui, &done, &old);
    ui.result(|| {
        json!({
            "against": args.against,
            "breaking": veld_tools::has_breaking(&changes),
            "changes": affected.json(&changes),
            "registry": registry.json(),
            "files": files.iter().map(TargetFiles::json).collect::<Vec<_>>(),
        })
    });
    if !changes.is_empty() {
        print(ui, &changes, &affected);
        registry.print(ui);
        print_files(ui, &files);
    }
    Ok(Exit::Ok)
}

// ---- the registry -----------------------------------------------------------------------

/// A published version elsewhere that depends on a package of this workspace.
#[derive(Debug, PartialEq, Eq)]
struct Dependent {
    on: String,
    package: String,
    version: String,
    range: String,
}

#[derive(Debug, Default)]
struct Registry {
    /// The packages that were looked up.
    asked: Vec<String>,
    dependents: Vec<Dependent>,
    /// Why the registry was not asked, or not completely.
    reason: Option<String>,
}

impl Registry {
    fn silent(reason: impl Into<String>) -> Registry {
        Registry {
            reason: Some(reason.into()),
            ..Registry::default()
        }
    }

    /// Asks who depends on each changed package that is published. A registry that cannot be
    /// reached is a reason, not a failure: the workspace part of the answer still stands.
    fn ask(
        done: &Compiled,
        affected: &Affected,
        config: Option<&Path>,
        args: &ImpactArgs,
    ) -> Registry {
        let changed: BTreeSet<&str> = affected
            .changes
            .iter()
            .filter_map(|c| c.package.as_deref())
            .collect();
        let published: Vec<&str> = changed
            .iter()
            .filter_map(|name| done.project.member(name)?.package.as_deref())
            .collect();
        if changed.is_empty() {
            return Registry::silent("nothing changed");
        }
        if args.offline {
            return Registry::silent("--offline was given");
        }
        if published.is_empty() {
            return Registry::silent(
                "no changed member is published (it has no `package = \"@org/name\"`)",
            );
        }
        let client = match super::registry::client(config, &args.registry) {
            Ok(c) => c,
            Err(e) => return Registry::silent(e.to_string()),
        };
        let mut out = Registry::default();
        for package in published {
            match dependents(&client, package) {
                Ok(found) => {
                    out.asked.push(package.to_string());
                    out.dependents.extend(found);
                }
                Err(e) => {
                    out.reason = Some(format!("{package}: {e}"));
                    break;
                }
            }
        }
        out
    }

    fn json(&self) -> Value {
        let list: Vec<Value> = self
            .dependents
            .iter()
            .map(|d| {
                json!({
                    "on": d.on, "package": d.package, "version": d.version, "range": d.range,
                })
            })
            .collect();
        json!({
            "consulted": !self.asked.is_empty(),
            "asked": self.asked,
            "reason": self.reason,
            "dependents": list,
        })
    }

    fn print(&self, ui: &Ui) {
        for d in &self.dependents {
            ui.data(&format!(
                "registry   {} {} depends on {} {}",
                d.package, d.version, d.on, d.range
            ));
        }
        if self.dependents.is_empty() && !self.asked.is_empty() {
            let asked = self.asked.join(", ");
            ui.data(&format!("registry   nothing depends on {asked}"));
        }
        if let Some(why) = &self.reason {
            let text = format!("registry   not asked, this workspace only: {why}");
            ui.data(&ui.out_styled(Style::Dim, &text));
        }
    }
}

/// The newest version of every package that depends on `package` (`@org/name`). A package the
/// registry does not know has no dependents.
fn dependents(
    client: &veld_registry_client::Client,
    package: &str,
) -> Result<Vec<Dependent>, RegistryError> {
    let path = format!(
        "/api/v1/packages/{}/dependents",
        package.trim_start_matches('@')
    );
    let found = match client.get_json(&path) {
        Err(RegistryError::Http { status: 404, .. }) => return Ok(Vec::new()),
        other => other?,
    };
    let text = |v: &Value, key: &str| {
        let s = v.get(key).and_then(Value::as_str).unwrap_or_default();
        s.to_string()
    };
    let mut out: Vec<Dependent> = Vec::new();
    // The answer is ordered by package, then by version, lowest first: the last one wins.
    for v in found.as_array().into_iter().flatten() {
        if v.get("yanked").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let name = text(v, "package");
        out.retain(|d| d.package != name);
        out.push(Dependent {
            on: package.to_string(),
            package: name,
            version: text(v, "version"),
            range: text(v, "range"),
        });
    }
    Ok(out)
}

// ---- generated files --------------------------------------------------------------------

/// The generated files of one target that this change alters.
#[derive(Debug)]
struct TargetFiles {
    target: String,
    member: String,
    out: String,
    files: Vec<String>,
}

impl TargetFiles {
    fn json(&self) -> Value {
        json!({
            "target": self.target, "member": self.member, "out": self.out, "files": self.files,
        })
    }
}

/// Generates every target from both contracts in memory and compares, so the answer does not
/// depend on what is on disk. A target that cannot be generated is a warning.
fn generated(ui: &Ui, done: &Compiled, old: &Ir) -> Vec<TargetFiles> {
    let mut out = Vec::new();
    for target in &done.project.targets {
        let build = |ir: &Ir| {
            pipeline::build_job(&done.project, ir, target)
                .and_then(|job| pipeline::run_job(ir, &job))
        };
        let new = match build(&done.ir) {
            Ok(files) => files,
            Err(why) => {
                why.iter().for_each(|w| ui.warn(w));
                continue;
            }
        };
        // A target of a service that did not exist yet has no old files.
        let files = differences(&build(old).unwrap_or_default(), &new);
        if !files.is_empty() {
            out.push(TargetFiles {
                target: target.name.clone(),
                member: target.member.clone(),
                out: pipeline::display_path(&target.out),
                files,
            });
        }
    }
    out
}

/// The paths that only one of the two has, or that differ, in path order.
fn differences(old: &FileSet, new: &FileSet) -> Vec<String> {
    let paths: BTreeSet<&str> = old.paths().chain(new.paths()).collect();
    paths
        .into_iter()
        .filter(|p| old.get(p) != new.get(p))
        .map(str::to_string)
        .collect()
}

fn print_files(ui: &Ui, files: &[TargetFiles]) {
    let total: usize = files.iter().map(|f| f.files.len()).sum();
    let members: BTreeSet<&str> = files.iter().map(|f| f.member.as_str()).collect();
    ui.data(&format!(
        "files      {} in {}",
        pipeline::plural(total, "generated file"),
        pipeline::plural(members.len(), "member")
    ));
    for f in files {
        let n = pipeline::plural(f.files.len(), "file");
        ui.info(&ui.out_styled(
            Style::Dim,
            &format!("           {} ({}): {n}", f.target, f.out),
        ));
    }
}

// ---- changes ----------------------------------------------------------------------------

fn print(ui: &Ui, changes: &[Change], affected: &Affected) {
    let mut all: Vec<_> = changes.iter().zip(&affected.changes).collect();
    all.sort_by_key(|(c, _)| match c.severity {
        Severity::Breaking => 0,
        Severity::PossiblyBreaking => 1,
        Severity::NonBreaking => 2,
    });
    let dirs = affected.changes.iter().flat_map(|a| &a.consumers);
    let width = dirs.map(|c| c.dir.len()).max().unwrap_or(0);
    for (c, a) in all {
        let style = match c.severity {
            Severity::Breaking => Style::Red,
            Severity::PossiblyBreaking => Style::Yellow,
            Severity::NonBreaking => Style::Green,
        };
        let word = ui.out_styled(style, severity_word(c.severity));
        ui.data(&format!("{word}  {}: {}", c.subject, c.message));
        for x in &a.consumers {
            let owners = match x.owners.is_empty() {
                true => String::new(),
                false => format!("  ({})", x.owners.join(", ")),
            };
            ui.data(&format!(
                "  workspace  {:<width$}  {}{owners}",
                x.dir,
                x.how()
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differences_are_files_that_changed_came_or_went() {
        let set = |files: &[(&str, &str)]| {
            let mut out = FileSet::new();
            for (p, t) in files {
                out.add(*p, *t).unwrap();
            }
            out
        };
        let old = set(&[("a", "1"), ("b", "1"), ("c", "1")]);
        let new = set(&[("a", "1"), ("b", "2"), ("d", "1")]);
        assert_eq!(differences(&old, &new), ["b", "c", "d"]);
    }
}
