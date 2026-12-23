//! The invariants and the derived fields of a declaration, as the hooks of its schema: the runtime
//! calls them with the wire form of a value (`spec/rules.md` sections 5 and 17.2).

use veld_codegen::{CodeWriter, GenDiagnostic, print_expr};
use veld_ir::{Decl, DeclId, Expr, ExprKind, ExprType, Field, Ir, PathRef, Root, Rule, Type};

use crate::expr::KotlinExpr;
use crate::names::{WIDTH, kt_str};
use crate::tree::FileCtx;

/// One named lambda argument of `Schema.obj`: `rules = { v, run -> ... }`.
#[derive(Debug)]
pub struct Hook {
    name: &'static str,
    calls: Vec<Call>,
}

/// `run.rule(args) { body }`.
#[derive(Debug)]
struct Call {
    method: &'static str,
    args: Vec<String>,
    body: String,
}

impl Hook {
    pub fn write(&self, w: &mut CodeWriter) {
        w.open_with(format!("{} = ", self.name), "{ v, run ->");
        for c in &self.calls {
            c.write(w);
        }
        w.close_with("},");
    }
}

impl Call {
    fn write(&self, w: &mut CodeWriter) {
        let head = format!("run.{}({})", self.method, self.args.join(", "));
        if head.len() <= WIDTH {
            w.open(head);
        } else {
            w.open_with(format!("run.{}", self.method), "(");
            for a in &self.args {
                w.line(format!("{a},"));
            }
            w.close_with(") {");
            w.indent();
        }
        w.line(&self.body);
        w.close();
    }
}

/// The hooks of a model; none for a declaration without rules and derived fields. The data of an
/// error is the server's to get right, so its rules are not repeated here.
pub fn hooks(fc: &mut FileCtx<'_, '_>, d: &Decl) -> Result<Vec<Hook>, Vec<GenDiagnostic>> {
    if !matches!(d.kind, veld_ir::DeclKind::Model(_)) {
        return Ok(Vec::new());
    }
    let mut problems = Vec::new();
    let mut hooks = Vec::new();
    let derived: Vec<Call> = d
        .derived_fields()
        .into_iter()
        .filter_map(|f| derived_call(fc, d, f, &mut problems))
        .collect();
    if !derived.is_empty() {
        hooks.push(Hook {
            name: "derive",
            calls: derived,
        });
    }
    // An audited rule only reports, to a sink a client does not have (`spec/rules.md` section 17.1).
    let checked: Vec<Call> = d
        .rules()
        .iter()
        .filter(|r| !r.is_audited())
        .map(|r| rule_call(fc, d, r, &mut problems))
        .collect();
    if !checked.is_empty() {
        hooks.push(Hook {
            name: "rules",
            calls: checked,
        });
    }
    if problems.is_empty() {
        Ok(hooks)
    } else {
        Err(problems)
    }
}

/// The text of a rule's message.
#[must_use]
pub fn message(r: &Rule) -> String {
    r.message
        .clone()
        .unwrap_or_else(|| format!("violates rule {}", r.name))
}

fn rule_call(
    fc: &mut FileCtx<'_, '_>,
    d: &Decl,
    r: &Rule,
    problems: &mut Vec<GenDiagnostic>,
) -> Call {
    let mut printer = KotlinExpr::for_value(fc);
    let body = print_expr(&mut printer, &r.expr).code;
    for what in printer.unsupported() {
        let text = format!(
            "rule `{}` of `{}` uses {what}, which generator `kotlin` cannot check",
            r.name, d.name
        );
        let mut diag = GenDiagnostic::new("E0801", text);
        diag.origin = Some(r.origin.clone());
        problems.push(diag);
    }
    let mut args = vec![
        kt_str(&r.id),
        kt_str(&r.name),
        wire_names(d, &r.reads),
        kt_str(&message(r)),
    ];
    if r.reads_readonly {
        args.push("serverSet = true".into());
    }
    if let Some(flag) = &r.flag {
        args.push(format!("flag = {}", kt_str(flag)));
    }
    Call {
        method: "rule",
        args,
        body,
    }
}

