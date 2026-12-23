//! Types, literals and the code that reads and writes the wire form of a type.

use veld_codegen::GenDiagnostic;
use veld_ir::{Constraints, Decl, Field, Literal, Scalar, StringFormat, Type};

use crate::names;
use crate::tree::{Form, Tree};
use crate::util::{swift_double, swift_str};

/// The Swift type of a contract type.
#[must_use]
pub fn swift_type(tree: &Tree<'_>, ty: &Type, form: Form) -> String {
    match ty {
        Type::Scalar(s) => scalar_type(*s).to_string(),
        Type::List(t) => format!("[{}]", swift_type(tree, t, form)),
        Type::Map(t) => format!("[String: {}]", swift_type(tree, t, form)),
        Type::Page(t) => format!("Page<{}>", swift_type(tree, t, form)),
        Type::Decl(id) => tree.form_name(*id, form),
    }
}

/// The Swift type of a scalar (`spec/targets/swift.md` section 2).
#[must_use]
pub fn scalar_type(s: Scalar) -> &'static str {
    match s {
        Scalar::String => "String",
        Scalar::Int => "Int32",
        Scalar::Long => "Int64",
        Scalar::Float => "Double",
        Scalar::Decimal => "VeldDecimal",
        Scalar::Bool => "Bool",
        Scalar::Date => "VeldDate",
        Scalar::Datetime => "VeldInstant",
        Scalar::Time => "VeldTime",
        Scalar::Uuid => "UUID",
        Scalar::Bytes => "Data",
        Scalar::Json => "Json",
    }
}

/// The name of a scalar in `Read` and `Write`.
fn codec_name(s: Scalar) -> &'static str {
    match s {
        Scalar::Datetime => "instant",
        Scalar::String
        | Scalar::Int
        | Scalar::Long
        | Scalar::Float
        | Scalar::Decimal
        | Scalar::Bool
        | Scalar::Date
        | Scalar::Time
        | Scalar::Uuid
        | Scalar::Bytes
        | Scalar::Json => s.name(),
    }
}

/// The function that reads a type from a `VeldReader`.
#[must_use]
pub fn read_fn(tree: &Tree<'_>, ty: &Type, form: Form) -> String {
    codec_fn(tree, ty, form, "Read", "read")
}

/// The function that writes a type as `Json`.
#[must_use]
pub fn write_fn(tree: &Tree<'_>, ty: &Type, form: Form) -> String {
    codec_fn(tree, ty, form, "Write", "write")
}

fn codec_fn(tree: &Tree<'_>, ty: &Type, form: Form, helpers: &str, method: &str) -> String {
    let inner = |t: &Type| codec_fn(tree, t, form, helpers, method);
    match ty {
        Type::Scalar(s) => format!("{helpers}.{}", codec_name(*s)),
        Type::List(t) => format!("{helpers}.list({})", inner(t)),
        Type::Map(t) => format!("{helpers}.map({})", inner(t)),
        Type::Page(t) => format!("{helpers}.page({})", inner(t)),
        Type::Decl(id) => format!("{}.{method}", tree.form_name(*id, form)),
    }
}

/// The schema of a type with its constraints, as an implicit member of `VeldSchema`.
#[must_use]
pub fn schema_expr(tree: &Tree<'_>, ty: &Type, constraints: &Constraints) -> String {
    let mut out = match ty {
        Type::Scalar(s) => format!(".{}", s.name()),
        Type::List(t) => format!(".list({})", schema_expr(tree, t, &Constraints::default())),
        Type::Map(t) => format!(".map({})", schema_expr(tree, t, &Constraints::default())),
        Type::Page(t) => format!(".page({})", schema_expr(tree, t, &Constraints::default())),
        Type::Decl(id) => format!(".of({}.self)", tree.type_name(*id)),
    };
    let c = constraints;
    if let Some(x) = c.min {
        out.push_str(&format!(".min({})", number(x)));
    }
    if let Some(x) = c.max {
        out.push_str(&format!(".max({})", number(x)));
    }
    if let Some(n) = c.min_len {
        out.push_str(&format!(".minLength({n})"));
    }
    if let Some(n) = c.max_len {
        out.push_str(&format!(".maxLength({n})"));
    }
    if let Some(p) = &c.pattern {
        out.push_str(&format!(".pattern({})", swift_str(p)));
    }
    if let Some(f) = c.format {
        out.push_str(&format!(".format({})", swift_str(format_name(f))));
    }
    out
}

