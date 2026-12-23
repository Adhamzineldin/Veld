//! The Swift [`ExprPrinter`]: rule expressions as Swift code over a `RuleObject`.
//!
//! A rule reads the wire form of a value: `v.int("guests")`, `v.object("room").int("capacity")`.
//! Reading a field that is absent throws, and the caller skips the rule, so one piece of code
//! serves a full value, a request and a draft. Instants, dates, times and durations are `Int64`
//! (milliseconds, days, milliseconds, milliseconds); strings are compared by `Rules.equal`,
//! because `==` of Swift treats different code points as equal.
//!
//! In a policy or a `can...` function the parameters, the facts and the principal are the members
//! of one `RuleObject`, so they are read the same way.

use veld_codegen::{ExprPrinter, Printed, ValueKind};
use veld_ir::{
    Builtin, Decl, DeclId, DeclKind, ExprLit, ExprType, Ir, Op, PathRef, Quantifier, Root, Scalar,
    Type,
};

use crate::models::case_of;
use crate::names;
use crate::tree::Tree;
use crate::util::{swift_double, swift_str};

const OR: u8 = 2;
const AND: u8 = 3;
const CMP: u8 = 4;
const UNARY: u8 = 8;

/// What a path step reads from.
#[derive(Clone, Copy)]
enum At<'a> {
    Decl(&'a Decl),
    Page,
    Nothing,
}

/// The names a policy or an endpoint block can read, with their types.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    pub params: Vec<(String, Type)>,
    pub facts: Vec<(String, Type)>,
    pub principal: Option<(String, Type)>,
}

/// Prints the expressions of a declaration's rules, or of a policy or an endpoint block.
#[derive(Debug)]
pub struct SwiftExpr<'t, 'a> {
    tree: &'t Tree<'a>,
    this: Option<DeclId>,
    scope: Scope,
    vars: Vec<(String, ExprType)>,
    /// Whether something printed so far can throw, one entry per closure around it.
    throwing: Vec<bool>,
    unsupported: Vec<String>,
}

impl<'t, 'a> SwiftExpr<'t, 'a> {
    /// A printer for the rules of `this`; the value is `v`.
    pub fn new(tree: &'t Tree<'a>, this: DeclId) -> Self {
        Self::with(tree, Some(this), Scope::default())
    }

    /// A printer for a policy or an endpoint block; the names of `scope` are the members of `v`.
    pub fn scoped(tree: &'t Tree<'a>, scope: Scope) -> Self {
        Self::with(tree, None, scope)
    }

    fn with(tree: &'t Tree<'a>, this: Option<DeclId>, scope: Scope) -> Self {
        Self {
            tree,
            this,
            scope,
            vars: Vec::new(),
            throwing: vec![false],
            unsupported: Vec::new(),
        }
    }

    /// The code of an expression, with a `try` in front when it needs one.
    pub fn statement(&mut self, expr: &veld_ir::Expr) -> String {
        self.throwing = vec![false];
        let code = veld_codegen::print_expr(self, expr).code;
        if self.throwing.first() == Some(&true) {
            format!("try {code}")
        } else {
            code
        }
    }

    /// The wire form of a plain path as it is, `None` for anything computed.
    pub fn raw_path(&mut self, expr: &veld_ir::Expr) -> Option<String> {
        let veld_ir::ExprKind::Path(path) = &expr.e else {
            return None;
        };
        let (object, names) = self.steps(path)?;
        let (last, init) = names.split_last()?;
        let holder = self.holder(&object, init);
        Some(format!(
            "try {holder}.value({}, RuleValue.json)",
            swift_str(last)
        ))
    }

    /// Notes a derived field whose value has no wire form here.
    pub fn refuse_derived(&mut self, field: &veld_ir::Field) {
        self.unsupported.push(format!(
            "the computed type of the derived field `{}`",
            field.name
        ));
    }

    /// What the generator cannot express. A non-empty list is an `E0801`.
    #[must_use]
    pub fn unsupported(&self) -> &[String] {
        &self.unsupported
    }

