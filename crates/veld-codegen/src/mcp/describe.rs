//! What an agent reads about a tool: the documentation of the endpoint, what it returns, the
//! rules the server enforces and the errors it can answer, in plain text.

use std::fmt::Write as _;

use veld_ir::{
    AuthKind, Decl, DeclKind, Endpoint, EndpointAllow, EndpointRequire, EndpointTransition, Expr,
    ExprKind, ExprLit, Ir, PolicyClause, PolicyEffect, Service, Type,
};

use crate::expr_text::expr_text_as;

pub(super) fn endpoint(ir: &Ir, s: &Service, e: &Endpoint) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.extend(text(e.docs.as_deref()));
    if let Some(why) = &e.deprecated {
        parts.push(format!("Deprecated: {why}"));
    }
    parts.push(returns(ir, e));
    let rules = rules(ir, s, e);
    if !rules.is_empty() {
        parts.push(list("The server enforces:", &rules));
    }
    let errors: Vec<String> = e
        .errors
        .iter()
        .filter(|x| !matches!(x.status, 401 | 500))
        .map(|x| {
            let d = ir.decl(x.decl);
            let docs = text(d.docs.as_deref()).map_or(String::new(), |t| format!(": {t}"));
            format!("{} ({}){docs}", d.name, x.status)
        })
        .collect();
    if !errors.is_empty() {
        parts.push(list("Errors:", &errors));
    }
    parts.join("\n\n")
}