/// A bound: `1` for a whole number, which Swift reads as a `Double` here.
fn number(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{x:.0}")
    } else {
        swift_double(x)
    }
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

/// A literal in wire form, as an expression of the type `Json`.
#[must_use]
pub fn json_literal(l: &Literal) -> String {
    match l {
        Literal::String(s) => format!(".string({})", swift_str(s)),
        Literal::EnumVariant { wire, .. } => format!(".string({})", swift_str(wire)),
        Literal::Int(n) => format!(".number({n})"),
        Literal::Float(x) => format!(".number({})", swift_double(*x)),
        Literal::Bool(b) => format!(".bool({b})"),
        Literal::Null => ".null".to_string(),
        Literal::EmptyList => ".array([])".to_string(),
    }
}

/// The wire form of a default. A `long` travels as text.
#[must_use]
pub fn default_json(field: &Field, l: &Literal) -> String {
    match (&field.ty, l) {
        (Type::Scalar(Scalar::Long), Literal::Int(n)) => format!(".string(\"{n}\")"),
        _ => json_literal(l),
    }
}

/// A literal as a value of the type `ty`. `None` when the text of the literal is not a value of
/// the type, which the compiler lets through for text types.
#[must_use]
pub fn typed_literal(tree: &Tree<'_>, ty: &Type, l: &Literal) -> Option<String> {
    match (ty, l) {
        (Type::Scalar(Scalar::Json), l) => Some(format!("Json{}", json_literal(l))),
        (Type::Scalar(s), Literal::String(text)) => text_literal(*s, text),
        (Type::Scalar(_), Literal::Int(n)) => Some(n.to_string()),
        (Type::Scalar(_), Literal::Float(x)) => Some(swift_double(*x)),
        (Type::Scalar(_), Literal::Bool(b)) => Some(b.to_string()),
        (Type::Decl(id), Literal::EnumVariant { name, .. }) => {
            let case = crate::models::case_of(tree.ir.decl(*id), name)?;
            Some(format!("{}.{case}", tree.type_name(*id)))
        }
        (Type::List(_), Literal::EmptyList) => Some("[]".to_string()),
        (
            Type::Scalar(_) | Type::List(_) | Type::Map(_) | Type::Page(_) | Type::Decl(_),
            Literal::String(_)
            | Literal::Int(_)
            | Literal::Float(_)
            | Literal::Bool(_)
            | Literal::Null
            | Literal::EnumVariant { .. }
            | Literal::EmptyList,
        ) => None,
    }
}

