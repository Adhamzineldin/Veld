//! One Kotlin file per declaration: models, enums, unions and errors. The companion of a type holds
//! its signature, its schema and its codec.

use veld_codegen::{CodeWriter, GenDiagnostic};
use veld_ir::{Decl, DeclId, DeclKind, Enum, Field, Flow, Union};

use crate::names::{call, constant, deprecated, kdoc, kt_str, property, quoted, unique, writer};
use crate::rules;
use crate::tree::FileCtx;
use crate::types::{codec, json_literal, nullable, schema, value_literal, wire_default};

/// A constructor of the JVM has 255 slots; a `long` takes two and defaults take some more.
const MAX_FIELDS: usize = 120;

/// The body of the file of `d`. Constants have a file of their own.
pub fn emit(fc: &mut FileCtx<'_, '_>, d: &Decl) -> Result<String, Vec<GenDiagnostic>> {
    let mut w = writer();
    match &d.kind {
        DeclKind::Model(_) => model(&mut w, fc, d)?,
        DeclKind::Error(e) => error(&mut w, fc, d, e.default_status.unwrap_or(500))?,
        DeclKind::Enum(e) => enumeration(&mut w, fc, d, e),
        DeclKind::Union(u) => union(&mut w, fc, d, u),
        DeclKind::Const(_) | DeclKind::Event(_) => {}
    }
    Ok(w.finish())
}

/// The names a declaration's own file defines below the top level.
#[must_use]
pub fn nested(ir: &veld_ir::Ir, d: &Decl) -> Vec<String> {
    let mut names = vec!["Companion".to_string()];
    match &d.kind {
        DeclKind::Error(_) => names.push("Data".to_string()),
        DeclKind::Union(u) => names.extend(arm_names(ir, d, u)),
        DeclKind::Enum(e) => names.extend(entries(e)),
        DeclKind::Model(_) | DeclKind::Const(_) | DeclKind::Event(_) => {}
    }
    names
}

/// The property names of a declaration's fields.
#[must_use]
pub fn properties(fields: &[Field]) -> Vec<String> {
    unique(fields.iter().map(|f| property(&f.name)).collect())
}

/// The entries of an enum.
#[must_use]
pub fn entries(e: &Enum) -> Vec<String> {
    unique(e.variants.iter().map(|v| constant(&v.name)).collect())
}

/// `Status.PAID`.
pub fn enum_entry(fc: &mut FileCtx<'_, '_>, id: DeclId, variant: &str) -> Option<String> {
    let DeclKind::Enum(e) = &fc.tree.ir.decl(id).kind else {
        return None;
    };
    let at = e.variants.iter().position(|v| v.name == variant)?;
    let entry = entries(e).get(at)?.clone();
    Some(format!("{}.{entry}", fc.decl(id)))
}

/// The classes of the arms, named after their types. None may hide the union or its companion.
pub fn arm_names(ir: &veld_ir::Ir, d: &Decl, u: &Union) -> Vec<String> {
    let mut names = vec![d.name.clone(), "Companion".to_string()];
    names.extend(u.arms.iter().map(|a| ir.decl(a.decl).name.clone()));
    unique(names).split_off(2)
}

fn unsupported(d: &Decl, what: &str) -> Vec<GenDiagnostic> {
    let mut diag = GenDiagnostic::new(
        "E0801",
        format!("`{}` {what}, which generator `kotlin` cannot emit", d.name),
    );
    diag.origin = Some(d.origin.clone());
    vec![diag]
}

fn model(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, d: &Decl) -> Result<(), Vec<GenDiagnostic>> {
    let fields = d.fields();
    if fields.len() > MAX_FIELDS {
        return Err(unsupported(
            d,
            &format!("has more than {MAX_FIELDS} fields"),
        ));
    }
    let value = fc.rt("VeldValue");
    kdoc(w, d.docs.as_deref());
    deprecated(w, d.deprecated.as_deref());
    if fields.is_empty() {
        w.open(format!("public class {} : {value}", d.name));
    } else {
        w.open_with(format!("public data class {}", d.name), "(");
        properties_of(w, fc, fields, fc.tree.is_sent(d.id))?;
        w.close_with(format!(") : {value} {{"));
        w.indent();
    }
    let string = fc.kt("String");
    w.line(format!("override fun veldSig(): {string} = Companion.sig"));
    w.blank();
    w.line(format!(
        "override fun veldCanonical(): {string} = Companion.toJson(this)"
    ));
    if fields.is_empty() {
        no_members(w, fc, &d.name);
    }
    w.blank();
    companion(w, fc, d, fields)?;
    w.close();
    Ok(())
}

