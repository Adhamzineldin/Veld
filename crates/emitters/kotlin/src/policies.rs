//! Policies as functions, and `can<Endpoint>` (`spec/rules.md` sections 11.2 and 11.6): what an app
//! asks to show or hide a button. The server decides.

use std::collections::BTreeMap;

use veld_codegen::{CodeWriter, GenDiagnostic, naming, print_expr};
use veld_ir::{
    DeclKind, Endpoint, Enum, Expr, ExprKind, PackageId, Policy, PolicyClause, PolicyEffect, Root,
    Service, Type,
};

use crate::expr::KotlinExpr;
use crate::names::{call, kdoc, kt_str, property, quoted, unique, writer};
use crate::tree::{FileCtx, Tree};
use crate::types::codec;

/// The policies the services use, by the package that declares them.
#[must_use]
pub fn used(tree: &Tree<'_>) -> BTreeMap<PackageId, Vec<usize>> {
    let mut out: BTreeMap<PackageId, Vec<usize>> = BTreeMap::new();
    for ep in tree.endpoints() {
        for a in &ep.rules.allows {
            let Some(p) = tree.ir.policies.get(a.policy.index()) else {
                continue;
            };
            let of = out.entry(p.package).or_default();
            if !of.contains(&a.policy.index()) {
                of.push(a.policy.index());
            }
        }
    }
    out.values_mut().for_each(|v| v.sort_unstable());
    out
}

fn function(p: &Policy) -> String {
    quoted(&naming::camel(&p.name))
}

/// The body of `Policies.kt` of one package.
pub fn emit(fc: &mut FileCtx<'_, '_>, policies: &[usize]) -> Result<String, Vec<GenDiagnostic>> {
    let mut w = writer();
    let mut problems = Vec::new();
    let ir = fc.tree.ir;
    for p in policies.iter().filter_map(|i| ir.policies.get(*i)) {
        w.blank();
        policy(&mut w, fc, p, &mut problems);
    }
    if problems.is_empty() {
        Ok(w.finish())
    } else {
        Err(problems)
    }
}

/// What a function takes besides the values it decides on.
#[derive(Debug, Clone, Copy)]
struct Context {
    now: bool,
    flags: bool,
}

impl Context {
    fn of(p: &Policy) -> Self {
        Self {
            now: p.clauses.iter().any(|c| reads_now(&c.expr)),
            flags: p.clauses.iter().any(|c| c.flag.is_some()),
        }
    }

    /// The parameters of a public function.
    fn public(self, fc: &mut FileCtx<'_, '_>) -> Vec<String> {
        let mut out = Vec::new();
        if self.now {
            let instant = fc.name("java.time.Instant");
            out.push(format!("now: {instant} = {instant}.now()"));
        }
        if self.flags {
            let (string, boolean) = (fc.kt("String"), fc.kt("Boolean"));
            out.push(format!("flags: (({string}) -> {boolean})? = null"));
        }
        out
    }

    /// The arguments for the internal function, given a public function's `now` and `flags`.
    fn forward(self) -> Vec<String> {
        let now = self.now.then(|| "now.toEpochMilli()".to_string());
        now.into_iter()
            .chain(self.flags.then(|| "flags".to_string()))
            .collect()
    }

    fn docs(self) -> String {
        if self.flags {
            " [flags] answers the feature flags; without it a flagged `permit` is off and a flagged `forbid` is on.".to_string()
        } else {
            String::new()
        }
    }
}

fn reads_now(e: &Expr) -> bool {
    match &e.e {
        ExprKind::Now(_) => true,
        ExprKind::Lit(_) | ExprKind::Path(_) | ExprKind::Has(_) => false,
        ExprKind::Not(x) | ExprKind::Neg(x) | ExprKind::Widen(x) | ExprKind::Old(x) => reads_now(x),
        ExprKind::Bin(b) => reads_now(&b.l) || reads_now(&b.r),
        ExprKind::Call(c) => c.args.iter().any(reads_now),
        ExprKind::List(items) => items.iter().any(reads_now),
        ExprKind::Quant(q) => reads_now(&q.list) || reads_now(&q.body),
    }
}

