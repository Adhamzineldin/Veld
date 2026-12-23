//! Rule expressions as Kotlin (`spec/rules.md` sections 3 and 8).
//!
//! A rule reads the wire form of a value through the runtime's `RuleValue`: `v["end"].datetime`. A
//! member that is absent raises there, and the runtime skips the rule. Items of a list of scalars
//! are plain Kotlin values, items of a list of models are `RuleValue`s again.

use veld_codegen::{ExprPrinter, Printed, ValueKind, element_type, naming, print_expr};
use veld_ir::{Builtin, Expr, ExprKind, ExprLit, ExprType, Op, PathRef, Quantifier, Root, Type};

use crate::names::{kt_str, quoted};
use crate::tree::FileCtx;
use crate::types::{codec, double, int, long};

// Binding strength of the Kotlin operators the printer writes, weakest first.
const OR: u8 = 1;
const AND: u8 = 2;
const EQ: u8 = 3;
const CMP: u8 = 4;
const IN: u8 = 5;
const ADD: u8 = 6;
const MUL: u8 = 7;
const UNARY: u8 = 8;

/// A variable of a comprehension.
#[derive(Debug)]
struct Var {
    name: String,
    code: String,
    /// Whether it is a plain Kotlin value, not a `RuleValue`.
    plain: bool,
    used: bool,
}

/// Prints expressions of one rule, policy or condition.
#[derive(Debug)]
pub struct KotlinExpr<'f, 't, 'a> {
    fc: &'f mut FileCtx<'t, 'a>,
    /// The code of each root the expression may read, as a `RuleValue`.
    roots: Vec<(Root, String)>,
    /// The code of `now`, in milliseconds.
    now: Option<String>,
    vars: Vec<Var>,
    /// Names a variable must not take.
    taken: Vec<String>,
    unsupported: Vec<String>,
}

/// Scalars and enums are plain Kotlin values once they are read.
fn is_plain(kind: ValueKind) -> bool {
    !matches!(
        kind,
        ValueKind::Bytes
            | ValueKind::Json
            | ValueKind::Model
            | ValueKind::List
            | ValueKind::Map
            | ValueKind::Page
    )
}

/// The accessor of `RuleValue` that reads a kind, when it has one.
fn accessor(kind: ValueKind) -> Option<&'static str> {
    Some(match kind {
        ValueKind::Bool => "bool",
        ValueKind::Int => "int",
        ValueKind::Long | ValueKind::Duration => "long",
        ValueKind::Float => "float",
        ValueKind::Decimal => "decimal",
        ValueKind::String | ValueKind::Enum => "string",
        ValueKind::Uuid => "uuid",
        ValueKind::Date => "date",
        ValueKind::Datetime => "datetime",
        ValueKind::Time => "time",
        ValueKind::Bytes
        | ValueKind::Json
        | ValueKind::Model
        | ValueKind::List
        | ValueKind::Map
        | ValueKind::Page => return None,
    })
}

impl<'f, 't, 'a> KotlinExpr<'f, 't, 'a> {
    /// A printer for the rules of a declaration, whose value is `v`.
    pub fn for_value(fc: &'f mut FileCtx<'t, 'a>) -> Self {
        Self::with_roots(fc, vec![(Root::SelfValue, "v".to_string())], None)
    }

    pub fn with_roots(
        fc: &'f mut FileCtx<'t, 'a>,
        roots: Vec<(Root, String)>,
        now: Option<String>,
    ) -> Self {
        let mut taken = vec!["v", "run", "now", "flags", "it"];
        taken.extend(["key", "value"]);
        let mut taken: Vec<String> = taken.into_iter().map(str::to_string).collect();
        taken.extend(roots.iter().map(|(_, code)| code.clone()));
        Self {
            fc,
            roots,
            now,
            vars: Vec::new(),
            taken,
            unsupported: Vec::new(),
        }
    }

