//! `veld check`: compile everything, lint it and report.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use veld_tools::lint::{self, LintConfig, LintIssue, LintLevel};
use veld_tools::{DepsFormat, deps_with_owners};

use crate::cli::{CheckArgs, GraphFormat};
use crate::error::{Exit, user};
use crate::pipeline::{self, Counts, Scope};
use crate::ui::render;
use crate::ui::{FileNames, Finding, Style, Ui};

pub fn run(ui: &Ui, config: Option<&Path>, args: &CheckArgs) -> Result<Exit> {
    let project = pipeline::load_project(config)?;
    if args.graph.is_none() {
        ui.header("check", &project.name);
    }
    super::registry::auto_install(ui, &project)?;
    let scope = match args.paths.is_empty() {
        true => None,
        false => Some(pipeline::scope_of(&project, &args.paths)?),
    };
    let lint_config = LintConfig::from_levels(&project.lint).map_err(|e| user(e.to_string()))?;
    let started = Instant::now();
    let out = pipeline::compile_project(&project)?;
    ui.debug(
        1,
        &format!("compiled in {}", render::elapsed(started.elapsed())),
    );
    let (counts, hidden) = pipeline::report_diagnostics_in(ui, &project, &out, scope.as_ref());
    let Some(ir) = out.ir.filter(|_| counts.errors + hidden == 0) else {
        ui.aside(&pipeline::failure_summary(ui, counts));
        if hidden > 0 {
            ui.warn(&format!(
                "{} in other files are not shown (run `veld check` for all)",
                pipeline::plural(hidden, "error")
            ));
        }
        return Ok(if counts.errors > 0 {
            Exit::User
        } else {
            Exit::Ok
        });
    };
    if let Some(format) = args.graph {
        let owners = project
            .members
            .iter()
            .map(|m| (m.name.clone(), m.owners.clone()))
            .collect();
        if ui.is_json() {
            let text = deps_with_owners(&ir, DepsFormat::Json, &owners);
            let graph = serde_json::from_str(&text).context("the graph is not JSON")?;
            ui.result(|| serde_json::json!({ "graph": serde_json::Value::clone(&graph) }));
        } else {
            ui.raw(&deps_with_owners(&ir, deps_format(format), &owners));
        }
        return Ok(Exit::Ok);
    }
    let issues = match args.no_lint {
        true => Vec::new(),
        false => {
            let cfg = if args.strict {
                lint_config.strict()
            } else {
                lint_config
            };
            run_lint(ui, &project, &ir, &cfg, scope.as_ref())
        }
    };
    let example_errors = run_examples(ui, &project, &ir, scope.as_ref());
    let prove_errors = match args.prove.prove {
        true => super::prove::check(ui, &project, &ir, scope.as_ref(), &args.prove),
        false => 0,
    };
    let (impl_problems, implementation) = match &args.implementation {
        Some(target) => super::check_impl::check(ui, &project, &ir, target)?,
        None => (0, serde_json::Value::Null),
    };
    ui.result(|| {
        let mut result = pipeline::size_json(&ir);
        if args.implementation.is_some() {
            result["impl"] = implementation.clone();
        }
        result
    });
    summarize(
        ui,
        &ir,
        counts,
        &issues,
        Failures {
            examples: example_errors,
            proofs: prove_errors,
            implementation: impl_problems,
        },
        args.strict,
        started,
    )
}

/// What fails a check besides compiler errors and lint errors.
struct Failures {
    /// `E0953`.
    examples: usize,
    /// `E0970` of `--prove`. `W0970` (unknown or unsupported) is never counted here.
    proofs: usize,
    /// `E1401` to `E1403` of `--impl`, and a server that could not be compiled.
    implementation: usize,
}

fn deps_format(f: GraphFormat) -> DepsFormat {
    match f {
        GraphFormat::Text => DepsFormat::Text,
        GraphFormat::Dot => DepsFormat::Dot,
        GraphFormat::Json => DepsFormat::Json,
    }
}

fn run_lint(
    ui: &Ui,
    project: &veld_project::config::Project,
    ir: &veld_ir::Ir,
    cfg: &LintConfig,
    scope: Option<&Scope>,
) -> Vec<LintIssue> {
    let packages = pipeline::file_packages(project);
    let names = FileNames::of(project);
    let mut issues = lint::lint(ir, cfg);
    issues.retain(|i| scope.is_none_or(|s| s.has_relative(&i.origin.file)));
    for issue in &issues {
        if issue.level == LintLevel::Warn && ui.quiet {
            continue;
        }
        ui.finding(&names, &issue_finding(issue, &packages));
    }
    issues
}

