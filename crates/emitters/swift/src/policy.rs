//! The offline decisions (`spec/rules.md` section 11): one function per policy that an `allow`
//! names, and `can<Endpoint>` for every endpoint with an `allow` or a `transition`.
//!
//! The values a policy or an endpoint block reads are the members of one `RuleObject`, so their
//! expressions print like those of an invariant.

use std::collections::{BTreeMap, BTreeSet};

use veld_codegen::{CodeWriter, GenDiagnostic};
use veld_ir::{
    DeclKind, Endpoint, EndpointTransition, Enum, Expr, ExprKind, ExprType, Ir, Literal, PackageId,
    Policy, PolicyEffect, Root, Scalar, Service, Step, Type,
};

use crate::expr::{Scope, SwiftExpr};
use crate::names;
use crate::tree::{Form, Tree};
use crate::types::{swift_type, write_fn};
use crate::util::{WIDTH, call, doc_comment, one_line, swift_str};

/// The type of the answers about feature flags.
const FLAGS: &str = "flags: ((String) -> Bool)? = nil";

/// What the generated functions call their own parameters.
const LOCALS: [&str; 5] = ["now", "flags", "values", "v", "decision"];

/// The Swift names of the policies an `allow` names, by index into `Ir.policies`.
#[derive(Debug, Default)]
pub struct Policies {
    names: BTreeMap<usize, String>,
}

impl Policies {
    #[must_use]
    pub fn new(tree: &Tree<'_>) -> Self {
        let mut used = BTreeSet::new();
        for sid in &tree.services {
            for ep in &tree.service(*sid).endpoints {
                used.extend(ep.rules.allows.iter().map(|a| a.policy.index()));
            }
        }
        // The constants of the package are members of the same namespace.
        let mut taken: BTreeSet<(PackageId, String)> = tree
            .decls
            .iter()
            .map(|d| (tree.ir.decl(*d).package, tree.short_name(*d).to_string()))
            .collect();
        let mut out = BTreeMap::new();
        for i in used {
            let Some(policy) = tree.ir.policies.get(i) else {
                continue;
            };
            let mut name = names::member(&policy.name);
            let verdict = |n: &str| format!("{}Verdict", names::bare(n));
            while taken.contains(&(policy.package, name.clone()))
                || taken.contains(&(policy.package, verdict(&name)))
                || matches!(name.as_str(), "messages" | "messageKeys")
            {
                name = format!("{}_", names::bare(&name));
            }
            taken.insert((policy.package, name.clone()));
            taken.insert((policy.package, verdict(&name)));
            out.insert(i, name);
        }
        Self { names: out }
    }
}

/// Distinct names for parameters, none of them one the function uses itself.
fn idents<'n>(all: impl Iterator<Item = &'n str>) -> Vec<String> {
    let own = LOCALS.iter().map(|l| (*l).to_string());
    let list: Vec<String> = own.chain(all.map(names::member)).collect();
    names::unique(list).split_off(LOCALS.len())
}

fn is_flagged(policy: &Policy) -> bool {
    policy.clauses.iter().any(|c| c.flag.is_some())
}

fn refuse(what: &str, why: &str, origin: &veld_ir::Origin) -> GenDiagnostic {
    let mut diag = GenDiagnostic::new(
        "E0801",
        format!("{what}: the swift generator cannot represent {why}"),
    );
    diag.origin = Some(origin.clone());
    diag
}

/// `values["booking"] = BookingsAPI.Booking.write(booking)`.
fn write_values(w: &mut CodeWriter, tree: &Tree<'_>, given: &[Given<'_>]) {
    w.line(if given.is_empty() {
        "let values = JsonObject()"
    } else {
        "var values = JsonObject()"
    });
    for g in given {
        let write = write_fn(tree, &g.ty, Form::Full);
        let value = if g.optional {
            format!("{}.map({write})", g.ident)
        } else {
            format!("{write}({})", g.ident)
        };
        w.line(format!("values[{}] = {value}", swift_str(g.name)));
    }
}

// ---------------------------------------------------------------------------
// Policies
// ---------------------------------------------------------------------------