    /// What the expressions printed so far need and Kotlin does not have.
    #[must_use]
    pub fn unsupported(&self) -> &[String] {
        &self.unsupported
    }

    fn kind(&self, ty: &ExprType) -> ValueKind {
        ValueKind::of(ty, self.fc.tree.ir)
    }

    fn refuse(&mut self, what: &str) -> Printed {
        self.unsupported.push(what.to_string());
        Printed::atom("false")
    }

    fn helper(&mut self, name: &str, args: &[&Printed]) -> Printed {
        let rules = self.fc.rt("Rules");
        let args: Vec<&str> = args.iter().map(|a| a.code.as_str()).collect();
        Printed::atom(format!("{rules}.{name}({})", args.join(", ")))
    }

    /// The code of a path up to its last step, and whether it is a plain value already.
    fn walk(&mut self, path: &PathRef) -> (String, bool) {
        let (mut code, plain) = match &path.root {
            Root::Var(name) => match self.vars.iter_mut().rev().find(|v| &v.name == name) {
                Some(v) => {
                    v.used = true;
                    (v.code.clone(), v.plain)
                }
                None => (self.refuse("an unknown variable").code, true),
            },
            root @ (Root::SelfValue
            | Root::Principal
            | Root::Result
            | Root::Param(_)
            | Root::Fact(_)) => match self.roots.iter().find(|(r, _)| r == root) {
                Some((_, code)) => (code.clone(), false),
                None => {
                    let what =
                        "a rule that reads a parameter, a fact, the principal or the result here";
                    (self.refuse(what).code, true)
                }
            },
        };
        for step in &path.steps {
            code.push_str(&format!("[{}]", kt_str(&step.wire)));
        }
        (code, plain)
    }

    /// Reads a `RuleValue` as a value of `ty`.
    fn read(&mut self, code: String, ty: &ExprType) -> Printed {
        let kind = self.kind(ty);
        if let Some(name) = accessor(kind) {
            return Printed::atom(format!("{code}.{name}"));
        }
        if kind != ValueKind::List {
            return Printed::atom(code);
        }
        let item = element_type(ty).map_or(ValueKind::Json, |t| self.kind(&t));
        Printed::atom(match accessor(item) {
            Some(name) => format!("{code}.list {{ {name} }}"),
            None => format!("{code}.items"),
        })
    }

