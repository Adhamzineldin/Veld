//! Types, policies and channels of the compact contract.

use veld_ir::{
    ChannelId, Constraints, Decl, DeclKind, Enum, Field, Flow, Ir, Literal, Model, PackageId,
    PolicyEffect, Rule, StringFormat,
};

use super::{
    ChannelContext, PolicyContext, TypeContext, brief, decl_name, gates, message, type_text,
};
use crate::diff::expr_text::expr_text;

pub(super) fn types(ir: &Ir, package: PackageId) -> Vec<TypeContext> {
    let mut found: Vec<&Decl> = ir.decls.iter().filter(|d| d.package == package).collect();
    found.sort_by_key(|d| (&d.origin.file, d.origin.line, d.origin.col));
    found.into_iter().map(|d| one(ir, d)).collect()
}

fn one(ir: &Ir, d: &Decl) -> TypeContext {
    let home = d.package;
    let (kind, definition, rules) = match &d.kind {
        DeclKind::Model(m) => ("model", model(ir, home, m), invariants(&m.rules)),
        DeclKind::Error(e) => {
            let status = e.default_status.map_or(String::new(), |s| format!("{s} "));
            let fields = model(ir, home, &e.fields);
            (
                "error",
                format!("{status}{fields}"),
                invariants(&e.fields.rules),
            )
        }
        DeclKind::Event(e) => ("event", fields(ir, home, &e.fields), invariants(&e.rules)),
        DeclKind::Enum(e) => ("enum", variants(e), flows(ir, home, e)),
        DeclKind::Union(u) => {
            let arms: Vec<String> = u
                .arms
                .iter()
                .map(|a| format!("{}: {}", a.label, decl_name(ir, home, a.decl)))
                .collect();
            let by = &u.discriminator;
            (
                "union",
                format!("by {by} {{ {} }}", arms.join(", ")),
                vec![],
            )
        }
        DeclKind::Const(c) => {
            let ty = type_text(ir, home, &c.ty);
            ("const", format!("{ty} = {}", literal(&c.value)), vec![])
        }
    };
    TypeContext {
        name: d.name.clone(),
        kind: kind.to_string(),
        definition,
        rules,
        docs: brief(d.docs.as_deref()),
        file: d.origin.file.clone(),
        line: d.origin.line,
    }
}

/// The own fields, after `extends Parent`.
fn model(ir: &Ir, home: PackageId, m: &Model) -> String {
    let own: Vec<Field> = m
        .fields
        .iter()
        .filter(|f| f.inherited_from.is_none())
        .cloned()
        .collect();
    let body = fields(ir, home, &own);
    match m.parent {
        Some(p) => format!("extends {} {body}", decl_name(ir, home, p)),
        None => body,
    }
}

fn fields(ir: &Ir, home: PackageId, list: &[Field]) -> String {
    if list.is_empty() {
        return "{}".to_string();
    }
    let all: Vec<String> = list.iter().map(|f| field(ir, home, f)).collect();
    format!("{{ {} }}", all.join(", "))
}

fn field(ir: &Ir, home: PackageId, f: &Field) -> String {
    let optional = if f.optional { "?" } else { "" };
    let mut out = format!("{}{optional}: {}", f.name, type_text(ir, home, &f.ty));
    if f.wire != f.name {
        out.push_str(&format!(" @json({:?})", f.wire));
    }
    out.push_str(&constraints(&f.constraints));
    for (on, mark) in [
        (f.readonly, " @readonly"),
        (f.version, " @version"),
        (f.tenant, " @tenant"),
        (f.pii, " @pii"),
        (f.secret, " @secret"),
    ] {
        if on {
            out.push_str(mark);
        }
    }
    if let Some(v) = &f.visible {
        out.push_str(&format!(" @visible(when: {})", expr_text(v)));
    }
    if let Some(d) = &f.derived {
        out.push_str(&format!(" derived {}", expr_text(d)));
    }
    if let Some(d) = &f.default {
        out.push_str(&format!(" = {}", literal(d)));
    }
    out
}