/// The documentation of a declaration and the invariants a value must keep.
pub(super) fn declaration(d: &Decl) -> Option<String> {
    let rules: Vec<String> = d
        .rules()
        .iter()
        .filter(|r| !r.is_audited())
        .map(|r| {
            rule(
                r.message.as_deref(),
                &r.expr,
                "principal",
                r.flag.as_deref(),
            )
        })
        .collect();
    let mut parts: Vec<String> = text(d.docs.as_deref()).into_iter().collect();
    if !rules.is_empty() {
        parts.push(list("Must hold:", &rules));
    }
    if let DeclKind::Enum(e) = &d.kind {
        let documented: Vec<String> = e
            .variants
            .iter()
            .filter_map(|v| Some(format!("{}: {}", v.wire, text(v.docs.as_deref())?)))
            .collect();
        if !documented.is_empty() {
            parts.push(list("Values:", &documented));
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

fn text(docs: Option<&str>) -> Option<String> {
    docs.map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

fn list(title: &str, items: &[String]) -> String {
    let mut out = title.to_string();
    for item in items {
        // A line break would end the item.
        let _ = write!(out, "\n- {}", item.replace('\n', " "));
    }
    out
}

fn returns(ir: &Ir, e: &Endpoint) -> String {
    let what = e.success.ty.as_ref().map_or_else(
        || "Returns nothing.".to_string(),
        |t| format!("Returns {}.", type_text(ir, t)),
    );
    let who = match e.auth.kind {
        AuthKind::None => " Needs no sign-in.",
        AuthKind::Bearer | AuthKind::Basic | AuthKind::ApiKey => " Acts as the signed-in caller.",
    };
    format!("{what}{who}")
}

fn type_text(ir: &Ir, t: &Type) -> String {
    match t {
        Type::Scalar(s) => s.name().to_string(),
        Type::List(t) => format!("a list of {}", type_text(ir, t)),
        Type::Map(t) => format!("a map of {}", type_text(ir, t)),
        Type::Page(t) => format!("a page of {}", type_text(ir, t)),
        Type::Decl(id) => ir.decl(*id).name.clone(),
    }
}

/// `message (expression)`, or the expression alone.
fn rule(message: Option<&str>, e: &Expr, caller: &str, flag: Option<&str>) -> String {
    let code = format!("`{}`", expr_text_as(e, caller));
    let said = message.map_or_else(|| code.clone(), |m| format!("{m} ({code})"));
    format!("{said}{}", gate(flag))
}

fn gate(flag: Option<&str>) -> String {
    flag.map_or(String::new(), |f| format!(", while the flag `{f}` is on"))
}

/// The rules in the order the server runs them. An audited rule refuses nothing, so it is not
/// here, and neither is an `ensure`, which binds the server and not the caller.
fn rules(ir: &Ir, s: &Service, e: &Endpoint) -> Vec<String> {
    let caller = s.principal.as_ref().map_or("principal", |p| &p.name);
    let r = &e.rules;
    let mut out = Vec::new();
    for f in &r.facts {
        let by = f.key.as_ref().map_or(String::new(), |k| {
            format!(", found by `{}`", expr_text_as(k, caller))
        });
        let ty = type_text(ir, &f.ty);
        out.push(format!("`{}` is the {ty} the server loads{by}", f.name));
    }
    if let Some(l) = &e.limit {
        let (n, per, by) = (l.count, l.per.word(), l.by.word());
        out.push(format!("At most {n} calls per {per} for each {by}"));
    }
    out.extend(r.allows.iter().map(|a| policy(ir, a, caller)));
    out.extend(r.transition.as_ref().map(transition));
    out.extend(
        r.requires
            .iter()
            .filter(|q| q.rollout.is_none())
            .map(|q| require(ir, q, caller)),
    );
    out
}

fn policy(ir: &Ir, a: &EndpointAllow, caller: &str) -> String {
    let p = ir.policy(a.policy);
    let of = |effect: PolicyEffect| -> Vec<String> {
        p.clauses
            .iter()
            .filter(|c| c.effect == effect)
            .map(|c| clause(c, caller))
            .collect()
    };
    let (permits, forbids) = (of(PolicyEffect::Permit), of(PolicyEffect::Forbid));
    let mut out = format!("Policy {}", p.name);
    if let Some(docs) = text(p.docs.as_deref()) {
        let _ = write!(out, " ({docs})");
    }
    let _ = write!(out, ": allowed {}", permits.join(", or "));
    if !forbids.is_empty() {
        let _ = write!(out, "; never {}", forbids.join(", or "));
    }
    out.push_str(". Otherwise Forbidden");
    let args: Vec<String> = p
        .params
        .iter()
        .zip(&a.args)
        .map(|(param, arg)| (&param.name, expr_text_as(arg, caller)))
        .filter(|(param, arg)| *param != arg)
        .map(|(param, arg)| format!("`{param}` is `{arg}`"))
        .collect();
    if !args.is_empty() {
        let _ = write!(out, ". Here {}", args.join(" and "));
    }
    out
}

/// The condition of a clause, then what a caller is told: `user.suspended` (A suspended account
/// cannot book).
fn clause(c: &PolicyClause, caller: &str) -> String {
    let condition = match &c.expr.e {
        ExprKind::Lit(ExprLit::Bool(true)) => "always".to_string(),
        ExprKind::Lit(_)
        | ExprKind::Path(_)
        | ExprKind::Now(_)
        | ExprKind::Not(_)
        | ExprKind::Neg(_)
        | ExprKind::Bin(_)
        | ExprKind::Has(_)
        | ExprKind::Call(_)
        | ExprKind::Quant(_)
        | ExprKind::List(_)
        | ExprKind::Widen(_)
        | ExprKind::Old(_) => format!("when `{}`", expr_text_as(&c.expr, caller)),
    };
    let said = text(c.message.as_deref()).map_or(String::new(), |m| format!(" ({m})"));
    format!("{condition}{}{said}", gate(c.flag.as_deref()))
}

fn transition(t: &EndpointTransition) -> String {
    let steps: Vec<&str> = t.steps.iter().map(|s| s.name.as_str()).collect();
    format!(
        "Moves `{}.{}` from {} to {}. From any other state: InvalidTransition",
        t.fact,
        steps.join("."),
        t.from.join(" or "),
        t.to
    )
}

fn require(ir: &Ir, q: &EndpointRequire, caller: &str) -> String {
    let said = rule(q.message.as_deref(), &q.expr, caller, q.flag.as_deref());
    let error = q
        .else_error
        .as_ref()
        .map_or("ValidationError", |e| ir.decl(e.decl).name.as_str());
    format!("{said}. Otherwise {error}")
}