    fn compare(&mut self, op: Op, l: &Printed, r: &Printed, kind: ValueKind) -> Printed {
        let (sym, prec) = match op {
            Op::Eq => ("==", EQ),
            Op::Ne => ("!=", EQ),
            Op::Lt => ("<", CMP),
            Op::Le => ("<=", CMP),
            Op::Gt => (">", CMP),
            Op::Ge => (">=", CMP),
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
        let equality = prec == EQ;
        let ordered = !matches!(
            kind,
            ValueKind::Bool | ValueKind::Enum | ValueKind::String | ValueKind::Uuid
        );
        if !is_plain(kind) || (!equality && !ordered) {
            return self.refuse("a comparison of this type");
        }
        if equality && kind == ValueKind::Decimal {
            // `==` of BigDecimal compares the scale too.
            let left = l.at(Printed::ATOM);
            return Printed::new(format!("{left}.compareTo({}) {sym} 0", r.code), EQ);
        }
        Printed::new(format!("{} {sym} {}", l.at(prec), r.at(prec + 1)), prec)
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
            Op::Add => ("add", "+", ADD),
            Op::Sub => ("sub", "-", ADD),
            Op::Mul => ("mul", "*", MUL),
            Op::Div => ("div", "", 0),
            Op::Rem => ("rem", "", 0),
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
            ValueKind::Decimal if !sym.is_empty() => {
                Printed::new(format!("{} {sym} {}", l.at(prec), r.at(prec + 1)), prec)
            }
            ValueKind::Duration if left == ValueKind::Date && op == Op::Sub => {
                self.helper("daysBetween", &[l, r])
            }
            ValueKind::Int
            | ValueKind::Long
            | ValueKind::Float
            | ValueKind::Datetime
            | ValueKind::Duration => self.helper(name, &[l, r]),
            ValueKind::Decimal
            | ValueKind::Date
            | ValueKind::Time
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

    fn length(&mut self, arg: &Printed, kind: ValueKind) -> Printed {
        match kind {
            ValueKind::String => self.helper("len", &[arg]),
            ValueKind::List | ValueKind::Map | ValueKind::Bytes => {
                // The size does not need the items to be read.
                let code = arg.code.strip_suffix(".items").unwrap_or(&arg.code);
                let code = match code.rfind(".list { ") {
                    Some(at) if code.ends_with(" }") => &code[..at],
                    _ => code,
                };
                Printed::atom(format!("{code}.size"))
            }
            ValueKind::Bool
            | ValueKind::Int
            | ValueKind::Long
            | ValueKind::Float
            | ValueKind::Decimal
            | ValueKind::Uuid
            | ValueKind::Date
            | ValueKind::Datetime
            | ValueKind::Time
            | ValueKind::Duration
            | ValueKind::Json
            | ValueKind::Enum
            | ValueKind::Model
            | ValueKind::Page => self.refuse("`len` of this type"),
        }
    }

    /// `expr` as an argument of a policy: a `RuleValue`. One that is absent denies.
    pub fn argument(&mut self, expr: &Expr) -> String {
        if let ExprKind::Path(path) = &expr.e {
            let (code, plain) = self.walk(path);
            if !plain {
                return format!("{code}.given");
            }
        }
        let code = print_expr(self, expr).code;
        format!("{}({code})", self.fc.rt("RuleValue"))
    }

    /// The wire form of the value of `expr`, for a derived field. `None` for a type that has none.
    pub fn wire_value(&mut self, expr: &Expr) -> Option<String> {
        let ExprType::Type(ty) = &expr.t else {
            return None;
        };
        if let ExprKind::Path(path) = &expr.e {
            let (code, plain) = self.walk(path);
            if !plain {
                return Some(format!("{code}.json"));
            }
        }
        let code = print_expr(self, expr).code;
        let kind = self.kind(&expr.t);
        let json = self.fc.rt("Json");
        let computed = |fc: &mut FileCtx<'_, '_>, name: &str| {
            let (c, rules) = (codec(fc, ty), fc.rt("Rules"));
            format!("{c}.write({rules}.{name}({code}))")
        };
        Some(match kind {
            ValueKind::Bool
            | ValueKind::Int
            | ValueKind::Float
            | ValueKind::String
            | ValueKind::Uuid
            | ValueKind::Enum => format!("{json}.of({code})"),
            ValueKind::Long | ValueKind::Decimal => format!("{}.write({code})", codec(self.fc, ty)),
            ValueKind::Datetime => computed(self.fc, "instant"),
            ValueKind::Date => computed(self.fc, "date"),
            ValueKind::Time => computed(self.fc, "time"),
            ValueKind::List => self.wire_list(ty, &code)?,
            ValueKind::Duration
            | ValueKind::Bytes
            | ValueKind::Json
            | ValueKind::Model
            | ValueKind::Map
            | ValueKind::Page => return None,
        })
    }

    /// A list that is written out in the expression, of values that need no conversion.
    fn wire_list(&mut self, ty: &Type, code: &str) -> Option<String> {
        let Type::List(item) = ty else {
            return None;
        };
        let codecs = self.fc.rt("Codecs");
        let item = match self.kind(&ExprType::Type((**item).clone())) {
            ValueKind::String | ValueKind::Uuid | ValueKind::Enum => format!("{codecs}.string"),
            ValueKind::Bool
            | ValueKind::Int
            | ValueKind::Long
            | ValueKind::Float
            | ValueKind::Decimal => codec(self.fc, item),
            ValueKind::Date
            | ValueKind::Datetime
            | ValueKind::Time
            | ValueKind::Duration
            | ValueKind::Bytes
            | ValueKind::Json
            | ValueKind::Model
            | ValueKind::List
            | ValueKind::Map
            | ValueKind::Page => return None,
        };
        Some(format!("{codecs}.list({item}).write({code})"))
    }
}

fn number(code: String) -> Printed {
    let prec = if code.starts_with('-') {
        UNARY
    } else {
        Printed::ATOM
    };
    Printed::new(code, prec)
}

impl ExprPrinter for KotlinExpr<'_, '_, '_> {
    fn lit(&mut self, lit: &ExprLit, ty: &ExprType) -> Printed {
        let decimal = |fc: &mut FileCtx<'_, '_>, text: &str| {
            let class = fc.name("java.math.BigDecimal");
            Printed::atom(format!("{class}({})", kt_str(text)))
        };
        match lit {
            ExprLit::Bool(b) => Printed::atom(b.to_string()),
            ExprLit::Int(n) => match self.kind(ty) {
                ValueKind::Long | ValueKind::Duration => number(long(*n)),
                ValueKind::Float => number(double(*n as f64)),
                ValueKind::Decimal => decimal(self.fc, &n.to_string()),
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
                | ValueKind::Page => match int(*n) {
                    Some(code) => number(code),
                    None => self.refuse("an int literal out of range"),
                },
            },
            ExprLit::Long(n) => number(long(*n)),
            ExprLit::Float(x) => number(double(*x)),
            ExprLit::Decimal(text) => decimal(self.fc, text),
            ExprLit::String(s) => Printed::atom(kt_str(s)),
            ExprLit::Enum(e) => match crate::models::enum_entry(self.fc, e.decl, &e.name) {
                Some(entry) => Printed::atom(format!("{entry}.wire")),
                None => self.refuse("an enum literal that is not a variant"),
            },
        }
    }

    fn path(&mut self, path: &PathRef, ty: &ExprType) -> Printed {
        let (code, plain) = self.walk(path);
        if plain {
            Printed::atom(code)
        } else {
            self.read(code, ty)
        }
    }

    fn has(&mut self, path: &PathRef) -> Printed {
        let (code, plain) = self.walk(path);
        Printed::atom(if plain {
            "true".into()
        } else {
            format!("{code}.present")
        })
    }

    fn now(&mut self) -> Printed {
        match &self.now {
            Some(code) => Printed::atom(code.clone()),
            None => self.refuse("`now`"),
        }
    }

    fn not(&mut self, operand: Printed) -> Printed {
        Printed::new(format!("!{}", operand.at(UNARY)), UNARY)
    }

    fn neg(&mut self, operand: Printed, ty: &ExprType) -> Printed {
        match self.kind(ty) {
            ValueKind::Int | ValueKind::Long | ValueKind::Duration => {
                self.helper("neg", &[&operand])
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
        let kind = self.kind(left);
        match op {
            Op::And => Printed::new(format!("{} && {}", l.at(AND), r.at(AND + 1)), AND),
            Op::Or => Printed::new(format!("{} || {}", l.at(OR), r.at(OR + 1)), OR),
            Op::Implies => Printed::new(format!("!{} || {}", l.at(UNARY), r.at(OR + 1)), OR),
            Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => self.compare(op, &l, &r, kind),
            Op::In if self.kind(right) == ValueKind::Map => {
                Printed::new(format!("{} in {}", l.at(IN), r.at(IN + 1)), IN)
            }
            Op::In => self.helper("isIn", &[&l, &r]),
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Rem => {
                let out = self.kind(out);
                self.arith(op, &l, &r, kind, out)
            }
        }
    }

    fn call(
        &mut self,
        f: Builtin,
        args: Vec<Printed>,
        arg_types: &[&ExprType],
        _out: &ExprType,
    ) -> Printed {
        let method = |name: &str, a: &Printed, b: &Printed| {
            Printed::atom(format!("{}.{name}({})", a.at(Printed::ATOM), b.code))
        };
        let first = arg_types.first().map_or(ValueKind::Json, |t| self.kind(t));
        match (f, args.as_slice()) {
            (Builtin::Len, [a]) => self.length(a, first),
            (Builtin::Matches, [a, b]) => self.helper("matches", &[a, b]),
            (Builtin::StartsWith, [a, b]) => method("startsWith", a, b),
            (Builtin::EndsWith, [a, b]) => method("endsWith", a, b),
            (Builtin::Contains, [a, b]) => method("contains", a, b),
            (Builtin::Days, [a]) => self.helper("days", &[a]),
            (Builtin::Hours, [a]) => self.helper("hours", &[a]),
            (Builtin::Minutes, [a]) => self.helper("minutes", &[a]),
            (Builtin::Seconds, [a]) => self.helper("seconds", &[a]),
            // A duration is a number of milliseconds already.
            (Builtin::Ms, [a]) if first == ValueKind::Int => {
                Printed::atom(format!("{}.toLong()", a.at(Printed::ATOM)))
            }
            (Builtin::Ms, [a]) => a.clone(),
            (
                Builtin::Len
                | Builtin::Matches
                | Builtin::StartsWith
                | Builtin::EndsWith
                | Builtin::Contains
                | Builtin::Days
                | Builtin::Hours
                | Builtin::Minutes
                | Builtin::Seconds
                | Builtin::Ms,
                _,
            ) => self.refuse("a built-in function with the wrong number of arguments"),
        }
    }

    fn enter_var(&mut self, var: &str, elem: &ExprType) {
        let mut name = quoted(&naming::camel(var));
        while self.taken.contains(&name) || self.vars.iter().any(|v| v.code == name) {
            name.push('_');
        }
        self.vars.push(Var {
            name: var.to_string(),
            code: name,
            plain: is_plain(self.kind(elem)),
            used: false,
        });
    }

    fn exit_var(&mut self, _var: &str) {
        // `quant` follows at once and takes the variable off: it needs its name.
    }

    fn quant(
        &mut self,
        q: Quantifier,
        list: Printed,
        _elem: &ExprType,
        _var: &str,
        body: Printed,
        body_ty: &ExprType,
    ) -> Printed {
        let name = match self.vars.pop() {
            Some(v) if v.used => v.code,
            Some(_) | None => "_".to_string(),
        };
        let lambda = format!("{{ {name} -> {} }}", body.code);
        let method = match q {
            Quantifier::All => "all",
            Quantifier::Any => "any",
            Quantifier::Count => "count",
            Quantifier::Sum => {
                let sum = match self.kind(body_ty) {
                    ValueKind::Int => "sumInt",
                    ValueKind::Long | ValueKind::Duration => "sumLong",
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
                let rules = self.fc.rt("Rules");
                return Printed::atom(format!("{rules}.{sum}({}) {lambda}", list.code));
            }
        };
        Printed::atom(format!("{}.{method} {lambda}", list.at(Printed::ATOM)))
    }

    fn list(&mut self, items: Vec<Printed>, _elem: Option<&ExprType>) -> Printed {
        let items: Vec<&str> = items.iter().map(|i| i.code.as_str()).collect();
        Printed::atom(format!("listOf({})", items.join(", ")))
    }

    fn widen(&mut self, operand: Printed, from: &ExprType, to: &ExprType) -> Printed {
        let method = match (self.kind(from), self.kind(to)) {
            (ValueKind::Int, ValueKind::Long) => "toLong",
            (ValueKind::Int, ValueKind::Float) => "toDouble",
            (ValueKind::Int | ValueKind::Long, ValueKind::Decimal) => "toBigDecimal",
            _ => return self.refuse("a conversion that is not an exact widening"),
        };
        Printed::atom(format!("{}.{method}()", operand.at(Printed::ATOM)))
    }

    fn old(&mut self, _operand: Printed, _ty: &ExprType) -> Printed {
        // Only an `ensure` has it, and those are the server's.
        self.refuse("`old`")
    }
}