    fn ir(&self) -> &'a Ir {
        self.tree.ir
    }

    fn kind(&self, ty: &ExprType) -> ValueKind {
        ValueKind::of(ty, self.tree.ir)
    }

    fn throws(&mut self) {
        if let Some(last) = self.throwing.last_mut() {
            *last = true;
        }
    }

    fn refuse(&mut self, what: &str) -> Printed {
        self.unsupported.push(what.to_string());
        Printed::atom("false")
    }

    /// A call of a helper that cannot fail.
    fn plain(name: &str, args: &[&Printed]) -> Printed {
        let args: Vec<String> = args.iter().map(|a| a.at(0)).collect();
        Printed::atom(format!("Rules.{name}({})", args.join(", ")))
    }

    /// A call of a helper that throws a `RuleError`.
    fn checked(&mut self, name: &str, args: &[&Printed]) -> Printed {
        self.throws();
        Self::plain(name, args)
    }

    fn at_of_decl(&self, id: DeclId) -> At<'a> {
        let d = self.ir().decl(id);
        match &d.kind {
            DeclKind::Model(_) | DeclKind::Error(_) | DeclKind::Event(_) => At::Decl(d),
            DeclKind::Enum(_) | DeclKind::Union(_) | DeclKind::Const(_) => At::Nothing,
        }
    }

    fn at_of_type(&self, ty: &Type) -> At<'a> {
        match ty {
            Type::Decl(id) => self.at_of_decl(*id),
            Type::Page(_) => At::Page,
            Type::Scalar(_) | Type::List(_) | Type::Map(_) => At::Nothing,
        }
    }

    fn var_type(&self, name: &str) -> Option<ExprType> {
        let found = self.vars.iter().rev().find(|(n, _)| n == name);
        found.map(|(_, t)| t.clone())
    }

    /// The members a path goes through, the first of them the root's own: the object the walk
    /// starts from, the wire names, and what the last one is read from. A variable that is not an
    /// object has no member.
    fn steps(&mut self, path: &PathRef) -> Option<(String, Vec<String>)> {
        let scoped = |list: &[(String, Type)], name: &str| {
            let found = list.iter().find(|(n, _)| n == name);
            found.map(|(n, t)| (n.clone(), t.clone()))
        };
        let (object, mut names, mut at) = match &path.root {
            Root::SelfValue => {
                let at = self.this.map_or(At::Nothing, |id| self.at_of_decl(id));
                ("v".to_string(), Vec::new(), at)
            }
            Root::Var(name) => {
                let at = match self.var_type(name) {
                    Some(ExprType::Type(t)) => self.at_of_type(&t),
                    Some(ExprType::Duration) | None => At::Nothing,
                };
                (var_ident(name), Vec::new(), at)
            }
            Root::Param(_) | Root::Fact(_) | Root::Principal | Root::Result => {
                let found = match &path.root {
                    Root::Param(name) => scoped(&self.scope.params, name),
                    Root::Fact(name) => scoped(&self.scope.facts, name),
                    Root::Principal => self.scope.principal.clone(),
                    Root::Result | Root::SelfValue | Root::Var(_) => None,
                };
                let Some((name, ty)) = found else {
                    self.unsupported.push(
                        "a rule that reads a parameter, a fact, the principal or the result here"
                            .to_string(),
                    );
                    return None;
                };
                ("v".to_string(), vec![name], self.at_of_type(&ty))
            }
        };
        for step in &path.steps {
            let next = match at {
                At::Decl(d) => d.fields().iter().find(|f| f.name == step.name),
                At::Page => None,
                At::Nothing => {
                    self.unsupported.push(format!(
                        "a path step `{}` into a value without members",
                        step.name
                    ));
                    return None;
                }
            };
            names.push(next.map_or(&step.wire, |f| &f.wire).clone());
            at = next.map_or(At::Nothing, |f| self.at_of_type(&f.ty));
        }
        Some((object, names))
    }

    /// `v.object("a")` for every member but the last.
    fn holder(&mut self, object: &str, names: &[String]) -> String {
        let mut code = object.to_string();
        for name in names {
            self.throws();
            code.push_str(&format!(".object({})", swift_str(name)));
        }
        code
    }

    /// `RuleValue.int`: how a list element is read.
    fn element_reader(&mut self, ty: &Type) -> String {
        match ty {
            Type::Scalar(s) => format!("RuleValue.{}", s.name()),
            Type::Decl(id) => match &self.ir().decl(*id).kind {
                DeclKind::Enum(_) => {
                    format!("RuleValue.enumeration({}.self)", self.tree.type_name(*id))
                }
                DeclKind::Model(_)
                | DeclKind::Error(_)
                | DeclKind::Event(_)
                | DeclKind::Union(_)
                | DeclKind::Const(_) => "RuleValue.object".to_string(),
            },
            Type::List(t) => format!("RuleValue.list({})", self.element_reader(t)),
            Type::Map(_) => "RuleValue.map".to_string(),
            Type::Page(_) => "RuleValue.object".to_string(),
        }
    }

    fn member(&mut self, holder: &str, name: &str, ty: &Type) -> Printed {
        self.throws();
        let name = swift_str(name);
        Printed::atom(match ty {
            Type::Scalar(Scalar::Json) => format!("{holder}.value({name}, RuleValue.json)"),
            Type::Scalar(s) => format!("{holder}.{}({name})", s.name()),
            Type::List(t) => format!("{holder}.list({name}, {})", self.element_reader(t)),
            Type::Map(_) => format!("{holder}.map({name})"),
            Type::Page(_) => format!("{holder}.object({name})"),
            Type::Decl(id) => match &self.ir().decl(*id).kind {
                DeclKind::Enum(_) => {
                    format!(
                        "{holder}.enumeration({name}, {}.self)",
                        self.tree.type_name(*id)
                    )
                }
                DeclKind::Model(_)
                | DeclKind::Error(_)
                | DeclKind::Event(_)
                | DeclKind::Union(_)
                | DeclKind::Const(_) => format!("{holder}.object({name})"),
            },
        })
    }

    fn compare(&mut self, op: Op, l: &Printed, r: &Printed, kind: ValueKind) -> Printed {
        let equality = matches!(op, Op::Eq | Op::Ne);
        let sym = match op {
            Op::Eq => "==",
            Op::Ne => "!=",
            Op::Lt => "<",
            Op::Le => "<=",
            Op::Gt => ">",
            Op::Ge => ">=",
            Op::And
            | Op::Or
            | Op::Implies
            | Op::In
            | Op::Add
            | Op::Sub
            | Op::Mul
            | Op::Div
            | Op::Rem => return self.refuse("an operator that is not a comparison"),
        };
        match kind {
            ValueKind::String if equality => {
                let call = Self::plain("equal", &[l, r]);
                if op == Op::Eq {
                    call
                } else {
                    Printed::new(format!("!{}", call.code), UNARY)
                }
            }
            ValueKind::Bool | ValueKind::Enum | ValueKind::Uuid if equality => infix(l, sym, r),
            ValueKind::Int
            | ValueKind::Long
            | ValueKind::Float
            | ValueKind::Decimal
            | ValueKind::Date
            | ValueKind::Datetime
            | ValueKind::Time
            | ValueKind::Duration => infix(l, sym, r),
            ValueKind::Bool
            | ValueKind::Enum
            | ValueKind::String
            | ValueKind::Uuid
            | ValueKind::Bytes
            | ValueKind::Json
            | ValueKind::Model
            | ValueKind::List
            | ValueKind::Map
            | ValueKind::Page => self.refuse("a comparison of this type"),
        }
    }

    fn contains(
        &mut self,
        item: &Printed,
        list: &Printed,
        left: ValueKind,
        right: ValueKind,
    ) -> Printed {
        match (right, left) {
            // A map is read as its members: `in` asks for a key.
            (ValueKind::Map, _) => Printed::new(
                format!("{}[{}] != nil", list.at(Printed::ATOM), item.at(0)),
                CMP,
            ),
            (ValueKind::List, ValueKind::String) => Self::plain("isIn", &[item, list]),
            (ValueKind::List, _) => Printed::atom(format!(
                "{}.contains({})",
                list.at(Printed::ATOM),
                item.at(0)
            )),
            _ => self.refuse("`in` on this type"),
        }
    }

    fn arith(
        &mut self,
        op: Op,
        l: &Printed,
        r: &Printed,
        left: ValueKind,
        out: ValueKind,
    ) -> Printed {
        let (name, sym, prec) = match op {
            Op::Add => ("add", "+", 6),
            Op::Sub => ("subtract", "-", 6),
            Op::Mul => ("multiply", "*", 7),
            Op::Div => ("divide", "/", 7),
            Op::Rem => ("remainder", "%", 7),
            Op::And
            | Op::Or
            | Op::Implies
            | Op::Eq
            | Op::Ne
            | Op::Lt
            | Op::Le
            | Op::Gt
            | Op::Ge
            | Op::In => return self.refuse("an operator that is not arithmetic"),
        };
        match out {
            ValueKind::Duration if left == ValueKind::Date && op == Op::Sub => {
                self.checked("daysBetween", &[l, r])
            }
            ValueKind::Int
            | ValueKind::Long
            | ValueKind::Datetime
            | ValueKind::Duration
            | ValueKind::Date
            | ValueKind::Time => self.checked(name, &[l, r]),
            ValueKind::Float => self.checked(&format!("{name}Float"), &[l, r]),
            ValueKind::Decimal if matches!(op, Op::Add | Op::Sub | Op::Mul) => {
                Printed::new(format!("{} {sym} {}", l.at(prec), r.at(prec + 1)), prec)
            }
            ValueKind::Decimal
            | ValueKind::Bool
            | ValueKind::String
            | ValueKind::Uuid
            | ValueKind::Bytes
            | ValueKind::Json
            | ValueKind::Enum
            | ValueKind::Model
            | ValueKind::List
            | ValueKind::Map
            | ValueKind::Page => self.refuse("arithmetic on this type"),
        }
    }
}