/// Writes the policies of a package into its namespace.
pub fn write_policies(
    w: &mut CodeWriter,
    tree: &Tree<'_>,
    policies: &Policies,
    package: PackageId,
    diags: &mut Vec<GenDiagnostic>,
) {
    for (i, name) in &policies.names {
        let Some(policy) = tree.ir.policies.get(*i).filter(|p| p.package == package) else {
            continue;
        };
        w.blank();
        write_policy(w, tree, policy, name);
        w.blank();
        write_verdict(w, tree, policy, name, diags);
    }
}

/// Something a function takes and an expression reads.
struct Given<'n> {
    name: &'n str,
    ident: String,
    ty: Type,
    optional: bool,
    what: &'static str,
}

fn write_policy(w: &mut CodeWriter, tree: &Tree<'_>, policy: &Policy, name: &str) {
    let given: Vec<Given<'_>> = policy
        .params
        .iter()
        .zip(idents(policy.params.iter().map(|p| p.name.as_str())))
        .map(|(p, ident)| Given {
            name: &p.name,
            ident,
            ty: p.ty.clone(),
            optional: false,
            what: "",
        })
        .collect();
    let docs = match policy.docs.as_deref().map(str::trim_end) {
        Some(d) if !d.is_empty() => d.to_string(),
        _ => format!("The policy `{}`.", policy.name),
    };
    let flagged = is_flagged(policy);
    let mut text = format!(
        "{docs}\n\nThe verdict for these values at the instant `now`. A clause that cannot be evaluated fails\nclosed. The server decides; use this for the interface."
    );
    if flagged {
        text.push_str(
            "\n\n- Parameter flags: which feature flags are on. Without it a flagged `permit` does not count\n  and a flagged `forbid` does.",
        );
    }
    doc_comment(w, Some(&text));
    let mut params: Vec<String> = given
        .iter()
        .map(|g| {
            format!(
                "{}: {}",
                names::label(&g.ident),
                swift_type(tree, &g.ty, Form::Full)
            )
        })
        .collect();
    params.push("now: VeldInstant = .now()".into());
    if flagged {
        params.push(FLAGS.into());
    }
    call(
        w,
        1,
        &format!("public static func {name}"),
        &params,
        " -> PolicyVerdict {",
    );
    w.indent();
    write_values(w, tree, &given);
    w.line(format!(
        "return {}Verdict(RuleObject(values), now.epochMilliseconds, {})",
        names::bare(name),
        if flagged { "flags" } else { "nil" }
    ));
    w.close();
}

fn write_verdict(
    w: &mut CodeWriter,
    tree: &Tree<'_>,
    policy: &Policy,
    name: &str,
    diags: &mut Vec<GenDiagnostic>,
) {
    let scope = Scope {
        params: policy
            .params
            .iter()
            .map(|p| (p.name.clone(), p.ty.clone()))
            .collect(),
        ..Scope::default()
    };
    let mut printer = SwiftExpr::scoped(tree, scope);
    let has_messages = !tree.ir.package(policy.package).messages.is_empty();
    w.line(format!("static func {}Verdict(", names::bare(name)))
        .indent();
    w.line("_ v: RuleObject, _ now: Int64, _ flags: ((String) -> Bool)?");
    w.dedent().line(") -> PolicyVerdict {").indent();
    w.line("var decision = PolicyDecision(flags)");
    let mut forbids = 0;
    for c in &policy.clauses {
        let mut args = Vec::new();
        if c.effect == PolicyEffect::Forbid {
            forbids += 1;
            if let Some(m) = &c.message {
                args.push(swift_str(m));
                let key = tree.ir.violation_key(&policy.id, Some(forbids));
                if let Some(key) = key.filter(|_| has_messages) {
                    args.push(format!("key: {}", swift_str(&key)));
                }
            }
        }
        if let Some(flag) = &c.flag {
            args.push(format!("flag: {}", swift_str(flag)));
        }
        let effect = match c.effect {
            PolicyEffect::Permit => "permit",
            PolicyEffect::Forbid => "forbid",
        };
        let args = if args.is_empty() {
            String::new()
        } else {
            format!("({})", args.join(", "))
        };
        w.open(format!("decision.{effect}{args}"));
        w.line(printer.statement(&c.expr));
        w.close();
    }
    w.line("return decision.verdict");
    w.close();
    for why in printer.unsupported() {
        diags.push(refuse(
            &format!("policy `{}`", policy.name),
            why,
            &policy.origin,
        ));
    }
}

