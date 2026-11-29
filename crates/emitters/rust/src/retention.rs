//! Retention (`spec/platform.md` section 23, `spec/targets/rust.md` section 19.4).
//!
//! Veld deletes nothing: a server whose services reach a model with `@retain` gets `src/retention.rs`
//! with `RETENTION_PLAN` (data, from `Ir::retention_plan`), the trait `RetentionJobs` the application
//! implements and `run_<target>_retention(jobs, options)`, which asks for each entry what is due. The
//! file uses nothing but `std` and the crate's `veld::Error`, so a server without `@retain` keeps its
//! files and a client generates none of it.

use veld_codegen::runtime_config::pascal_target;
use veld_codegen::{CodeWriter, FileSet, GenDiagnostic, Profile};
use veld_ir::retention::{RetainThen, RetentionEntry};

use crate::tree::Tree;
use crate::util::{HEADER, add_file, lit, snake};

/// The static part of the file: the types and the trait.
const TYPES: &str = r#"//! Retention (`spec/platform.md` section 23): the plan, and the runner that asks the application what
//! is due. Veld deletes nothing.

use crate::veld::Error;

/// What is done to a value that is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    /// The value is deleted.
    Delete,
    /// The `@pii` fields of the value are anonymized.
    Anonymize,
}

impl Then {
    /// The word the contract writes: `delete` or `anonymize`.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Then::Delete => "delete",
            Then::Anonymize => "anonymize",
        }
    }
}

/// One model with `@retain`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetentionEntry {
    /// The qualified name of the model.
    pub model: &'static str,
    /// How long a value is kept after `since`, in milliseconds.
    pub after_ms: u64,
    /// The wire name of the `datetime` or `date` field the time counts from: a value without it is
    /// kept.
    pub since: &'static str,
    /// What is done to a value that is due.
    pub then: Then,
    /// For `anonymize`: the wire names of the `@pii` fields; empty for `delete`.
    pub fields: &'static [&'static str],
}

/// What the application does. Each job answers how many values it changed.
pub trait RetentionJobs: Send + Sync {
    /// Deletes the values of `model` whose `since` is before `before`.
    fn delete<'a>(&'a self, model: &'a str, before: std::time::SystemTime) -> impl std::future::Future<Output = Result<u64, Error>> + Send + 'a;

    /// Anonymizes `fields` of the values of `model` whose `since` is before `before`.
    fn anonymize<'a>(
        &'a self,
        model: &'a str,
        before: std::time::SystemTime,
        fields: &'a [&'a str],
    ) -> impl std::future::Future<Output = Result<u64, Error>> + Send + 'a;
}

/// What the runner is given besides the jobs.
#[derive(Debug, Clone, Copy, Default)]
pub struct RetentionOptions {
    /// The time to count back from. Default: the system clock.
    pub now: Option<std::time::SystemTime>,
}

/// What happened to one entry of the plan.
#[derive(Debug)]
pub struct RetentionResult {
    pub model: &'static str,
    pub then: Then,
    /// The time the job was asked about; `None` when it cannot be made (out of range).
    pub before: Option<std::time::SystemTime>,
    /// How many values the job changed; 0 for an entry that failed.
    pub changed: u64,
    /// Why the entry failed; the other entries still ran.
    pub error: Option<Error>,
}
"#;

fn then_word(then: RetainThen) -> &'static str {
    match then {
        RetainThen::Delete => "Then::Delete",
        RetainThen::Anonymize => "Then::Anonymize",
    }
}

fn write_plan(w: &mut CodeWriter, plan: &[RetentionEntry]) {
    w.line("/// The models with `@retain` of the services this crate serves, sorted by qualified name.");
    w.line(format!(
        "pub static RETENTION_PLAN: [RetentionEntry; {}] = [",
        plan.len()
    ));
    for e in plan {
        let fields: Vec<String> = e.fields.iter().map(|f| lit(f)).collect();
        w.line(format!(
            "    RetentionEntry {{ model: {}, after_ms: {}, since: {}, then: {}, fields: &[{}] }},",
            lit(&e.model),
            u64::try_from(e.after_ms).unwrap_or(u64::MAX),
            lit(&e.since),
            then_word(e.then),
            fields.join(", ")
        ));
    }
    w.line("];");
}

fn write_runner(w: &mut CodeWriter, target: &str) {
    w.line("/// Asks the application, once per entry of the plan and in its order, for what is due: the");
    w.line("/// values whose `since` is before `now - after_ms`. `now` is `options.now`, else the system clock. A");
    w.line("/// failure of one entry is in its result and does not stop the others.");
    w.open(format!(
        "pub async fn run_{target}_retention<J: RetentionJobs>(jobs: &J, options: RetentionOptions) -> Vec<RetentionResult>"
    ));
    w.line("let now = options.now.unwrap_or_else(std::time::SystemTime::now);");
    w.line("let mut report = Vec::with_capacity(RETENTION_PLAN.len());");
    w.open("for entry in &RETENTION_PLAN");
    w.line("let before = now.checked_sub(std::time::Duration::from_millis(entry.after_ms));");
    w.open("let done = match before");
    w.line(
        "None => Err(Error::other(\"retention: the time to count back from is out of range\")),",
    );
    w.open("Some(before) => match entry.then");
    w.line("Then::Delete => jobs.delete(entry.model, before).await,");
    w.line("Then::Anonymize => jobs.anonymize(entry.model, before, entry.fields).await,");
    w.close();
    w.close_with("};");
    w.open("report.push(match done");
    w.line("Ok(changed) => RetentionResult { model: entry.model, then: entry.then, before, changed, error: None },");
    w.line("Err(error) => RetentionResult { model: entry.model, then: entry.then, before, changed: 0, error: Some(error) },");
    w.close_with("});");
    w.close();
    w.line("report");
    w.close();
}

/// Writes `src/retention.rs` for the plan of the tree's services; `false` (and nothing written) when
/// the plan is empty.
///
/// # Errors
/// `E0802` when the target's name is unknown (`run_<target>_retention` needs it) and `E0805` when the
/// file cannot be added.
pub fn emit(
    files: &mut FileSet,
    tree: &Tree<'_>,
    profile: &Profile,
) -> Result<bool, Vec<GenDiagnostic>> {
    let plan = tree.ir.retention_plan(&tree.services);
    if plan.is_empty() {
        return Ok(false);
    }
    let Some(target) = profile.target_name() else {
        return Err(vec![GenDiagnostic::new(
            "E0802",
            "the target has models with `@retain` but its name is unknown (the core passes it as the reserved option `target-name`)",
        )]);
    };
    let mut w = CodeWriter::with_unit("    ");
    write_plan(&mut w, &plan);
    w.blank();
    write_runner(&mut w, &snake(&pascal_target(target)));
    add_file(
        files,
        "src/retention.rs",
        format!("{HEADER}\n\n{TYPES}\n{}", w.finish()),
    )?;
    Ok(true)
}