/// Equality of a type without members: Kotlin has no data class for it.
fn no_members(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, class: &str) {
    let (any, boolean) = (fc.kt("Any"), fc.kt("Boolean"));
    let (int, string) = (fc.kt("Int"), fc.kt("String"));
    w.blank();
    w.line(format!(
        "override fun equals(other: {any}?): {boolean} = other is {class}"
    ));
    w.blank();
    w.line(format!("override fun hashCode(): {int} = 0"));
    w.blank();
    w.line(format!("override fun toString(): {string} = \"{class}()\""));
}

/// The constructor properties, one per line, with their defaults.
fn properties_of(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    fields: &[Field],
    sent: bool,
) -> Result<(), Vec<GenDiagnostic>> {
    for (f, name) in fields.iter().zip(properties(fields)) {
        kdoc(w, field_docs(f).as_deref());
        deprecated(w, f.deprecated.as_deref());
        let ty = fc.ty(&f.ty);
        let tail = match &f.default {
            Some(l) => {
                let value = value_literal(fc, &f.ty, l).ok_or_else(|| {
                    let mut diag = GenDiagnostic::new(
                        "E0801",
                        format!(
                            "the default of `{}` has no Kotlin form in generator `kotlin`",
                            f.name
                        ),
                    );
                    diag.origin = Some(f.origin.clone());
                    vec![diag]
                })?;
                format!(" = {value}")
            }
            None if nullable(f, sent) => "? = null".to_string(),
            None => String::new(),
        };
        w.line(format!("public val {name}: {ty}{tail},"));
    }
    Ok(())
}

fn field_docs(f: &Field) -> Option<String> {
    let note = if f.derived.is_some() {
        "Computed by the server; never sent."
    } else if f.server_set() {
        "Set by the server; never sent."
    } else {
        return f.docs.clone();
    };
    Some(match f.docs.as_deref().map(str::trim) {
        Some(docs) if !docs.is_empty() => format!("{docs}\n\n{note}"),
        _ => note.to_string(),
    })
}

fn companion(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    d: &Decl,
    fields: &[Field],
) -> Result<(), Vec<GenDiagnostic>> {
    let base = fc.rt("VeldType");
    w.open(format!(
        "public companion object : {base}<{}>({})",
        d.name,
        kt_str(&d.sig)
    ));
    object_schema(w, fc, d, fields)?;
    w.blank();
    let members = Members {
        class: &d.name,
        fields,
        modifier: "override",
        sent: fc.tree.is_sent(d.id),
    };
    members.read(w, fc);
    w.blank();
    members.write(w, fc);
    w.close();
    Ok(())
}

/// `override val schema`, with the rules and the derived fields of the declaration.
fn object_schema(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    d: &Decl,
    fields: &[Field],
) -> Result<(), Vec<GenDiagnostic>> {
    let s = fc.rt("Schema");
    let hooks = rules::hooks(fc, d)?;
    w.open(format!("override val schema: {s} by lazy"));
    if fields.is_empty() && hooks.is_empty() {
        w.line(format!("{s}.obj()"));
        w.close();
        return Ok(());
    }
    w.open_with(format!("{s}.obj"), "(");
    for f in fields {
        let args = field_schema(fc, f);
        call(w, &format!("{s}.field"), &args, ",");
    }
    for h in &hooks {
        h.write(w);
    }
    w.close_with(")");
    w.close();
    Ok(())
}

fn field_schema(fc: &mut FileCtx<'_, '_>, f: &Field) -> Vec<String> {
    let mut args = vec![kt_str(&f.wire), schema(fc, &f.ty, &f.constraints)];
    if f.optional {
        args.push("optional = true".into());
    }
    if let Some(l) = &f.default {
        let wire = wire_default(&f.ty, l);
        args.push(format!("default = {}", json_literal(fc, &wire)));
    }
    if f.server_set() || f.derived.is_some() {
        args.push("serverSet = true".into());
    }
    if f.derived.is_some() {
        args.push("derived = true".into());
    }
    args
}