/// `<package>/<path in package>`, the form of a compiler diagnostic.
fn shown_file(packages: &BTreeMap<String, String>, file: &str) -> String {
    match packages.get(file) {
        Some(pkg) => format!("{pkg}/{file}"),
        None => file.to_string(),
    }
}

/// A lint finding in the shape of a compiler diagnostic.
fn issue_finding(issue: &LintIssue, packages: &BTreeMap<String, String>) -> Finding {
    let severity = match issue.level {
        LintLevel::Error => "error",
        LintLevel::Warn | LintLevel::Off => "warning",
    };
    Finding {
        code: issue.code.to_string(),
        severity,
        message: issue.message.clone(),
        notes: vec![format!("{} (lint rule `{}`)", issue.subject, issue.rule)],
        ..Finding::default()
    }
    .at(shown_file(packages, &issue.origin.file), &issue.origin)
}

/// `E0953`: an example whose left-out values cannot be filled in, or whose filled-in value
/// breaks an invariant (`spec/rules.md` section 12.2). Prints each one and returns how many.
fn run_examples(
    ui: &Ui,
    project: &veld_project::config::Project,
    ir: &veld_ir::Ir,
    scope: Option<&Scope>,
) -> usize {
    let packages = pipeline::file_packages(project);
    let names = FileNames::of(project);
    let mut count = 0;
    for ex in &ir.examples {
        if scope.is_some_and(|s| !s.has_relative(&ex.origin.file)) {
            continue;
        }
        let filled = if ex.event.is_some() {
            veld_rules::fill_event_example(ir, ex).map(|_| ())
        } else {
            veld_rules::fill_example(ir, ex).map(|_| ())
        };
        let Err(err) = filled else {
            continue;
        };
        if err.code() != "E0953" {
            continue;
        }
        count += 1;
        let finding = Finding {
            code: "E0953".into(),
            severity: "error",
            message: err.to_string(),
            ..Finding::default()
        };
        ui.finding(
            &names,
            &finding.at(shown_file(&packages, &ex.origin.file), &ex.origin),
        );
    }
    count
}

/// The flags the workspace uses and how many statements each gates, one line
/// (`spec/platform.md` section 11); `None` without flags.
fn flags_line(ir: &veld_ir::Ir) -> Option<String> {
    let usage = ir.flag_usage();
    if usage.is_empty() {
        return None;
    }
    let items: Vec<String> = usage
        .iter()
        .map(|(name, u)| format!("{name} ({})", pipeline::plural(u.total(), "statement")))
        .collect();
    Some(format!("flags: {}", items.join(", ")))
}

fn summarize(
    ui: &Ui,
    ir: &veld_ir::Ir,
    counts: Counts,
    issues: &[LintIssue],
    failures: Failures,
    strict: bool,
    started: Instant,
) -> Result<Exit> {
    let Failures {
        examples: example_errors,
        proofs: prove_errors,
        implementation,
    } = failures;
    let lint_errors = issues
        .iter()
        .filter(|i| i.level == LintLevel::Error)
        .count();
    let lint_warns = issues.len() - lint_errors;
    let failed = lint_errors > 0
        || example_errors > 0
        || prove_errors > 0
        || implementation > 0
        || (strict && counts.warnings > 0);
    if failed {
        let mut parts = Vec::new();
        if example_errors > 0 {
            parts.push(pipeline::plural(example_errors, "example error"));
        }
        if prove_errors > 0 {
            parts.push(pipeline::plural(prove_errors, "proof finding"));
        }
        if implementation > 0 {
            parts.push(pipeline::plural(implementation, "implementation problem"));
        }
        if lint_errors > 0 {
            parts.push(pipeline::plural(lint_errors, "lint error"));
        }
        if strict && counts.warnings > 0 {
            parts.push(pipeline::plural(counts.warnings, "warning"));
        }
        ui.aside(&render::fail(
            &ui.theme_err(),
            &format!("{} (check failed)", parts.join(", ")),
        ));
        return Ok(Exit::User);
    }
    let lint_note = match lint_warns {
        0 => String::new(),
        n => format!(", {}", pipeline::plural(n, "lint warning")),
    };
    ui.info(&format!(
        "{}{lint_note} {}",
        pipeline::success_summary(ui, ir),
        ui.out_styled(
            Style::Dim,
            &format!("in {}", render::elapsed(started.elapsed()))
        )
    ));
    if let Some(line) = flags_line(ir) {
        ui.info(&line);
    }
    if let Some(line) = veld_tools::timed_line(ir) {
        ui.info(&line);
    }
    Ok(Exit::Ok)
}