// ---------------------------------------------------------------------------
// can<Endpoint>
// ---------------------------------------------------------------------------

/// Whether the client has a `can` function for the endpoint.
#[must_use]
pub fn is_guarded(ep: &Endpoint) -> bool {
    !ep.rules.allows.is_empty() || ep.rules.transition.is_some()
}

/// The names an expression reads, by root.
#[derive(Default)]
struct Roots {
    params: BTreeSet<String>,
    facts: BTreeSet<String>,
    principal: bool,
}

impl Roots {
    fn add(&mut self, expr: &Expr) {
        match &expr.e {
            ExprKind::Lit(_) | ExprKind::Now(_) => {}
            ExprKind::Path(p) | ExprKind::Has(p) => match &p.root {
                Root::Param(n) => drop(self.params.insert(n.clone())),
                Root::Fact(n) => drop(self.facts.insert(n.clone())),
                Root::Principal => self.principal = true,
                Root::SelfValue | Root::Result | Root::Var(_) => {}
            },
            ExprKind::Not(x) | ExprKind::Neg(x) | ExprKind::Widen(x) | ExprKind::Old(x) => {
                self.add(x);
            }
            ExprKind::Bin(b) => {
                self.add(&b.l);
                self.add(&b.r);
            }
            ExprKind::Call(c) => c.args.iter().for_each(|a| self.add(a)),
            ExprKind::Quant(q) => {
                self.add(&q.list);
                self.add(&q.body);
            }
            ExprKind::List(items) => items.iter().for_each(|a| self.add(a)),
        }
    }
}

/// What the function takes: the facts, the principal and the parameters that are read.
fn inputs<'e>(svc: &'e Service, ep: &'e Endpoint) -> Vec<Given<'e>> {
    let mut roots = Roots::default();
    ep.rules
        .allows
        .iter()
        .flat_map(|a| &a.args)
        .for_each(|e| roots.add(e));
    if let Some(t) = &ep.rules.transition {
        roots.facts.insert(t.fact.clone());
    }
    let given = |name: &'e str, ty: Type, optional: bool, what: &'static str| Given {
        name,
        ident: String::new(),
        ty,
        optional,
        what,
    };
    let mut out: Vec<Given<'e>> = Vec::new();
    for f in ep
        .rules
        .facts
        .iter()
        .filter(|f| roots.facts.contains(&f.name))
    {
        out.push(given(&f.name, f.ty.clone(), f.optional, "the fact"));
    }
    if let Some(p) = svc.principal.as_ref().filter(|_| roots.principal) {
        out.push(given(&p.name, Type::Decl(p.decl), false, "the caller"));
    }
    for p in ep
        .params
        .iter()
        .filter(|p| !p.stream && roots.params.contains(&p.name))
    {
        out.push(given(&p.name, p.ty.clone(), p.optional, "the parameter"));
    }
    let names = idents(out.iter().map(|g| g.name));
    for (g, ident) in out.iter_mut().zip(names) {
        g.ident = ident;
    }
    out
}

fn scope(svc: &Service, ep: &Endpoint) -> Scope {
    Scope {
        params: ep
            .params
            .iter()
            .map(|p| (p.name.clone(), p.ty.clone()))
            .collect(),
        facts: ep
            .rules
            .facts
            .iter()
            .map(|f| (f.name.clone(), f.ty.clone()))
            .collect(),
        principal: svc
            .principal
            .as_ref()
            .map(|p| (p.name.clone(), Type::Decl(p.decl))),
    }
}

/// Writes `can<Endpoint>` as a static function of the client. Returns what it cannot decide.
pub fn write_can(
    w: &mut CodeWriter,
    tree: &Tree<'_>,
    policies: &Policies,
    (svc, ep): (&Service, &Endpoint),
    name: &str,
) -> Vec<GenDiagnostic> {
    let given = inputs(svc, ep);
    let mut notes: Vec<String> = Vec::new();
    let unique: BTreeSet<&str> = given.iter().map(|g| g.name).collect();
    if unique.len() < given.len() {
        notes.push("a fact, a parameter and a principal with one name".into());
    }
    let mut printer = SwiftExpr::scoped(tree, scope(svc, ep));
    let mut checks = Vec::new();
    for allow in &ep.rules.allows {
        checks.extend(policy_check(
            tree,
            policies,
            &mut printer,
            allow,
            &mut notes,
        ));
    }
    let mut flagged = ep.rules.allows.iter().any(|a| {
        tree.ir
            .policies
            .get(a.policy.index())
            .is_some_and(is_flagged)
    });
    if let Some(t) = &ep.rules.transition {
        match transition_check(tree.ir, ep, t) {
            Ok((check, has_flag)) => {
                flagged |= has_flag;
                checks.push(check);
            }
            Err(why) => notes.push(why.into()),
        }
    }
    notes.extend(printer.unsupported().iter().cloned());
    let origin = ep.rules.first_origin().unwrap_or(&ep.origin);
    let what = format!("{}.{}", svc.name, ep.name);
    let can = Can {
        name,
        given,
        flagged,
        checks,
    };
    write_can_function(w, tree, ep, &can);
    notes.iter().map(|why| refuse(&what, why, origin)).collect()
}

