//! The compact contract as text, close to what the contract itself looks like.

use std::fmt::Write as _;

use veld_ir::PackageKind;

use super::{Context, EndpointContext, PackageContext, ServiceContext, TypeContext};

/// Errors every endpoint can answer; said once instead of on every line.
const COMMON: [&str; 3] = ["ValidationError", "Unauthorized", "Internal"];

impl Context {
    /// The text of `veld context`.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = String::new();
        for (i, p) in self.packages.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            package(&mut out, p);
        }
        out
    }
}

fn package(out: &mut String, p: &PackageContext) {
    let kind = match p.kind {
        PackageKind::Service => "service",
        PackageKind::Library => "library",
        PackageKind::Registry => "registry package",
        PackageKind::Prelude => "prelude",
    };
    let _ = writeln!(out, "# {} ({kind})", p.name);
    if !p.consumes.is_empty() {
        let _ = writeln!(out, "consumes {}", p.consumes.join(", "));
    }
    p.services.iter().for_each(|s| service(out, s));
    if !p.policies.is_empty() {
        out.push('\n');
    }
    for x in &p.policies {
        let _ = writeln!(out, "policy {}", x.signature);
        lines(out, &x.clauses, "  ");
    }
    if !p.channels.is_empty() {
        out.push('\n');
    }
    for c in &p.channels {
        let events = c.events.join(", ");
        let _ = writeln!(out, "channel {} on {:?}: {events}", c.name, c.topic);
    }
    if !p.types.is_empty() {
        out.push('\n');
    }
    p.types.iter().for_each(|t| declaration(out, t));
}

fn service(out: &mut String, s: &ServiceContext) {
    let principal = s
        .principal
        .as_ref()
        .map_or(String::new(), |p| format!(" (principal {p})"));
    let _ = writeln!(
        out,
        "\nservice {} at {:?} auth {}{principal}{}",
        s.name,
        s.prefix,
        s.auth,
        comment(s.docs.as_deref())
    );
    if !s.publishes.is_empty() {
        let _ = writeln!(out, "  publishes {}", s.publishes.join(", "));
    }
    for x in &s.subscribes {
        let _ = writeln!(out, "  subscribes {x}");
    }
    let common = COMMON.join(", ");
    let _ = writeln!(out, "  # every endpoint may also answer {common}");
    s.endpoints.iter().for_each(|e| endpoint(out, s, e));
}

fn endpoint(out: &mut String, s: &ServiceContext, e: &EndpointContext) {
    let mut answers = vec![e.success.clone()];
    answers.extend(
        e.errors
            .iter()
            .filter(|x| !COMMON.contains(&x.name.as_str()))
            .map(|x| format!("{} {}", x.status, x.name)),
    );
    let mut marks = e.marks.clone();
    if e.auth != s.auth {
        marks.insert(0, format!("@auth({})", e.auth));
    }
    let marks: String = marks.iter().map(|m| format!(" {m}")).collect();
    let _ = writeln!(
        out,
        "  {} {:?} {}({}) -> {}{marks}{}",
        e.method,
        e.path,
        e.name,
        e.params.join(", "),
        answers.join(" | "),
        comment(e.docs.as_deref())
    );
    lines(out, &e.rules, "    ");
    if !e.examples.is_empty() {
        let names: Vec<String> = e.examples.iter().map(|x| format!("{x:?}")).collect();
        let _ = writeln!(out, "    examples: {}", names.join(", "));
    }
}

fn declaration(out: &mut String, t: &TypeContext) {
    let _ = writeln!(
        out,
        "{} {} {}{}",
        t.kind,
        t.name,
        t.definition,
        comment(t.docs.as_deref())
    );
    lines(out, &t.rules, "  ");
}

fn lines(out: &mut String, all: &[String], indent: &str) {
    for l in all {
        let _ = writeln!(out, "{indent}{l}");
    }
}

fn comment(docs: Option<&str>) -> String {
    docs.map_or(String::new(), |d| format!("  // {d}"))
}