/// Comparisons do not associate in Swift, so both sides bind tighter.
fn infix(l: &Printed, sym: &str, r: &Printed) -> Printed {
    Printed::new(format!("{} {sym} {}", l.at(CMP + 1), r.at(CMP + 1)), CMP)
}

/// The variable of a comprehension. `v` is the value that carries the rule.
fn var_ident(name: &str) -> String {
    match names::member(name).as_str() {
        "v" => "v_".to_string(),
        "now" => "now_".to_string(),
        other => other.to_string(),
    }
}

fn decimal(text: &str) -> Printed {
    Printed::atom(format!("VeldDecimal(known: {})", swift_str(text)))
}

/// A number, in parentheses where a minus sign could join the operator before it.
fn number(text: String, negative: bool) -> Printed {
    if negative {
        Printed::new(text, UNARY)
    } else {
        Printed::atom(text)
    }
}

impl ExprPrinter for SwiftExpr<'_, '_> {
    #[allow(clippy::cast_precision_loss)]
    fn lit(&mut self, lit: &ExprLit, ty: &ExprType) -> Printed {
        match lit {
            ExprLit::Bool(b) => Printed::atom(b.to_string()),
            ExprLit::Int(n) => match self.kind(ty) {
                ValueKind::Float => number(swift_double(*n as f64), *n < 0),
                ValueKind::Decimal => decimal(&n.to_string()),
                ValueKind::Bool
                | ValueKind::Int
                | ValueKind::Long
                | ValueKind::String
                | ValueKind::Uuid
                | ValueKind::Date
                | ValueKind::Datetime
                | ValueKind::Time
                | ValueKind::Duration
                | ValueKind::Bytes
                | ValueKind::Json
                | ValueKind::Enum
                | ValueKind::Model
                | ValueKind::List
                | ValueKind::Map
                | ValueKind::Page => number(n.to_string(), *n < 0),
            },
            ExprLit::Long(n) => number(n.to_string(), n.to_string().starts_with('-')),
            ExprLit::Float(x) => number(swift_double(*x), *x < 0.0),
            ExprLit::Decimal(text) => decimal(text),
            ExprLit::String(s) => Printed::atom(swift_str(s)),
            ExprLit::Enum(e) => match case_of(self.ir().decl(e.decl), &e.name) {
                Some(case) => Printed::atom(format!("{}.{case}", self.tree.type_name(e.decl))),
                None => self.refuse("an enum literal that is not a variant"),
            },
        }
    }