/// The class whose members `read` and `write` convert.
struct Members<'a> {
    class: &'a str,
    fields: &'a [Field],
    /// The visibility of the two functions, or `override`.
    modifier: &'static str,
    /// Whether a request can carry the class: a field the server sets may be absent there.
    sent: bool,
}

impl Members<'_> {
    /// `fun read(json: Json): X`.
    fn read(&self, w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>) {
        let Self {
            class, modifier, ..
        } = self;
        let json = fc.rt("Json");
        let head = format!("{modifier} fun read(json: {json}): {class}");
        if self.fields.is_empty() {
            w.line(format!("{head} = {class}()"));
            return;
        }
        let codecs = fc.rt("Codecs");
        w.open(head);
        w.line(format!("val o = {codecs}.members(json)"));
        w.open_with(format!("return {class}"), "(");
        for (f, name) in self.fields.iter().zip(properties(self.fields)) {
            let get = if nullable(f, self.sent) { "opt" } else { "req" };
            let c = codec(fc, &f.ty);
            w.line(format!("{name} = o.{get}({}, {c}),", kt_str(&f.wire)));
        }
        w.close_with(")");
        w.close();
    }

    /// `fun write(value: X): Json`.
    fn write(&self, w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>) {
        let Self {
            class, modifier, ..
        } = self;
        let json = fc.rt("Json");
        let head = format!("{modifier} fun write(value: {class}): {json}");
        if self.fields.is_empty() {
            w.line(format!("{head} = {json}.obj()"));
            return;
        }
        w.open_with(format!("{head} = {json}.obj"), "(");
        for (f, name) in self.fields.iter().zip(properties(self.fields)) {
            let c = codec(fc, &f.ty);
            let value = if nullable(f, self.sent) {
                format!("value.{name}?.let({c}::write)")
            } else {
                format!("{c}.write(value.{name})")
            };
            w.line(format!("{} to {value},", kt_str(&f.wire)));
        }
        w.close_with(")");
    }
}

fn error(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    d: &Decl,
    status: u16,
) -> Result<(), Vec<GenDiagnostic>> {
    let fields = d.fields();
    if fields.len() > MAX_FIELDS {
        return Err(unsupported(
            d,
            &format!("has more than {MAX_FIELDS} fields"),
        ));
    }
    let (base, int, string) = (fc.rt("VeldError"), fc.kt("Int"), fc.kt("String"));
    kdoc(w, d.docs.as_deref());
    deprecated(w, d.deprecated.as_deref());
    w.open_with(format!("public class {} internal constructor", d.name), "(");
    w.line("override val data: Data,");
    w.line(format!("status: {int},"));
    w.line(format!("op: {string}?,"));
    w.close_with(format!(
        ") : {base}(Companion.sig, {}, status, op) {{",
        kt_str(&d.name)
    ));
    w.indent();
    let default = if fields.is_empty() { " = Data()" } else { "" };
    w.line("/** The error as nobody raised it yet: its declared status and no operation. */");
    w.line(format!(
        "public constructor(data: Data{default}) : this(data, Companion.defaultStatus, null)"
    ));
    w.blank();
    w.line(format!(
        "override fun veldCanonical(): {string} = Companion.write(data).canonical()"
    ));
    w.blank();
    w.line("/** What the error says. */");
    if fields.is_empty() {
        w.open("public class Data");
        let mut inner = writer();
        no_members(&mut inner, fc, "Data");
        w.line(inner.finish().trim());
        w.close();
    } else {
        w.open_with("public data class Data", "(");
        properties_of(w, fc, fields, false)?;
        w.close_with(")");
    }
    w.blank();
    error_companion(w, fc, d, status)?;
    w.close();
    Ok(())
}

