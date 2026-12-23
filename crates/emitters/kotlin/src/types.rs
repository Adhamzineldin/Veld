//! Contract types as Kotlin types, codecs, schemas and default values.

use veld_ir::{Constraints, Field, Literal, Scalar, StringFormat, Type};

use crate::names::kt_str;
use crate::tree::FileCtx;

/// The Kotlin type (`spec/targets/kotlin.md` section 2).
pub fn kotlin_type(fc: &mut FileCtx<'_, '_>, t: &Type) -> String {
    match t {
        Type::Scalar(s) => scalar_type(fc, *s),
        Type::List(x) => {
            let list = fc.kt("List");
            format!("{list}<{}>", kotlin_type(fc, x))
        }
        Type::Map(x) => {
            let (map, string) = (fc.kt("Map"), fc.kt("String"));
            format!("{map}<{string}, {}>", kotlin_type(fc, x))
        }
        Type::Page(x) => {
            let page = fc.rt("Page");
            format!("{page}<{}>", kotlin_type(fc, x))
        }
        Type::Decl(id) => fc.decl(*id),
    }
}

fn scalar_type(fc: &mut FileCtx<'_, '_>, s: Scalar) -> String {
    match s {
        Scalar::String => fc.kt("String"),
        Scalar::Int => fc.kt("Int"),
        Scalar::Long => fc.kt("Long"),
        Scalar::Float => fc.kt("Double"),
        Scalar::Bool => fc.kt("Boolean"),
        Scalar::Decimal => fc.name("java.math.BigDecimal"),
        Scalar::Date => fc.name("java.time.LocalDate"),
        Scalar::Datetime => fc.name("java.time.Instant"),
        Scalar::Time => fc.name("java.time.LocalTime"),
        Scalar::Uuid => fc.name("java.util.UUID"),
        Scalar::Bytes => fc.rt("VeldBytes"),
        Scalar::Json => fc.rt("Json"),
    }
}

/// The codec of a type: `Codecs.list(OrderItem)`. The companion of a declared type is its codec.
pub fn codec(fc: &mut FileCtx<'_, '_>, t: &Type) -> String {
    let of = |fc: &mut FileCtx<'_, '_>, name: &str, x: &Type| {
        let codecs = fc.rt("Codecs");
        format!("{codecs}.{name}({})", codec(fc, x))
    };
    match t {
        Type::Scalar(s) => format!("{}.{}", fc.rt("Codecs"), s.name()),
        Type::List(x) => of(fc, "list", x),
        Type::Map(x) => of(fc, "map", x),
        Type::Page(x) => of(fc, "page", x),
        Type::Decl(id) => fc.decl(*id),
    }
}

/// The schema of a type with its constraints.
pub fn schema(fc: &mut FileCtx<'_, '_>, t: &Type, c: &Constraints) -> String {
    let base = plain_schema(fc, t);
    let mut limits = Vec::new();
    if let Some(x) = c.min {
        limits.push(format!("min = {}", double(x)));
    }
    if let Some(x) = c.max {
        limits.push(format!("max = {}", double(x)));
    }
    if let Some(n) = c.min_len {
        limits.push(format!("minLength = {}", length(n)));
    }
    if let Some(n) = c.max_len {
        limits.push(format!("maxLength = {}", length(n)));
    }
    if let Some(p) = &c.pattern {
        limits.push(format!("pattern = {}", kt_str(p)));
    }
    if let Some(f) = c.format {
        limits.push(format!("format = \"{}\"", format_name(f)));
    }
    if limits.is_empty() {
        base
    } else {
        format!("{base}.limit({})", limits.join(", "))
    }
}

fn plain_schema(fc: &mut FileCtx<'_, '_>, t: &Type) -> String {
    let s = fc.rt("Schema");
    match t {
        Type::Scalar(x) => format!("{s}.{}", x.name().to_uppercase()),
        Type::List(x) => format!("{s}.list({})", plain_schema(fc, x)),
        Type::Map(x) => format!("{s}.map({})", plain_schema(fc, x)),
        Type::Page(x) => format!("{s}.page({})", plain_schema(fc, x)),
        Type::Decl(id) => format!("{s}.ref {{ {}.schema }}", fc.decl(*id)),
    }
}

/// A length of a string, a list or a map: none is longer than an `Int` counts.
fn length(n: u64) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

fn format_name(f: StringFormat) -> &'static str {
    match f {
        StringFormat::Email => "email",
        StringFormat::Uri => "uri",
        StringFormat::Hostname => "hostname",
        StringFormat::Ipv4 => "ipv4",
        StringFormat::Ipv6 => "ipv6",
    }
}