fn text_literal(s: Scalar, text: &str) -> Option<String> {
    // Checked here, so the initializer that may give `nil` never does. Swift 5.9 takes only a public
    // one as the default of a public parameter.
    let known = |ok: bool, ty: &str| ok.then(|| format!("{ty}({})!", swift_str(text)));
    match s {
        Scalar::String => Some(swift_str(text)),
        Scalar::Decimal => known(is_decimal(text), "VeldDecimal"),
        Scalar::Uuid => is_uuid(text).then(|| format!("UUID(uuidString: {})!", swift_str(text))),
        Scalar::Date => known(is_date(text), "VeldDate"),
        Scalar::Time => known(is_time(text), "VeldTime"),
        Scalar::Datetime => known(is_datetime(text), "VeldInstant"),
        Scalar::Bytes => base64(text).map(|bytes| {
            let bytes: Vec<String> = bytes.iter().map(|b| format!("0x{b:02X}")).collect();
            if bytes.is_empty() {
                "Data()".to_string()
            } else {
                format!("Data([{}])", bytes.join(", "))
            }
        }),
        Scalar::Int | Scalar::Long | Scalar::Float | Scalar::Bool | Scalar::Json => None,
    }
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_decimal(s: &str) -> bool {
    let s = s.strip_prefix('-').unwrap_or(s);
    match s.split_once('.') {
        Some((whole, fraction)) => digits(whole) && digits(fraction),
        None => digits(s),
    }
}

fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12])
        && parts
            .iter()
            .all(|p| p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The numbers of `NN<sep>NN<sep>...` with the given widths.
fn numbers(s: &str, sep: char, widths: &[usize]) -> Option<Vec<u32>> {
    let parts: Vec<&str> = s.split(sep).collect();
    let fits = parts.iter().map(|p| p.len()).eq(widths.iter().copied());
    if !fits || !parts.iter().all(|p| digits(p)) {
        return None;
    }
    parts.iter().map(|p| p.parse().ok()).collect()
}

fn is_date(s: &str) -> bool {
    let Some(parts) = numbers(s, '-', &[4, 2, 2]) else {
        return false;
    };
    let (year, month, day) = (parts[0], parts[1], parts[2]);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    (1..=last).contains(&day)
}

fn is_time(s: &str) -> bool {
    let (clock, fraction) = s.split_once('.').unwrap_or((s, "0"));
    let ok = numbers(clock, ':', &[2, 2, 2]).is_some_and(|n| n[0] < 24 && n[1] < 60 && n[2] < 60);
    ok && digits(fraction)
}

fn is_datetime(s: &str) -> bool {
    let Some((date, rest)) = s.split_once('T') else {
        return false;
    };
    // A year at either end could leave the four digits when the offset is applied.
    if !is_date(date) || date.starts_with("0000") || date.starts_with("9999") {
        return false;
    }
    if let Some(time) = rest.strip_suffix('Z') {
        return is_time(time);
    }
    let Some(at) = rest
        .len()
        .checked_sub(6)
        .filter(|at| rest.is_char_boundary(*at))
    else {
        return false;
    };
    let (time, zone) = rest.split_at(at);
    zone.starts_with(['+', '-'])
        && numbers(&zone[1..], ':', &[2, 2]).is_some_and(|n| n[0] < 24 && n[1] < 60)
        && is_time(time)
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let body = text.trim_end_matches('=');
    if !text.len().is_multiple_of(4) || text.len() - body.len() > 2 {
        return None;
    }
    let mut out = Vec::new();
    let mut bits: u32 = 0;
    let mut count = 0;
    for c in body.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6 | u32::from(value)) & 0xFFFF;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from(bits >> count & 0xFF).ok()?);
        }
    }
    Some(out)
}

/// The `E0801` of a default or a constant whose text is not a value of its type.
#[must_use]
pub fn bad_literal(owner: &Decl, what: &str) -> GenDiagnostic {
    let mut d = GenDiagnostic::new(
        "E0801",
        format!(
            "`{}`: the swift generator cannot write {what}, because its text is not a value of its type",
            owner.qualified
        ),
    );
    d.origin = Some(owner.origin.clone());
    d
}

/// The Swift names of fields, in order.
#[must_use]
pub fn field_idents(fields: &[Field]) -> Vec<String> {
    names::unique(fields.iter().map(|f| names::member(&f.name)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scalar_has_a_type() {
        for s in Scalar::ALL {
            assert!(!scalar_type(s).is_empty());
        }
    }

    #[test]
    fn text_literals_are_checked() {
        assert!(is_decimal("-1.50") && !is_decimal("1.") && !is_decimal("1e3"));
        assert!(is_date("2024-02-29") && !is_date("2023-02-29") && !is_date("2024-13-01"));
        assert!(is_time("23:59:59.123") && !is_time("24:00:00"));
        assert!(is_datetime("2024-05-01T12:00:00+02:00") && is_datetime("2024-05-01T12:00:00Z"));
        assert!(!is_datetime("2024-05-01 12:00:00Z") && !is_datetime("2024-05-01T12:00:00"));
        assert!(is_uuid("00000000-0000-4000-8000-000000000001") && !is_uuid("x"));
        assert_eq!(base64("aGk="), Some(b"hi".to_vec()));
        assert_eq!(base64("aGk"), None);
    }

    #[test]
    fn bounds_are_short() {
        assert_eq!(number(1.0), "1");
        assert_eq!(number(-2.5), "-2.5");
    }
}
