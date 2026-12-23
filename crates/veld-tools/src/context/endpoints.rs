//! Services and endpoints of the compact contract.

use veld_ir::{
    Auth, AuthKind, Binding, Endpoint, EndpointRules, EndpointTransition, Expr, Ir, PackageId,
    Param, Service, Step,
};

use super::decls::{channel_name, constraints};
use super::{
    EndpointContext, ErrorContext, ServiceContext, brief, decl_name, gates, message, type_text,
};
use crate::diff::expr_text::expr_text_as;

pub(super) fn service(ir: &Ir, s: &Service) -> ServiceContext {
    let home = s.package;
    ServiceContext {
        name: s.name.clone(),
        prefix: s.prefix.clone(),
        auth: auth(&s.auth),
        principal: s
            .principal
            .as_ref()
            .map(|p| format!("{}: {}", p.name, decl_name(ir, home, p.decl))),
        docs: brief(s.docs.as_deref()),
        publishes: s
            .published_channels()
            .map(|c| channel_name(ir, home, c))
            .collect(),
        subscribes: s
            .subscriptions
            .iter()
            .map(|x| {
                let on: Vec<String> = x
                    .handlers
                    .iter()
                    .map(|h| format!("{} -> {}", decl_name(ir, home, h.event), h.name))
                    .collect();
                format!(
                    "{} (group {}): {}",
                    channel_name(ir, home, x.channel),
                    x.group,
                    on.join(", ")
                )
            })
            .collect(),
        endpoints: s.endpoints.iter().map(|e| endpoint(ir, s, e)).collect(),
    }
}

fn auth(a: &Auth) -> String {
    match a.kind {
        AuthKind::None => "none".to_string(),
        AuthKind::Bearer => "bearer".to_string(),
        AuthKind::Basic => "basic".to_string(),
        AuthKind::ApiKey => format!("apiKey({})", a.header.as_deref().unwrap_or("X-Api-Key")),
    }
}

fn endpoint(ir: &Ir, s: &Service, e: &Endpoint) -> EndpointContext {
    let home = s.package;
    let stream = if e.success.stream { "stream " } else { "" };
    let ty = e.success.ty.as_ref().map_or(String::new(), |t| {
        format!(" {stream}{}", type_text(ir, home, t))
    });
    EndpointContext {
        name: e.name.clone(),
        method: e.method.as_str().to_string(),
        path: e.path.clone(),
        params: e.params.iter().map(|p| param(ir, home, p)).collect(),
        success: format!("{}{ty}", e.success.status),
        errors: e
            .errors
            .iter()
            .map(|x| ErrorContext {
                name: decl_name(ir, home, x.decl),
                status: x.status,
            })
            .collect(),
        auth: auth(&e.auth),
        marks: marks(e),
        rules: statements(ir, s, &e.rules),
        examples: ir
            .examples
            .iter()
            .filter(|x| x.service == Some(s.id) && x.endpoint == e.name)
            .map(|x| x.name.clone())
            .collect(),
        docs: brief(e.docs.as_deref()),
        file: e.origin.file.clone(),
        line: e.origin.line,
    }
}

fn param(ir: &Ir, home: PackageId, p: &Param) -> String {
    let optional = if p.optional { "?" } else { "" };
    let stream = if p.stream { "stream " } else { "" };
    let from = match p.binding {
        Binding::Header => format!(" @header({:?}) ", p.header.as_deref().unwrap_or(&p.name)),
        Binding::Query => "@query ".to_string(),
        Binding::Path | Binding::QueryObject | Binding::Body => String::new(),
    };
    format!(
        "{}{}{optional}: {stream}{}{}",
        from.trim_start(),
        p.name,
        type_text(ir, home, &p.ty),
        constraints(&p.constraints)
    )
}

fn marks(e: &Endpoint) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(why) = &e.deprecated {
        out.push(format!("@deprecated({why:?})"));
    }
    if let Some(i) = &e.idempotency {
        let optional = if i.required { "" } else { ", optional" };
        out.push(format!("@idempotent({}{optional})", i.header));
    }
    if let Some(ms) = &e.timeout_ms {
        out.push(format!("@timeout({ms}ms)"));
    }
    if let Some(l) = &e.limit {
        let (per, by) = (l.per.word(), l.by.word());
        out.push(format!("@limit({} per {per} by {by})", l.count));
    }
    if e.audited {
        out.push("@audited".to_string());
    }
    if e.agent_hidden {
        out.push("@agent(hidden)".to_string());
    }
    if e.saga.is_some() {
        out.push("saga".to_string());
    }
    out
}

fn path(steps: &[Step]) -> String {
    let names: Vec<&str> = steps.iter().map(|s| s.name.as_str()).collect();
    names.join(".")
}

fn transition(ir: &Ir, home: PackageId, t: &EndpointTransition) -> String {
    let since = match t.is_timed() {
        true => format!(" since {}", path(&t.since)),
        false => String::new(),
    };
    let emits: Vec<String> = t
        .emits
        .iter()
        .map(|e| decl_name(ir, home, e.event))
        .collect();
    let emits = match emits.is_empty() {
        true => String::new(),
        false => format!(" emits {}", emits.join(", ")),
    };
    format!(
        "transition {}.{}: {} -> {}{since}{emits}",
        t.fact,
        path(&t.steps),
        t.from.join(", "),
        t.to
    )
}

/// The block of an endpoint in the order a server runs it: load, authorise, move, check, promise.
fn statements(ir: &Ir, s: &Service, r: &EndpointRules) -> Vec<String> {
    let home = s.package;
    let caller = s.principal.as_ref().map_or("principal", |p| &p.name);
    let expr_text = |e: &Expr| expr_text_as(e, caller);
    let mut out = Vec::new();
    for f in &r.facts {
        let key = f
            .key
            .as_ref()
            .map_or(String::new(), |k| format!(" = {}", expr_text(k)));
        let optional = if f.optional { "?" } else { "" };
        let ty = type_text(ir, home, &f.ty);
        out.push(format!("fact {}{optional}: {ty}{key}", f.name));
    }
    if let Some(v) = &r.version {
        out.push(format!("If-Match on {}.{}", v.fact, v.field));
    }
    for a in &r.allows {
        let args: Vec<String> = a.args.iter().map(expr_text).collect();
        let policy = &ir.policy(a.policy).name;
        out.push(format!("allow {policy}({})", args.join(", ")));
    }
    out.extend(r.transition.iter().map(|t| transition(ir, home, t)));
    for q in &r.requires {
        let error = q.else_error.as_ref().map_or(String::new(), |e| {
            format!(" else {}", decl_name(ir, home, e.decl))
        });
        out.push(format!(
            "require {}{}{error}{}{}",
            name(q.name.as_deref()),
            expr_text(&q.expr),
            message(q.message.as_deref()),
            gates(q.flag.as_deref(), q.rollout.is_some())
        ));
    }
    for e in &r.ensures {
        out.push(format!(
            "ensure {}{}{}{}",
            name(e.name.as_deref()),
            expr_text(&e.expr),
            message(e.message.as_deref()),
            gates(e.flag.as_deref(), e.rollout.is_some())
        ));
    }
    out
}

fn name(n: Option<&str>) -> String {
    n.map_or(String::new(), |n| format!("{n}: "))
}