pub(super) fn constraints(c: &Constraints) -> String {
    let mut out = String::new();
    if let Some(v) = c.min {
        out.push_str(&format!(" @min({v})"));
    }
    if let Some(v) = c.max {
        out.push_str(&format!(" @max({v})"));
    }
    match (c.min_len, c.max_len) {
        (Some(a), Some(b)) => out.push_str(&format!(" @length(min: {a}, max: {b})")),
        (Some(a), None) => out.push_str(&format!(" @length(min: {a})")),
        (None, Some(b)) => out.push_str(&format!(" @length(max: {b})")),
        (None, None) => {}
    }
    if let Some(p) = &c.pattern {
        out.push_str(&format!(" @pattern({p:?})"));
    }
    if let Some(f) = c.format {
        let name = match f {
            StringFormat::Email => "email",
            StringFormat::Uri => "uri",
            StringFormat::Hostname => "hostname",
            StringFormat::Ipv4 => "ipv4",
            StringFormat::Ipv6 => "ipv6",
        };
        out.push_str(&format!(" @format({name})"));
    }
    out
}

fn literal(l: &Literal) -> String {
    match l {
        Literal::String(s) => format!("{s:?}"),
        Literal::Int(n) => n.to_string(),
        Literal::Float(n) => n.to_string(),
        Literal::Bool(b) => b.to_string(),
        Literal::Null => "null".to_string(),
        Literal::EnumVariant { name, .. } => format!(".{name}"),
        Literal::EmptyList => "[]".to_string(),
    }
}

fn invariants(rules: &[Rule]) -> Vec<String> {
    rules
        .iter()
        .map(|r| {
            format!(
                "rule {}: {}{}{}",
                r.name,
                expr_text(&r.expr),
                message(r.message.as_deref()),
                gates(r.flag.as_deref(), r.is_audited())
            )
        })
        .collect()
}

fn variants(e: &Enum) -> String {
    let all: Vec<String> = e
        .variants
        .iter()
        .map(|v| match v.wire == v.name {
            true => v.name.clone(),
            false => format!("{} = {:?}", v.name, v.wire),
        })
        .collect();
    format!("{{ {} }}", all.join(", "))
}

fn flows(ir: &Ir, home: PackageId, e: &Enum) -> Vec<String> {
    let mut out: Vec<String> = e.flows.iter().map(|f| flow(ir, home, f)).collect();
    if !e.finals.is_empty() {
        out.push(format!("final {}", e.finals.join(", ")));
    }
    out
}

fn flow(ir: &Ir, home: PackageId, f: &Flow) -> String {
    let after = f
        .after_ms
        .as_deref()
        .map_or(String::new(), |ms| format!(" after {ms}ms"));
    let emits = f.emits.map_or(String::new(), |e| {
        format!(" emits {}", decl_name(ir, home, e))
    });
    let flag = gates(f.flag.as_deref(), false);
    format!("flow {} -> {}{after}{emits}{flag}", f.from, f.to)
}

pub(super) fn policies(ir: &Ir, package: PackageId) -> Vec<PolicyContext> {
    ir.policies
        .iter()
        .filter(|p| p.package == package)
        .map(|p| {
            let params: Vec<String> = p
                .params
                .iter()
                .map(|x| format!("{}: {}", x.name, type_text(ir, package, &x.ty)))
                .collect();
            let clause = |c: &veld_ir::PolicyClause| {
                let word = match c.effect {
                    PolicyEffect::Permit => "permit",
                    PolicyEffect::Forbid => "forbid",
                };
                format!(
                    "{word} when {}{}{}",
                    expr_text(&c.expr),
                    message(c.message.as_deref()),
                    gates(c.flag.as_deref(), false)
                )
            };
            PolicyContext {
                signature: format!("{}({})", p.name, params.join(", ")),
                clauses: p.clauses.iter().map(clause).collect(),
            }
        })
        .collect()
}

pub(super) fn channels(ir: &Ir, package: PackageId) -> Vec<ChannelContext> {
    ir.channels
        .iter()
        .filter(|c| c.package == package)
        .map(|c| ChannelContext {
            name: c.name.clone(),
            topic: c.topic.clone(),
            events: c
                .events
                .iter()
                .map(|e| decl_name(ir, package, *e))
                .collect(),
        })
        .collect()
}

/// `BookingEvents`, or `bookings:BookingEvents` for a channel of another package.
pub(super) fn channel_name(ir: &Ir, home: PackageId, id: ChannelId) -> String {
    let c = ir.channel(id);
    if c.package == home {
        c.name.clone()
    } else {
        format!("{}:{}", ir.package(c.package).name, c.name)
    }
}