/// The function `can<Endpoint>`: its name, what it takes and what it decides.
struct Can<'e> {
    name: &'e str,
    given: Vec<Given<'e>>,
    /// Whether an answer depends on a feature flag.
    flagged: bool,
    checks: Vec<Check>,
}

fn write_can_function(w: &mut CodeWriter, tree: &Tree<'_>, ep: &Endpoint, can: &Can<'_>) {
    let Can {
        name,
        given,
        flagged,
        checks,
    } = can;
    let mut docs = format!(
        "Whether the server would let a call of `{}` past the policies and the transition guard. It\nsends nothing: use it to show or hide a button. The server decides.\n",
        ep.name
    );
    for g in given {
        let label = names::label(&g.ident);
        docs.push_str(&format!(
            "\n- Parameter {label}: {} `{}`",
            g.what,
            one_line(g.name)
        ));
    }
    let reads_now = !ep.rules.allows.is_empty();
    let mut params: Vec<String> = given
        .iter()
        .map(|g| {
            let ty = swift_type(tree, &g.ty, Form::Full);
            format!(
                "{}: {ty}{}",
                names::label(&g.ident),
                if g.optional { "?" } else { "" }
            )
        })
        .collect();
    if reads_now {
        params.push("now: VeldInstant = .now()".into());
    }
    if *flagged {
        params.push(FLAGS.into());
        docs.push_str("\n- Parameter flags: which feature flags are on");
    }
    doc_comment(w, Some(docs.trim_end()));
    call(
        w,
        1,
        &format!("public static func {name}"),
        &params,
        " -> Bool {",
    );
    w.indent();
    write_checks(w, tree, given, checks);
    w.close();
}

/// `return Guards.hold { ... }`: every condition, over the values they read.
fn write_checks(w: &mut CodeWriter, tree: &Tree<'_>, given: &[Given<'_>], checks: &[Check]) {
    let codes: Vec<&str> = checks.iter().map(|c| c.code.as_str()).collect();
    let needs_try = checks.iter().any(|c| c.needs_try);
    let body = format!(
        "{}{}",
        if needs_try { "try " } else { "" },
        codes.join("\n    && ")
    );
    if body.contains("v.") {
        write_values(w, tree, given);
        w.line("let v = RuleObject(values)");
    }
    w.open("return Guards.hold");
    w.line(body);
    w.close();
}

/// One condition of a `can` function. All conditions share the `try` in front of the first.
struct Check {
    code: String,
    needs_try: bool,
}

/// `BookingsAPI.manageVerdict(RuleObject([...]), now, flags).permitted`.
fn policy_check(
    tree: &Tree<'_>,
    policies: &Policies,
    printer: &mut SwiftExpr<'_, '_>,
    allow: &veld_ir::EndpointAllow,
    notes: &mut Vec<String>,
) -> Option<Check> {
    let policy = tree.ir.policies.get(allow.policy.index())?;
    let name = policies.names.get(&allow.policy.index())?;
    let (mut args, mut needs_try) = (Vec::new(), false);
    for (p, arg) in policy.params.iter().zip(&allow.args) {
        match argument(printer, arg) {
            Some((code, throws)) => {
                needs_try |= throws;
                args.push(format!("{}: {code}", swift_str(&p.name)));
            }
            None => notes.push("the type of a computed argument of a policy".into()),
        }
    }
    let line = args.join(", ");
    let object = if args.is_empty() {
        "[:]".into()
    } else if line.len() <= WIDTH / 2 {
        format!("[{line}]")
    } else {
        format!("[\n    {},\n]", args.join(",\n    "))
    };
    let flags = if is_flagged(policy) { "flags" } else { "nil" };
    let now = "now.epochMilliseconds";
    let call = format!(
        "{}.{}Verdict(RuleObject({object}), {now}, {flags}).permitted",
        tree.namespace(policy.package),
        names::bare(name)
    );
    Some(Check {
        code: call,
        needs_try,
    })
}