fn error_companion(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    d: &Decl,
    status: u16,
) -> Result<(), Vec<GenDiagnostic>> {
    let (base, json) = (fc.rt("VeldErrorType"), fc.rt("Json"));
    let (int, string) = (fc.kt("Int"), fc.kt("String"));
    let name = &d.name;
    w.open(format!(
        "public companion object : {base}<{name}>({}, {status})",
        kt_str(&d.sig)
    ));
    object_schema(w, fc, d, d.fields())?;
    w.blank();
    w.line(format!(
        "override fun create(data: {json}, status: {int}, op: {string}?): {name} = {name}(read(data), status, op)"
    ));
    w.blank();
    let members = Members {
        class: "Data",
        fields: d.fields(),
        modifier: "private",
        sent: false,
    };
    members.read(w, fc);
    w.blank();
    members.write(w, fc);
    w.close();
    Ok(())
}

fn enumeration(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, d: &Decl, e: &Enum) {
    let (value, string) = (fc.rt("VeldValue"), fc.kt("String"));
    let names = entries(e);
    kdoc(w, d.docs.as_deref());
    deprecated(w, d.deprecated.as_deref());
    w.open_with(format!("public enum class {}", d.name), "(");
    w.line("/** The value on the wire. */");
    w.line(format!("public val wire: {string},"));
    w.close_with(format!(") : {value} {{"));
    w.indent();
    for (v, name) in e.variants.iter().zip(&names) {
        kdoc(w, v.docs.as_deref());
        deprecated(w, v.deprecated.as_deref());
        w.line(format!("{name}({}),", kt_str(&v.wire)));
    }
    w.line(";");
    w.blank();
    w.line(format!("override fun veldSig(): {string} = Companion.sig"));
    w.blank();
    w.line(format!(
        "override fun veldCanonical(): {string} = Companion.toJson(this)"
    ));
    if !e.flows.is_empty() {
        machine(w, fc, d, e, &names);
    }
    w.blank();
    enum_companion(w, fc, d, e);
    w.close();
}

fn enum_companion(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, d: &Decl, e: &Enum) {
    let name = &d.name;
    let (base, s, json) = (fc.rt("VeldType"), fc.rt("Schema"), fc.rt("Json"));
    let (codecs, string) = (fc.rt("Codecs"), fc.kt("String"));
    w.open(format!(
        "public companion object : {base}<{name}>({})",
        kt_str(&d.sig)
    ));
    w.line(format!(
        "override val schema: {s} by lazy {{ {s}.enumOf(values().map {{ it.wire }}) }}"
    ));
    w.blank();
    w.line("/** The entry with this value on the wire, or `null`. */");
    w.line("@JvmStatic");
    w.line(format!(
        "public fun fromWire(wire: {string}): {name}? = values().firstOrNull {{ it.wire == wire }}"
    ));
    w.blank();
    w.line(format!("override fun read(json: {json}): {name} ="));
    w.indent();
    w.line(format!(
        "fromWire({codecs}.string.read(json)) ?: {codecs}.refuse(\"{name}\")"
    ));
    w.dedent();
    w.blank();
    w.line(format!(
        "override fun write(value: {name}): {json} = {json}.of(value.wire)"
    ));
    if e.flows.iter().any(Flow::is_timed) {
        timed_moves(w, fc, d, e);
    }
    w.close();
}

/// `nextStates()`, `canTransition(to)` and `isFinal` of a state machine (`spec/rules.md` section
/// 10.3).
fn machine(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, d: &Decl, e: &Enum, names: &[String]) {
    let (list, boolean) = (fc.kt("List"), fc.kt("Boolean"));
    let entry = |variant: &str| {
        let at = e.variants.iter().position(|v| v.name == variant);
        at.and_then(|i| names.get(i).cloned()).unwrap_or_default()
    };
    w.blank();
    w.line("/** The states that can follow this one, in the order of the edges. */");
    w.open(format!(
        "public fun nextStates(): {list}<{}> = when (this)",
        d.name
    ));
    for (v, name) in e.variants.iter().zip(names) {
        let next: Vec<String> = e
            .flows
            .iter()
            .filter(|f| f.from == v.name)
            .map(|f| entry(&f.to))
            .collect();
        let next = if next.is_empty() {
            "emptyList()".to_string()
        } else {
            format!("listOf({})", next.join(", "))
        };
        w.line(format!("{name} -> {next}"));
    }
    w.close();
    w.blank();
    w.line("/** Whether [to] can follow this state. */");
    w.line(format!(
        "public fun canTransition(to: {}): {boolean} = to in nextStates()",
        d.name
    ));
    w.blank();
    w.line("/** Whether this state is declared final. */");
    let finals: Vec<String> = e
        .finals
        .iter()
        .map(|f| format!("this == {}", entry(f)))
        .collect();
    let is_final = if finals.is_empty() {
        "false".to_string()
    } else {
        finals.join(" || ")
    };
    w.line(format!("public val isFinal: {boolean} get() = {is_final}"));
}