fn derived_call(
    fc: &mut FileCtx<'_, '_>,
    d: &Decl,
    f: &Field,
    problems: &mut Vec<GenDiagnostic>,
) -> Option<Call> {
    let expr = f.derived.as_ref()?;
    let ir = fc.tree.ir;
    let mut printer = KotlinExpr::for_value(fc);
    let body = printer.wire_value(expr);
    let mut missing = printer.unsupported().to_vec();
    if body.is_none() && missing.is_empty() {
        missing.push("a value that has no wire form".to_string());
    }
    for what in missing {
        let text = format!(
            "derived field `{}` of `{}` uses {what}, which generator `kotlin` cannot compute",
            f.name, d.name
        );
        let mut diag = GenDiagnostic::new("E0801", text);
        diag.origin = Some(f.origin.clone());
        problems.push(diag);
    }
    let mut args = vec![
        kt_str(f.derived_id.as_deref().unwrap_or_default()),
        kt_str(&f.name),
        kt_str(&f.wire),
        wire_names(d, &f.derived_reads()),
    ];
    if reads_server_set(ir, expr, d.id, &mut Vec::new()) {
        args.push("serverSet = true".into());
    }
    Some(Call {
        method: "derive",
        args,
        body: body?,
    })
}

/// `listOf("start", "end")`: the wire names of the fields a rule reads.
fn wire_names<S: AsRef<str>>(d: &Decl, fields: &[S]) -> String {
    if fields.is_empty() {
        return "emptyList()".to_string();
    }
    let names: Vec<String> = fields
        .iter()
        .map(|name| {
            let field = d.fields().iter().find(|f| f.name == name.as_ref());
            kt_str(field.map_or(name.as_ref(), |f| &f.wire))
        })
        .collect();
    format!("listOf({})", names.join(", "))
}

/// Whether a derived field reads, at any depth, a field that only the server sets.
fn reads_server_set(
    ir: &Ir,
    e: &Expr,
    own: DeclId,
    vars: &mut Vec<(String, Option<DeclId>)>,
) -> bool {
    match &e.e {
        ExprKind::Lit(_) | ExprKind::Now(_) => false,
        ExprKind::Path(p) | ExprKind::Has(p) => {
            let start = match &p.root {
                Root::SelfValue => Some(own),
                Root::Var(name) => vars
                    .iter()
                    .rev()
                    .find(|(n, _)| n == name)
                    .and_then(|(_, at)| *at),
                Root::Principal | Root::Result | Root::Param(_) | Root::Fact(_) => None,
            };
            path_reads_server_set(ir, p, start)
        }
        ExprKind::Not(x) | ExprKind::Neg(x) | ExprKind::Widen(x) | ExprKind::Old(x) => {
            reads_server_set(ir, x, own, vars)
        }
        ExprKind::Bin(b) => {
            reads_server_set(ir, &b.l, own, vars) || reads_server_set(ir, &b.r, own, vars)
        }
        ExprKind::Call(c) => c.args.iter().any(|a| reads_server_set(ir, a, own, vars)),
        ExprKind::List(items) => items.iter().any(|a| reads_server_set(ir, a, own, vars)),
        ExprKind::Quant(q) => {
            let element = match &q.list.t {
                ExprType::Type(t) => declared(t),
                ExprType::Duration => None,
            };
            let in_list = reads_server_set(ir, &q.list, own, vars);
            vars.push((q.var.clone(), element));
            let in_body = reads_server_set(ir, &q.body, own, vars);
            vars.pop();
            in_list || in_body
        }
    }
}

fn path_reads_server_set(ir: &Ir, p: &PathRef, start: Option<DeclId>) -> bool {
    let mut at = start;
    for step in &p.steps {
        let Some(id) = at else { return false };
        let Some(field) = ir.decl(id).fields().iter().find(|f| f.name == step.name) else {
            return false;
        };
        if field.server_set() {
            return true;
        }
        at = declared(&field.ty);
    }
    false
}

/// The declaration a value, or an item of a collection, is of.
fn declared(t: &Type) -> Option<DeclId> {
    match t {
        Type::Decl(id) => Some(*id),
        Type::List(x) | Type::Map(x) | Type::Page(x) => declared(x),
        Type::Scalar(_) => None,
    }
}