/// Parameter names that leave `now` and `flags` to the function.
fn inputs(names: Vec<String>) -> Vec<String> {
    let mut all = vec!["now".to_string(), "flags".to_string()];
    all.extend(names);
    unique(all).split_off(2)
}

/// A policy with the names its functions use.
struct Named<'p> {
    policy: &'p Policy,
    /// The Kotlin names of the parameters, in order.
    params: Vec<String>,
    context: Context,
}

impl<'p> Named<'p> {
    fn of(policy: &'p Policy) -> Self {
        Self {
            policy,
            params: inputs(policy.params.iter().map(|x| property(&x.name)).collect()),
            context: Context::of(policy),
        }
    }

    /// The name of a function that belongs to the policy: `canEditVerdict`.
    fn function(&self, suffix: &str) -> String {
        format!("{}{suffix}", function(self.policy).trim_matches('`'))
    }
}

/// The three functions of a policy: `canEdit`, `canEditVerdict` and `canEditRule`.
fn policy(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    p: &Policy,
    problems: &mut Vec<GenDiagnostic>,
) {
    let named = Named::of(p);
    let mut typed: Vec<String> = Vec::new();
    let mut views: Vec<String> = Vec::new();
    for (x, id) in p.params.iter().zip(&named.params) {
        typed.push(format!("{id}: {}", fc.ty(&x.ty)));
        let (value, c) = (fc.rt("RuleValue"), codec(fc, &x.ty));
        views.push(format!("{value}.of({c}, {id})"));
    }
    typed.extend(named.context.public(fc));
    views.extend(named.context.forward());
    permitted(w, fc, &named, &typed);
    w.blank();
    verdict(w, fc, &named, &typed, &views);
    w.blank();
    rule(w, fc, &named, problems);
}

/// `public fun canEdit(...): Boolean`.
fn permitted(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, named: &Named<'_>, typed: &[String]) {
    let boolean = fc.kt("Boolean");
    let p = named.policy;
    let docs = p
        .docs
        .clone()
        .unwrap_or_else(|| format!("The policy `{}`.", p.name));
    let docs = format!(
        "{}\n\nWhether the policy permits.{}",
        docs.trim(),
        named.context.docs()
    );
    kdoc(w, Some(&docs));
    overloads(w, named.context);
    let head = format!("public fun {}", function(p));
    call(w, &head, typed, &format!(": {boolean} ="));
    let mut passed = named.params.clone();
    passed.extend(named.context.now.then(|| "now".to_string()));
    passed.extend(named.context.flags.then(|| "flags".to_string()));
    w.indent();
    w.line(format!(
        "{}({}).permitted",
        named.function("Verdict"),
        passed.join(", ")
    ));
    w.dedent();
}

/// `public fun canEditVerdict(...): PolicyVerdict`. `views` are its values in wire form.
fn verdict(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    named: &Named<'_>,
    typed: &[String],
    views: &[String],
) {
    let verdict = fc.rt("PolicyVerdict");
    let docs = format!(
        "Like [{}], with the message of the `forbid` that said no.",
        named.function("")
    );
    kdoc(w, Some(&docs));
    overloads(w, named.context);
    let head = format!("public fun {}", named.function("Verdict"));
    call(w, &head, typed, &format!(": {verdict} ="));
    w.indent();
    call(w, &named.function("Rule"), views, "");
    w.dedent();
}

/// Java sees a function without the arguments that have a default.
fn overloads(w: &mut CodeWriter, context: Context) {
    if context.now || context.flags {
        w.line("@JvmOverloads");
    }
}