    fn path(&mut self, path: &PathRef, ty: &ExprType) -> Printed {
        let Some((object, names)) = self.steps(path) else {
            return Printed::atom("false");
        };
        let (Some((last, init)), ExprType::Type(ty)) = (names.split_last(), ty) else {
            return Printed::atom(object);
        };
        let holder = self.holder(&object, init);
        self.member(&holder, last, ty)
    }

    fn has(&mut self, path: &PathRef) -> Printed {
        let Some((object, names)) = self.steps(path) else {
            return Printed::atom("false");
        };
        // Every member on the way that may be missing is asked for before the next one is read.
        let first = names.len() - path.steps.len();
        let mut checks = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let optional = i
                .checked_sub(first)
                .is_none_or(|s| path.steps[s].optional || i + 1 == names.len());
            if optional {
                let holder = self.holder(&object, &names[..i]);
                checks.push(format!("{holder}.has({})", swift_str(name)));
            }
        }
        match checks.len() {
            0 => Printed::atom("true"),
            1 => Printed::atom(checks.remove(0)),
            _ => Printed::new(checks.join(" && "), AND),
        }
    }

    fn now(&mut self) -> Printed {
        if self.this.is_none() {
            Printed::atom("now")
        } else {
            self.refuse("`now`")
        }
    }

    fn not(&mut self, operand: Printed) -> Printed {
        Printed::new(format!("!{}", operand.at(UNARY + 1)), UNARY)
    }

    fn neg(&mut self, operand: Printed, ty: &ExprType) -> Printed {
        match self.kind(ty) {
            ValueKind::Int | ValueKind::Long | ValueKind::Duration => {
                self.checked("negate", &[&operand])
            }
            ValueKind::Float | ValueKind::Decimal => {
                Printed::new(format!("-{}", operand.at(UNARY + 1)), UNARY)
            }
            ValueKind::Bool
            | ValueKind::String
            | ValueKind::Uuid
            | ValueKind::Date
            | ValueKind::Datetime
            | ValueKind::Time
            | ValueKind::Bytes
            | ValueKind::Json
            | ValueKind::Enum
            | ValueKind::Model
            | ValueKind::List
            | ValueKind::Map
            | ValueKind::Page => self.refuse("unary `-` on this type"),
        }
    }

    fn bin(
        &mut self,
        op: Op,
        l: Printed,
        r: Printed,
        left: &ExprType,
        right: &ExprType,
        out: &ExprType,
    ) -> Printed {
        let (lk, rk, ok) = (self.kind(left), self.kind(right), self.kind(out));
        match op {
            Op::And => Printed::new(format!("{} && {}", l.at(AND), r.at(AND + 1)), AND),
            Op::Or => Printed::new(format!("{} || {}", l.at(OR), r.at(OR + 1)), OR),
            Op::Implies => Printed::new(format!("!{} || {}", l.at(UNARY + 1), r.at(OR + 1)), OR),
            Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => self.compare(op, &l, &r, lk),
            Op::In => self.contains(&l, &r, lk, rk),
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Rem => self.arith(op, &l, &r, lk, ok),
        }
    }

    fn call(
        &mut self,
        f: Builtin,
        args: Vec<Printed>,
        arg_types: &[&ExprType],
        _out: &ExprType,
    ) -> Printed {
        let first = arg_types.first().map_or(ValueKind::Json, |t| self.kind(t));
        let refs: Vec<&Printed> = args.iter().collect();
        let mut duration = |ms: &str| match args.as_slice() {
            [n] => self.checked("multiply", &[n, &Printed::atom(ms)]),
            _ => Printed::atom("0"),
        };
        match f {
            Builtin::Days => duration("86_400_000"),
            Builtin::Hours => duration("3_600_000"),
            Builtin::Minutes => duration("60_000"),
            Builtin::Seconds => duration("1000"),
            Builtin::Ms => args.into_iter().next().unwrap_or(Printed::atom("0")),
            Builtin::Matches => Self::plain("matches", &refs),
            Builtin::StartsWith => text_call("hasPrefix", &refs),
            Builtin::EndsWith => text_call("hasSuffix", &refs),
            Builtin::Contains => text_call("contains", &refs),
            Builtin::Len => match (first, args.first()) {
                (ValueKind::String, Some(_)) => Self::plain("length", &refs),
                (ValueKind::List | ValueKind::Map | ValueKind::Bytes, Some(a)) => {
                    Printed::atom(format!("Rules.size({}.count)", a.at(Printed::ATOM)))
                }
                _ => self.refuse("`len` of this type"),
            },
        }
    }

    fn enter_var(&mut self, var: &str, elem: &ExprType) {
        self.vars.push((var.to_string(), elem.clone()));
        self.throwing.push(false);
    }

    fn exit_var(&mut self, _var: &str) {
        self.vars.pop();
    }

    fn quant(
        &mut self,
        q: Quantifier,
        list: Printed,
        _elem: &ExprType,
        var: &str,
        body: Printed,
        body_ty: &ExprType,
    ) -> Printed {
        let throwing = self.throwing.pop().unwrap_or(false);
        if throwing {
            self.throws();
        }
        let tried = if throwing { "try " } else { "" };
        let ident = var_ident(var);
        let head = if uses(&body.code, &ident) {
            ident
        } else {
            "_".to_string()
        };
        let closure = format!("{{ {head} in {tried}{} }}", body.code);
        let list_code = list.at(0);
        match q {
            Quantifier::All => {
                Printed::atom(format!("{}.allSatisfy {closure}", list.at(Printed::ATOM)))
            }
            Quantifier::Any => {
                Printed::atom(format!("{}.contains {closure}", list.at(Printed::ATOM)))
            }
            Quantifier::Count => Printed::atom(format!("Rules.count({list_code}) {closure}")),
            Quantifier::Sum => {
                let helper = match self.kind(body_ty) {
                    ValueKind::Int | ValueKind::Long | ValueKind::Duration => "sum",
                    ValueKind::Float => "sumFloat",
                    ValueKind::Decimal => "sumDecimal",
                    ValueKind::Bool
                    | ValueKind::String
                    | ValueKind::Uuid
                    | ValueKind::Date
                    | ValueKind::Datetime
                    | ValueKind::Time
                    | ValueKind::Bytes
                    | ValueKind::Json
                    | ValueKind::Enum
                    | ValueKind::Model
                    | ValueKind::List
                    | ValueKind::Map
                    | ValueKind::Page => return self.refuse("`sum` of this type"),
                };
                if helper != "sumDecimal" {
                    self.throws();
                }
                Printed::atom(format!("Rules.{helper}({list_code}) {closure}"))
            }
        }
    }

    fn list(&mut self, items: Vec<Printed>, _elem: Option<&ExprType>) -> Printed {
        let items: Vec<String> = items.iter().map(|i| i.at(0)).collect();
        Printed::atom(format!("[{}]", items.join(", ")))
    }

    fn widen(&mut self, operand: Printed, _from: &ExprType, to: &ExprType) -> Printed {
        let ty = match self.kind(to) {
            ValueKind::Long | ValueKind::Duration => "Int64",
            ValueKind::Float => "Double",
            ValueKind::Decimal => {
                return Printed::atom(format!("VeldDecimal(Int64({}))", operand.at(0)));
            }
            ValueKind::Bool
            | ValueKind::Int
            | ValueKind::String
            | ValueKind::Uuid
            | ValueKind::Date
            | ValueKind::Datetime
            | ValueKind::Time
            | ValueKind::Bytes
            | ValueKind::Json
            | ValueKind::Enum
            | ValueKind::Model
            | ValueKind::List
            | ValueKind::Map
            | ValueKind::Page => return operand,
        };
        Printed::atom(format!("{ty}({})", operand.at(0)))
    }

    fn old(&mut self, _operand: Printed, _ty: &ExprType) -> Printed {
        self.refuse("`old(...)`")
    }
}

fn text_call(name: &str, args: &[&Printed]) -> Printed {
    let args: Vec<String> = args.iter().map(|a| a.at(0)).collect();
    Printed::atom(format!("Text.{name}({})", args.join(", ")))
}

/// Whether `code` names the variable `ident`.
fn uses(code: &str, ident: &str) -> bool {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    code.match_indices(ident).any(|(at, _)| {
        let before = code[..at].chars().next_back();
        let after = code[at + ident.len()..].chars().next();
        !before.is_some_and(part) && !after.is_some_and(part)
    })
}