/// A `Double` literal.
#[must_use]
pub fn double(x: f64) -> String {
    // `{:?}` always has a point or an exponent, which is what makes it a `Double` in Kotlin.
    format!("{x:?}")
}

/// A `Long` literal. The smallest value has no literal of its own.
#[must_use]
pub fn long(n: i64) -> String {
    if n == i64::MIN {
        "Long.MIN_VALUE".to_string()
    } else {
        format!("{n}L")
    }
}

/// An `Int` literal, when the value fits.
#[must_use]
pub fn int(n: i64) -> Option<String> {
    match i32::try_from(n).ok()? {
        i32::MIN => Some("Int.MIN_VALUE".to_string()),
        n => Some(n.to_string()),
    }
}

/// The default of a field in wire form.
pub fn json_literal(fc: &mut FileCtx<'_, '_>, l: &Literal) -> String {
    let json = fc.rt("Json");
    match l {
        Literal::String(s) => format!("{json}.of({})", kt_str(s)),
        Literal::Int(n) => format!("{json}.of({})", double(*n as f64)),
        Literal::Float(x) => format!("{json}.of({})", double(*x)),
        Literal::Bool(b) => format!("{json}.of({b})"),
        Literal::Null => format!("{json}.Null"),
        Literal::EnumVariant { wire, .. } => format!("{json}.of({})", kt_str(wire)),
        Literal::EmptyList => format!("{json}.array(emptyList())"),
    }
}

/// The wire form of a default: a `long` and a `decimal` are strings on the wire.
#[must_use]
pub fn wire_default(ty: &Type, l: &Literal) -> Literal {
    match (ty, l) {
        (Type::Scalar(Scalar::Long | Scalar::Decimal), Literal::Int(n)) => {
            Literal::String(n.to_string())
        }
        (Type::Scalar(Scalar::Decimal), Literal::Float(x)) => Literal::String(x.to_string()),
        _ => l.clone(),
    }
}

/// A literal as a Kotlin value of `ty`; `None` for a pair the language does not have.
pub fn value_literal(fc: &mut FileCtx<'_, '_>, ty: &Type, l: &Literal) -> Option<String> {
    let scalar = match ty {
        Type::Scalar(s) => *s,
        Type::Decl(id) => {
            let Literal::EnumVariant { name, .. } = l else {
                return None;
            };
            return crate::models::enum_entry(fc, *id, name);
        }
        Type::List(_) => return matches!(l, Literal::EmptyList).then(|| "emptyList()".into()),
        Type::Map(_) | Type::Page(_) => return None,
    };
    if scalar == Scalar::Json {
        return Some(json_literal(fc, l));
    }
    match wire_default(ty, l) {
        Literal::String(s) => string_value(fc, scalar, &s),
        Literal::Int(n) if scalar == Scalar::Float => Some(double(n as f64)),
        Literal::Int(n) => int(n).filter(|_| scalar == Scalar::Int),
        Literal::Float(x) => (scalar == Scalar::Float).then(|| double(x)),
        Literal::Bool(b) => (scalar == Scalar::Bool).then(|| b.to_string()),
        Literal::Null | Literal::EnumVariant { .. } | Literal::EmptyList => None,
    }
}

fn string_value(fc: &mut FileCtx<'_, '_>, s: Scalar, text: &str) -> Option<String> {
    let quoted = kt_str(text);
    let class = scalar_type(fc, s);
    match s {
        Scalar::String => Some(quoted),
        Scalar::Long => text.parse().ok().map(long),
        Scalar::Decimal => Some(format!("{class}({quoted})")),
        Scalar::Date | Scalar::Time => Some(format!("{class}.parse({quoted})")),
        // `Instant.parse` reads offsets only on newer platforms.
        Scalar::Datetime => {
            let offset = fc.name("java.time.OffsetDateTime");
            Some(format!("{offset}.parse({quoted}).toInstant()"))
        }
        Scalar::Uuid => Some(format!("{class}.fromString({quoted})")),
        Scalar::Bytes => Some(format!("{class}.fromBase64({quoted})")),
        Scalar::Int | Scalar::Float | Scalar::Bool | Scalar::Json => None,
    }
}

/// Whether the property of a field may be `null`: an optional field, a derived one (the server
/// computes it), and one only the server sets, in a type that a request carries.
#[must_use]
pub fn nullable(f: &Field, sent: bool) -> bool {
    f.default.is_none() && (f.optional || f.derived.is_some() || (f.server_set() && sent))
}
