//! Retention (`spec/platform.md` section 23) in a generated server: `RETENTION_PLAN`, and
//! `run_api_retention` with jobs that record what they are asked. Expects the server crate `api`
//! generated from `tests/toolchain/contract/platform_p4/retention.veld`. Writes the plan as JSON to
//! the file named by the first argument (`plan.json` by default) for the Rust test, which compares it
//! with `Ir::retention_plan`. Prints `retention ok`.

use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use api::retention::{RETENTION_PLAN, RetentionJobs, RetentionOptions, Then, run_api_retention};
use api::veld::{Error, block_on};
use serde_json::json;

const DAY: u64 = 86_400_000;
/// 2026-06-10T12:00:00Z.
const NOW_MS: u64 = 1_781_092_800_000;

fn at(ms: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(ms)
}

fn now() -> SystemTime {
    at(NOW_MS)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Call {
    job: &'static str,
    model: String,
    before: SystemTime,
    fields: Option<Vec<String>>,
}

/// Jobs that record what they are asked; one can be made to fail.
#[derive(Default)]
struct Recording {
    calls: Mutex<Vec<Call>>,
    fail_delete: bool,
    fail_anonymize: bool,
}

impl RetentionJobs for Recording {
    async fn delete(&self, model: &str, before: SystemTime) -> Result<u64, Error> {
        self.calls.lock().unwrap().push(Call { job: "delete", model: model.into(), before, fields: None });
        if self.fail_delete {
            return Err(Error::other("the delete failed"));
        }
        Ok(3)
    }

    async fn anonymize(&self, model: &str, before: SystemTime, fields: &[&str]) -> Result<u64, Error> {
        self.calls.lock().unwrap().push(Call {
            job: "anonymize",
            model: model.into(),
            before,
            fields: Some(fields.iter().map(|f| (*f).to_string()).collect()),
        });
        if self.fail_anonymize {
            return Err(Error::other("the anonymize failed"));
        }
        Ok(2)
    }
}

fn short(model: &str) -> &str {
    model.rsplit('.').next().unwrap_or(model)
}

fn main() {
    // The plan: one entry per model with `@retain`, sorted by name, with what each needs.
    let plan: Vec<serde_json::Value> = RETENTION_PLAN
        .iter()
        .map(|e| json!({ "model": e.model, "afterMs": e.after_ms, "since": e.since, "then": e.then.word(), "fields": e.fields }))
        .collect();
    let path = std::env::args().nth(1).unwrap_or_else(|| "plan.json".to_string());
    std::fs::write(&path, serde_json::to_string(&plan).unwrap()).unwrap();
    let names: Vec<&str> = RETENTION_PLAN.iter().map(|e| e.model).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "sorted by the qualified name");
    let summary: Vec<(&str, u64, &str, &str, Vec<&str>)> = RETENTION_PLAN
        .iter()
        .map(|e| (short(e.model), e.after_ms / DAY, e.since, e.then.word(), e.fields.to_vec()))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("Guest", 30, "checkedOutAt", "anonymize", vec!["name", "phone"]),
            ("Invoice", 365, "closedOn", "delete", vec![]),
            ("Staff", 90, "leftAt", "anonymize", vec!["name", "badge"]),
        ]
    );
    assert!(!names.iter().any(|n| n.ends_with(".Kept")), "a model without @retain is not in the plan");

    // One call per entry, in order, with `before` = now - after_ms, and the fields of an `anonymize`.
    let jobs = Recording::default();
    let report = block_on(run_api_retention(&jobs, RetentionOptions { now: Some(now()) }));
    let calls = jobs.calls.lock().unwrap().clone();
    let seen: Vec<(&str, &str, SystemTime, Option<Vec<String>>)> =
        calls.iter().map(|c| (c.job, short(&c.model), c.before, c.fields.clone())).collect();
    assert_eq!(
        seen,
        vec![
            ("anonymize", "Guest", at(NOW_MS - 30 * DAY), Some(vec!["name".to_string(), "phone".to_string()])),
            ("delete", "Invoice", at(NOW_MS - 365 * DAY), None),
            ("anonymize", "Staff", at(NOW_MS - 90 * DAY), Some(vec!["name".to_string(), "badge".to_string()])),
        ]
    );
    // The report: what each entry changed, in order.
    let shown: Vec<(&str, Then, Option<SystemTime>, u64, bool)> =
        report.iter().map(|r| (short(r.model), r.then, r.before, r.changed, r.error.is_some())).collect();
    assert_eq!(
        shown,
        vec![
            ("Guest", Then::Anonymize, Some(at(NOW_MS - 30 * DAY)), 2, false),
            ("Invoice", Then::Delete, Some(at(NOW_MS - 365 * DAY)), 3, false),
            ("Staff", Then::Anonymize, Some(at(NOW_MS - 90 * DAY)), 2, false),
        ]
    );

    // The clock is the system's when no `now` is given.
    let jobs = Recording::default();
    let started = SystemTime::now();
    block_on(run_api_retention(&jobs, RetentionOptions::default()));
    let finished = SystemTime::now();
    for (c, entry) in jobs.calls.lock().unwrap().iter().zip(RETENTION_PLAN.iter()) {
        let back = Duration::from_millis(entry.after_ms);
        assert!(
            c.before >= started - back && c.before <= finished - back,
            "{} is due before now - after_ms",
            c.model
        );
    }

    // An entry that fails does not stop the others, and is in the report.
    let jobs = Recording { fail_delete: true, ..Recording::default() };
    let report = block_on(run_api_retention(&jobs, RetentionOptions { now: Some(now()) }));
    assert_eq!(jobs.calls.lock().unwrap().len(), 3, "every entry was asked");
    assert_eq!(report.iter().map(|r| r.changed).collect::<Vec<_>>(), vec![2, 0, 2]);
    assert_eq!(report[1].error.as_ref().map(ToString::to_string).as_deref(), Some("the delete failed"));
    assert!(report[0].error.is_none());
    let jobs = Recording { fail_anonymize: true, ..Recording::default() };
    let report = block_on(run_api_retention(&jobs, RetentionOptions { now: Some(now()) }));
    assert_eq!(report.iter().map(|r| r.changed).collect::<Vec<_>>(), vec![0, 3, 0]);
    let errors: Vec<Option<String>> = report.iter().map(|r| r.error.as_ref().map(ToString::to_string)).collect();
    assert_eq!(errors, vec![Some("the anonymize failed".to_string()), None, Some("the anonymize failed".to_string())]);
    assert_eq!(jobs.calls.lock().unwrap().len(), 3, "the delete entry ran between the failures");
    println!("retention ok");
}