/// The timed edges (`spec/platform.md` section 10.1), so an app can show "expires in 3 hours". A
/// flagged edge is listed too: the server still decides.
fn timed_moves(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, d: &Decl, e: &Enum) {
    let (list, timed) = (fc.kt("List"), fc.rt("TimedMove"));
    w.blank();
    w.line("/** The moves that wait: how long a value must have been in the first state. */");
    w.line("@JvmStatic");
    w.open_with(
        format!(
            "public fun timedMoves(): {list}<{timed}<{}>> = listOf",
            d.name
        ),
        "(",
    );
    for f in &e.flows {
        let Some(ms) = f.after_ms.as_ref().and_then(|t| t.parse().ok()) else {
            continue;
        };
        let (from, to) = (enum_entry(fc, d.id, &f.from), enum_entry(fc, d.id, &f.to));
        w.line(format!(
            "{timed}({}, {}, {}),",
            from.unwrap_or_default(),
            to.unwrap_or_default(),
            crate::types::long(ms)
        ));
    }
    w.close_with(")");
}

fn union(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, d: &Decl, u: &Union) {
    let (value, string) = (fc.rt("VeldValue"), fc.kt("String"));
    let arms = arm_names(fc.tree.ir, d, u);
    kdoc(w, d.docs.as_deref());
    deprecated(w, d.deprecated.as_deref());
    w.open(format!("public sealed interface {} : {value}", d.name));
    w.line(format!("override fun veldSig(): {string} = Companion.sig"));
    w.blank();
    w.line(format!(
        "override fun veldCanonical(): {string} = Companion.toJson(this)"
    ));
    for (arm, name) in u.arms.iter().zip(&arms) {
        let ty = fc.decl(arm.decl);
        w.blank();
        kdoc(w, Some(&format!("The arm `{}`.", arm.label)));
        w.line(format!(
            "public data class {}(public val value: {ty}) : {}",
            quoted(name),
            d.name
        ));
    }
    w.blank();
    union_companion(w, fc, d, u, &arms);
    w.close();
}

fn union_companion(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    d: &Decl,
    u: &Union,
    arms: &[String],
) {
    let name = &d.name;
    let (base, s, json) = (fc.rt("VeldType"), fc.rt("Schema"), fc.rt("Json"));
    let codecs = fc.rt("Codecs");
    let key = kt_str(&u.discriminator);
    w.open(format!(
        "public companion object : {base}<{name}>({})",
        kt_str(&d.sig)
    ));
    w.open(format!("override val schema: {s} by lazy"));
    w.open_with(format!("{s}.union"), "(");
    w.line(format!("{key},"));
    for arm in &u.arms {
        let ty = fc.decl(arm.decl);
        w.line(format!(
            "{s}.arm({}) {{ {ty}.schema }},",
            kt_str(&arm.label)
        ));
    }
    w.close_with(")");
    w.close();
    w.blank();
    w.open(format!(
        "override fun read(json: {json}): {name} = when ({codecs}.label(json, {key}))"
    ));
    for (arm, class) in u.arms.iter().zip(arms) {
        let ty = fc.decl(arm.decl);
        w.line(format!(
            "{} -> {}({ty}.read(json))",
            kt_str(&arm.label),
            quoted(class)
        ));
    }
    w.line(format!("else -> {codecs}.refuse(\"{name}\")"));
    w.close();
    w.blank();
    w.open(format!(
        "override fun write(value: {name}): {json} = when (value)"
    ));
    for (arm, class) in u.arms.iter().zip(arms) {
        let ty = fc.decl(arm.decl);
        w.line(format!(
            "is {} -> {codecs}.labelled({ty}.write(value.value), {key}, {})",
            quoted(class),
            kt_str(&arm.label)
        ));
    }
    w.close();
    w.close();
}
