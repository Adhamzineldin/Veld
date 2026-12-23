//! Who in the workspace a contract change affects: shared by `veld diff` and `veld impact`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use veld_ir::Ir;
use veld_project::config::{MemberKind, MemberSpec, Project};
use veld_tools::{Change, Severity, Touched};

use crate::pipeline::Compiled;

/// One member that meets a change, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consumer {
    pub member: String,
    /// The member's directory relative to the workspace root, `/` separators.
    pub dir: String,
    /// `uses`, `consumes`, `subscribes` or `imports`.
    pub relation: &'static str,
    /// The operations, channels or declarations it meets the change through.
    pub what: Vec<String>,
    pub owners: Vec<String>,
}

impl Consumer {
    pub fn json(&self) -> Value {
        json!({
            "member": self.member,
            "dir": self.dir,
            "relation": self.relation,
            "what": self.what,
            "owners": self.owners,
        })
    }

    /// `uses getBooking, listBookings`.
    pub fn how(&self) -> String {
        format!("{} {}", self.relation, self.what.join(", "))
    }
}

/// For each change: the package it is in, that package's owners, and its consumers.
#[derive(Debug)]
pub struct Affected {
    pub changes: Vec<AffectedChange>,
}

#[derive(Debug, Default)]
pub struct AffectedChange {
    pub package: Option<String>,
    pub owners: Vec<String>,
    pub consumers: Vec<Consumer>,
}

/// `breaking`, `possibly-breaking` or `non-breaking`.
pub fn severity_word(s: Severity) -> &'static str {
    match s {
        Severity::Breaking => "breaking",
        Severity::PossiblyBreaking => "possibly-breaking",
        Severity::NonBreaking => "non-breaking",
    }
}

impl Affected {
    pub fn of(done: &Compiled, old: &Ir, changes: &[Change]) -> Affected {
        let finder = Finder {
            project: &done.project,
            subscribed: subscribed(&done.ir),
            imports: crate::selection::imports_of(&done.project),
        };
        let changes = veld_tools::touched(old, &done.ir, changes)
            .iter()
            .map(|t| finder.change(t))
            .collect();
        Affected { changes }
    }

    /// The `changes` member of the JSON documents of `diff` and `impact`.
    pub fn json(&self, changes: &[Change]) -> Vec<Value> {
        changes
            .iter()
            .zip(&self.changes)
            .map(|(c, a)| {
                json!({
                    "severity": severity_word(c.severity),
                    "kind": c.kind,
                    "subject": c.subject,
                    "message": c.message,
                    "package": a.package,
                    "owners": a.owners,
                    "consumers": a.consumers.iter().map(Consumer::json).collect::<Vec<_>>(),
                })
            })
            .collect()
    }
}

/// The channels each package subscribes to, as (package of the channel, channel).
type Subscribed = BTreeMap<String, BTreeSet<(String, String)>>;

fn subscribed(ir: &Ir) -> Subscribed {
    let mut out = Subscribed::new();
    for s in &ir.services {
        for x in &s.subscriptions {
            let c = ir.channel(x.channel);
            out.entry(ir.package(s.package).name.clone())
                .or_default()
                .insert((ir.package(c.package).name.clone(), c.name.clone()));
        }
    }
    out
}

struct Finder<'a> {
    project: &'a Project,
    subscribed: Subscribed,
    imports: BTreeMap<String, BTreeSet<String>>,
}

impl Finder<'_> {
    fn change(&self, t: &Touched) -> AffectedChange {
        let home = t.package.as_deref();
        let owner = home.and_then(|p| self.project.member(p));
        AffectedChange {
            package: t.package.clone(),
            owners: owner.map(|m| m.owners.clone()).unwrap_or_default(),
            consumers: self
                .project
                .members
                .iter()
                .filter(|m| Some(m.name.as_str()) != home)
                .flat_map(|m| self.member(m, t))
                .collect(),
        }
    }

    fn member(&self, m: &MemberSpec, t: &Touched) -> Vec<Consumer> {
        let consumer = |relation, what: Vec<String>| Consumer {
            member: m.name.clone(),
            dir: self.dir(m),
            relation,
            what,
            owners: m.owners.clone(),
        };
        let called: Vec<String> = t
            .operations
            .iter()
            .filter(|o| o.package != m.name && m.depends_on.contains(&o.package))
            .map(|o| o.name.clone())
            .collect();
        let heard: Vec<String> = t
            .channels
            .iter()
            .filter(|c| c.package != m.name && self.hears(&m.name, &c.package, &c.name))
            .map(|c| c.name.clone())
            .collect();
        let mut out = Vec::new();
        if !called.is_empty() {
            let verb = match m.kind {
                MemberKind::App => "uses",
                MemberKind::Service | MemberKind::Library => "consumes",
            };
            out.push(consumer(verb, called));
        }
        if !heard.is_empty() {
            out.push(consumer("subscribes", heard));
        }
        if let Some(name) = self.imported(m, t) {
            out.push(consumer("imports", vec![name]));
        }
        out
    }

    fn hears(&self, member: &str, package: &str, channel: &str) -> bool {
        self.subscribed
            .get(member)
            .is_some_and(|s| s.contains(&(package.to_string(), channel.to_string())))
    }

    /// The changed declaration, when the member's own contracts import its package and carry it.
    fn imported(&self, m: &MemberSpec, t: &Touched) -> Option<String> {
        let (package, name) = (t.package.as_ref()?, t.declaration.as_ref()?);
        let imports = self.imports.get(&m.name)?.contains(package);
        let carries = t
            .operations
            .iter()
            .chain(&t.channels)
            .any(|o| o.package == m.name);
        (imports && carries).then(|| name.clone())
    }

    fn dir(&self, m: &MemberSpec) -> String {
        let rel = m.dir.strip_prefix(&self.project.root).unwrap_or(&m.dir);
        match rel.display().to_string().replace('\\', "/") {
            s if s.is_empty() => ".".to_string(),
            s => s,
        }
    }
}