/// `internal fun canEditRule(...)`: the clauses over wire values, for the two functions above and for
/// `can<Endpoint>`.
fn rule(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    named: &Named<'_>,
    problems: &mut Vec<GenDiagnostic>,
) {
    let Named {
        policy: p,
        params: names,
        context,
    } = named;
    let (value, verdict, policies) = (
        fc.rt("RuleValue"),
        fc.rt("PolicyVerdict"),
        fc.rt("Policies"),
    );
    let mut params: Vec<String> = names.iter().map(|n| format!("{n}: {value}")).collect();
    if context.now {
        params.push(format!("now: {}", fc.kt("Long")));
    }
    if context.flags {
        params.push(format!(
            "flags: (({}) -> {})?",
            fc.kt("String"),
            fc.kt("Boolean")
        ));
    }
    let roots = p
        .params
        .iter()
        .zip(names)
        .map(|(x, id)| (Root::Param(x.name.clone()), id.clone()))
        .collect();
    let mut printer = KotlinExpr::with_roots(fc, roots, Some("now".to_string()));
    let bodies: Vec<String> = p
        .clauses
        .iter()
        .map(|c| print_expr(&mut printer, &c.expr).code)
        .collect();
    for what in printer.unsupported() {
        let text = format!(
            "policy `{}` uses {what}, which generator `kotlin` cannot decide",
            p.name
        );
        let mut diag = GenDiagnostic::new("E0801", text);
        diag.origin = Some(p.origin.clone());
        problems.push(diag);
    }
    let head = format!("internal fun {}", named.function("Rule"));
    call(
        w,
        &head,
        &params,
        &format!(": {verdict} = {policies}.decide("),
    );
    w.indent();
    clauses(w, fc, p, &bodies);
    w.close_with(")");
}

fn clauses(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, p: &Policy, bodies: &[String]) {
    let (policies, rules) = (fc.rt("Policies"), fc.rt("Rules"));
    let ir = fc.tree.ir;
    let mut forbids = Vec::new();
    let mut permits = Vec::new();
    for (c, body) in p.clauses.iter().zip(bodies) {
        let body = guarded(c, body, &rules);
        if c.effect == PolicyEffect::Permit {
            permits.push(format!("{{ {body} }}"));
            continue;
        }
        // The key counts every `forbid` of the policy, from 1 (`spec/platform.md` section 22).
        let key = c
            .message
            .as_ref()
            .and_then(|_| ir.violation_key(&p.id, Some(forbids.len() + 1)));
        let text = |t: Option<&String>| t.map_or_else(|| "null".to_string(), |t| kt_str(t));
        forbids.push(format!(
            "{policies}.Forbid({}, {}) {{ {body} }}",
            text(c.message.as_ref()),
            text(key.as_ref())
        ));
    }
    for (name, items) in [("forbid", forbids), ("permit", permits)] {
        if items.is_empty() {
            w.line(format!("{name} = emptyList(),"));
            continue;
        }
        w.open_with(format!("{name} = listOf"), "(");
        for item in items {
            w.line(format!("{item},"));
        }
        w.close_with("),");
    }
}

/// A flagged `permit` grants, so it is off when nobody can tell; a flagged `forbid` is on.
fn guarded(c: &PolicyClause, body: &str, rules: &str) -> String {
    let when_failed = c.effect == PolicyEffect::Forbid;
    match &c.flag {
        Some(f) => format!(
            "{rules}.flag(flags, {}, whenFailed = {when_failed}) && ({body})",
            kt_str(f)
        ),
        None => body.to_string(),
    }
}

/// Whether the endpoint has something `can<Endpoint>` can answer.
#[must_use]
pub fn can_wanted(ep: &Endpoint) -> bool {
    !ep.rules.allows.is_empty() || ep.rules.transition.is_some()
}

/// The roots an expression reads.
fn roots_of(e: &Expr, out: &mut Vec<Root>) {
    match &e.e {
        ExprKind::Lit(_) | ExprKind::Now(_) => {}
        ExprKind::Path(p) | ExprKind::Has(p) => {
            if !out.contains(&p.root) {
                out.push(p.root.clone());
            }
        }
        ExprKind::Not(x) | ExprKind::Neg(x) | ExprKind::Widen(x) | ExprKind::Old(x) => {
            roots_of(x, out);
        }
        ExprKind::Bin(b) => {
            roots_of(&b.l, out);
            roots_of(&b.r, out);
        }
        ExprKind::Call(c) => c.args.iter().for_each(|a| roots_of(a, out)),
        ExprKind::List(items) => items.iter().for_each(|a| roots_of(a, out)),
        ExprKind::Quant(q) => {
            roots_of(&q.list, out);
            roots_of(&q.body, out);
        }
    }
}