/// An argument in wire form and whether it can throw: a plain path as it is, anything else
/// computed and written.
fn argument(printer: &mut SwiftExpr<'_, '_>, arg: &Expr) -> Option<(String, bool)> {
    let bare = |code: String| match code.strip_prefix("try ") {
        Some(rest) => (rest.to_string(), true),
        None => (code, false),
    };
    if let Some(raw) = printer.raw_path(arg) {
        return Some(bare(raw));
    }
    let ExprType::Type(Type::Scalar(s)) = &arg.t else {
        return None;
    };
    let (write, throws) = match s {
        Scalar::Bool => ("Write.bool", false),
        Scalar::Int => ("Write.int", false),
        Scalar::Long => ("Write.long", false),
        Scalar::Float => ("Write.float", false),
        Scalar::Decimal => ("Write.decimal", false),
        Scalar::String => ("Write.string", false),
        Scalar::Date => ("RuleValue.writeDate", true),
        Scalar::Datetime => ("RuleValue.writeDatetime", true),
        Scalar::Uuid | Scalar::Bytes | Scalar::Json | Scalar::Time => return None,
    };
    let (code, inner) = bare(printer.statement(arg));
    Some((format!("{write}({code})"), throws || inner))
}

fn wire_of<'e>(machine: &'e Enum, name: &str) -> Option<&'e str> {
    machine
        .variants
        .iter()
        .find(|v| v.name == name)
        .map(|v| v.wire.as_str())
}

/// The check of a `transition` and whether an edge of it depends on a flag.
fn transition_check(
    ir: &Ir,
    ep: &Endpoint,
    t: &EndpointTransition,
) -> Result<(Check, bool), &'static str> {
    let DeclKind::Enum(machine) = &ir.decl(t.decl).kind else {
        return Err("a transition on something that is not an enum");
    };
    let fact = ep
        .rules
        .facts
        .iter()
        .find(|f| f.name == t.fact && !f.optional);
    let fact = fact.ok_or("a transition on an optional fact")?;
    let (last, holders) = t
        .steps
        .split_last()
        .ok_or("a transition without a state field")?;
    let mut code = format!("v.object({})", swift_str(&fact.name));
    for step in holders {
        code.push_str(&format!(".object({})", swift_str(&step.wire)));
    }
    let default = state_default(ir, &fact.ty, &t.steps)
        .map_or(String::new(), |d| format!(", default: {}", swift_str(&d)));
    let mut flagged = false;
    let mut edges = Vec::new();
    for from in &t.from {
        let wire = wire_of(machine, from).ok_or("a transition from a state the enum has not")?;
        let edge = machine
            .flows
            .iter()
            .find(|f| f.from == *from && f.to == t.to);
        let flag = edge.and_then(|f| f.flag.as_deref());
        flagged |= flag.is_some();
        let flag = flag.map_or("nil".to_string(), swift_str);
        edges.push(format!("{}: {flag}", swift_str(wire)));
    }
    let code = format!(
        "Guards.isSource({code}.state({}{default}), [{}], {})",
        swift_str(&last.wire),
        edges.join(", "),
        if flagged { "flags" } else { "nil" }
    );
    Ok((
        Check {
            code,
            needs_try: true,
        },
        flagged,
    ))
}

/// The wire value of the default of the state field below a value of the type `start`.
fn state_default(ir: &Ir, start: &Type, steps: &[Step]) -> Option<String> {
    let mut ty = start.clone();
    let mut default = None;
    for step in steps {
        let Type::Decl(id) = &ty else {
            return None;
        };
        let field = ir.decl(*id).fields().iter().find(|f| f.name == step.name)?;
        default = match &field.default {
            Some(Literal::EnumVariant { wire, .. }) => Some(wire.clone()),
            Some(_) | None => None,
        };
        ty = field.ty.clone();
    }
    default
}