/// One argument of `can<Endpoint>`.
struct Input {
    root: Root,
    name: String,
    ty: Type,
    optional: bool,
}

/// The facts, the principal and the parameters the conditions read, in that order.
fn can_inputs(svc: &Service, ep: &Endpoint) -> Vec<Input> {
    let mut read = Vec::new();
    for a in &ep.rules.allows {
        a.args.iter().for_each(|e| roots_of(e, &mut read));
    }
    read.extend(
        ep.rules
            .transition
            .iter()
            .map(|t| Root::Fact(t.fact.clone())),
    );
    let facts = ep.rules.facts.iter().map(|f| Input {
        root: Root::Fact(f.name.clone()),
        name: property(&f.name),
        ty: f.ty.clone(),
        optional: f.optional,
    });
    let principal = svc.principal.iter().map(|p| Input {
        root: Root::Principal,
        name: property(&p.name),
        ty: Type::Decl(p.decl),
        optional: false,
    });
    let params = ep.params.iter().filter(|p| !p.stream).map(|p| Input {
        root: Root::Param(p.name.clone()),
        name: property(&p.name),
        ty: p.ty.clone(),
        optional: p.optional,
    });
    let mut out: Vec<Input> = facts
        .chain(principal)
        .chain(params)
        .filter(|i| read.contains(&i.root))
        .collect();
    let names = inputs(out.iter().map(|i| i.name.clone()).collect());
    for (i, name) in out.iter_mut().zip(names) {
        i.name = name;
    }
    out
}

/// `can<Endpoint>`: whether the policies and the state let a call pass.
pub fn write_can(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    (svc, ep, name): (&Service, &Endpoint, &str),
) -> Result<(), Vec<GenDiagnostic>> {
    let inputs = can_inputs(svc, ep);
    let ir = fc.tree.ir;
    let policies: Vec<&Policy> = ep
        .rules
        .allows
        .iter()
        .filter_map(|a| ir.policies.get(a.policy.index()))
        .collect();
    let context = Context {
        now: policies.iter().any(|p| Context::of(p).now)
            || ep.rules.allows.iter().any(|a| a.args.iter().any(reads_now)),
        flags: policies.iter().any(|p| Context::of(p).flags) || flagged_edge(fc.tree, ep),
    };
    let mut params: Vec<String> = Vec::new();
    for i in &inputs {
        let ty = fc.ty(&i.ty);
        params.push(format!(
            "{}: {ty}{}",
            i.name,
            if i.optional { "?" } else { "" }
        ));
    }
    params.extend(context.public(fc));
    let conditions = conditions(fc, (svc, ep), &inputs)?;
    let (boolean, kit, value) = (fc.kt("Boolean"), fc.rt("Policies"), fc.rt("RuleValue"));
    kdoc(
        w,
        Some(&format!(
            "Whether the server would let a call of `{}` past the policies and the state, for these values. It sends nothing: use it to show or hide a button.{}",
            ep.name,
            context.docs()
        )),
    );
    w.line("@JvmStatic");
    overloads(w, context);
    call(
        w,
        &format!("public fun {name}"),
        &params,
        &format!(": {boolean} = {kit}.allowed {{"),
    );
    w.indent();
    for i in &inputs {
        let c = codec(fc, &i.ty);
        w.line(format!(
            "val {} = {value}.of({c}, {})",
            view(&i.name),
            i.name
        ));
    }
    w.line(conditions.join(" &&\n    "));
    w.close();
    Ok(())
}

fn view(name: &str) -> String {
    format!("{}Value", name.trim_matches('`'))
}

fn conditions(
    fc: &mut FileCtx<'_, '_>,
    (svc, ep): (&Service, &Endpoint),
    inputs: &[Input],
) -> Result<Vec<String>, Vec<GenDiagnostic>> {
    let mut out = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    let roots: Vec<(Root, String)> = inputs
        .iter()
        .map(|i| (i.root.clone(), view(&i.name)))
        .collect();
    let ir = fc.tree.ir;
    for a in &ep.rules.allows {
        let Some(p) = ir.policies.get(a.policy.index()) else {
            continue;
        };
        let mut args = Vec::new();
        for e in &a.args {
            let now = Some("now.toEpochMilli()".to_string());
            let mut printer = KotlinExpr::with_roots(fc, roots.clone(), now);
            args.push(printer.argument(e));
            problems.extend(printer.unsupported().iter().cloned());
        }
        args.extend(Context::of(p).forward());
        let package = fc.tree.package(p.package);
        let name = format!("{}Rule", function(p).trim_matches('`'));
        let name = fc.name(&format!("{package}.{name}"));
        out.push(format!("{name}({}).permitted", args.join(", ")));
    }
    match transition(fc, ep, &roots) {
        Ok(Some(condition)) => out.push(condition),
        Ok(None) => {}
        Err(what) => problems.push(what),
    }
    if problems.is_empty() {
        return Ok(out);
    }
    let diag = |what: &String| {
        let text = format!(
            "`{}.{}` uses {what}, which generator `kotlin` cannot decide",
            svc.name, ep.name
        );
        let mut diag = GenDiagnostic::new("E0801", text);
        diag.origin = ep.rules.first_origin().cloned();
        diag
    };
    Err(problems.iter().map(diag).collect())
}

/// The state of the fact is one the transition may leave. A timed edge is not timed here: the
/// server knows since when.
fn transition(
    fc: &mut FileCtx<'_, '_>,
    ep: &Endpoint,
    roots: &[(Root, String)],
) -> Result<Option<String>, String> {
    let Some(t) = &ep.rules.transition else {
        return Ok(None);
    };
    let DeclKind::Enum(machine) = &fc.tree.ir.decl(t.decl).kind else {
        return Err("a transition of something that is not an enum".to_string());
    };
    let fact = Root::Fact(t.fact.clone());
    let optional = ep
        .rules
        .facts
        .iter()
        .any(|f| f.name == t.fact && f.optional);
    let Some((_, code)) = roots.iter().find(|(r, _)| *r == fact).filter(|_| !optional) else {
        return Err("a transition on an optional fact".to_string());
    };
    let steps: String = t
        .steps
        .iter()
        .map(|s| format!("[{}]", kt_str(&s.wire)))
        .collect();
    let state = format!("{code}{steps}.string");
    let (open, flagged) = sources(machine, &t.from, &t.to);
    let rules = if flagged.is_empty() {
        String::new()
    } else {
        fc.rt("Rules")
    };
    let mut entry = |variant: &str| {
        let entry = crate::models::enum_entry(fc, t.decl, variant).unwrap_or_default();
        format!("{entry}.wire")
    };
    let mut conditions = Vec::new();
    if !open.is_empty() {
        let states: Vec<String> = open.iter().map(|v| entry(v)).collect();
        conditions.push(format!("{state} in listOf({})", states.join(", ")));
    }
    for (from, flag) in flagged {
        conditions.push(format!(
            "({state} == {} && {rules}.flag(flags, {}, whenFailed = false))",
            entry(&from),
            kt_str(&flag)
        ));
    }
    Ok(Some(match conditions.len() {
        0 => "false".to_string(),
        1 => conditions.remove(0),
        _ => format!("({})", conditions.join(" || ")),
    }))
}

/// The states with an edge to `to`: the ones that are always open, and the ones behind a flag.
fn sources(machine: &Enum, from: &[String], to: &str) -> (Vec<String>, Vec<(String, String)>) {
    let mut open = Vec::new();
    let mut flagged = Vec::new();
    for state in from {
        let edge = machine
            .flows
            .iter()
            .find(|f| &f.from == state && f.to == to);
        match edge.and_then(|f| f.flag.clone()) {
            Some(flag) => flagged.push((state.clone(), flag)),
            None => open.push(state.clone()),
        }
    }
    (open, flagged)
}

fn flagged_edge(tree: &Tree<'_>, ep: &Endpoint) -> bool {
    ep.rules.transition.as_ref().is_some_and(|t| {
        matches!(&tree.ir.decl(t.decl).kind, DeclKind::Enum(m) if !sources(m, &t.from, &t.to).1.is_empty())
    })
}
