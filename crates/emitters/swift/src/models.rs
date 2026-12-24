//! The declarations of the contract: models, enums, unions, errors and constants.

use veld_codegen::{CodeWriter, GenDiagnostic};
use veld_ir::{Const, Decl, DeclId, DeclKind, Enum, ErrorDecl, Field, Type, Union};

use crate::names;
use crate::rules;
use crate::tree::{Form, Tree};
use crate::types::{
    bad_literal, default_json, field_idents, read_fn, schema_expr, swift_type, typed_literal,
    write_fn,
};
use crate::util::{doc_comment, doc_text, swift_str};

/// The Swift names of the variants of an enum, in order.
fn case_idents(e: &Enum) -> Vec<String> {
    let reserved: &[&str] = if e.has_timed_edge() {
        &["timedMoves"]
    } else {
        &[]
    };
    let cases = e.variants.iter().map(|v| names::case(&v.name, reserved));
    names::unique(cases.collect())
}

/// The Swift name of the variant `name` of an enum declaration.
#[must_use]
pub fn case_of(d: &Decl, name: &str) -> Option<String> {
    let DeclKind::Enum(e) = &d.kind else {
        return None;
    };
    let i = e.variants.iter().position(|v| v.name == name)?;
    case_idents(e).into_iter().nth(i)
}

/// Writes one declaration that is not a constant.
pub fn write_decl(w: &mut CodeWriter, tree: &Tree<'_>, id: DeclId, diags: &mut Vec<GenDiagnostic>) {
    let d = tree.ir.decl(id);
    match &d.kind {
        DeclKind::Model(m) => write_model(w, tree, d, &m.fields, diags),
        DeclKind::Error(e) => write_error(w, tree, d, e, diags),
        DeclKind::Enum(e) => write_enum(w, tree, d, e),
        DeclKind::Union(u) => write_union(w, tree, d, u),
        // Constants are written with the namespace; a client generates nothing for events.
        DeclKind::Const(_) | DeclKind::Event(_) => {}
    }
}

/// `public static let maxItems: Int32 = 50`, inside the namespace.
pub fn write_const(
    w: &mut CodeWriter,
    tree: &Tree<'_>,
    d: &Decl,
    c: &Const,
    diags: &mut Vec<GenDiagnostic>,
) {
    let Some(value) = typed_literal(tree, &c.ty, &c.value) else {
        diags.push(bad_literal(d, "the constant"));
        return;
    };
    doc_comment(
        w,
        doc_text(d.docs.as_deref(), d.deprecated.as_deref()).as_deref(),
    );
    w.line(format!("// sig: {}", d.sig));
    w.line(format!(
        "public static let {}: {} = {value}",
        tree.short_name(d.id),
        swift_type(tree, &c.ty, Form::Full)
    ));
}

/// One property of a struct.
struct Property<'a> {
    field: &'a Field,
    ident: String,
    ty: String,
    /// Whether the property is `T?`.
    optional: bool,
    boxed: bool,
    /// The default of the `init` parameter.
    default: Option<String>,
}

/// The properties of a declaration in one of its forms.
fn properties<'a>(
    tree: &Tree<'_>,
    d: &Decl,
    fields: &'a [Field],
    form: Form,
    diags: &mut Vec<GenDiagnostic>,
) -> Vec<Property<'a>> {
    let mut out = Vec::new();
    for (field, ident) in fields.iter().zip(field_idents(fields)) {
        if form == Form::Input && (field.server_set() || field.derived.is_some()) {
            continue;
        }
        let optional = field.optional || form == Form::Draft;
        let default = match &field.default {
            Some(l) if !optional => {
                let value = typed_literal(tree, &field.ty, l);
                if value.is_none() && form == Form::Full {
                    diags.push(bad_literal(d, &format!("the default of `{}`", field.name)));
                }
                value
            }
            Some(_) | None => optional.then(|| "nil".to_string()),
        };
        let base = swift_type(tree, &field.ty, form);
        out.push(Property {
            field,
            ident,
            ty: if optional { format!("{base}?") } else { base },
            optional,
            boxed: tree.needs_box(d.id, &field.ty),
            default,
        });
    }
    out
}

/// The documentation of a field, and who sets it when a request leaves it out.
fn field_docs(f: &Field) -> Option<String> {
    let note = match (&f.derived, f.server_set()) {
        (Some(_), _) => "Computed by the server; never sent.",
        (None, true) => "Set by the server; never sent.",
        (None, false) => return doc_text(f.docs.as_deref(), f.deprecated.as_deref()),
    };
    let docs = f.docs.as_deref().map(str::trim_end);
    let docs = docs.filter(|d| !d.is_empty());
    let docs = docs.map_or_else(|| note.to_string(), |d| format!("{d}\n\n{note}"));
    doc_text(Some(&docs), f.deprecated.as_deref())
}

fn write_properties(w: &mut CodeWriter, props: &[Property<'_>]) {
    for p in props {
        let f = p.field;
        doc_comment(w, field_docs(f).as_deref());
        let wrapper = if p.boxed { "@Boxed " } else { "" };
        w.line(format!("{wrapper}public var {}: {}", p.ident, p.ty));
    }
}

fn write_init(w: &mut CodeWriter, props: &[Property<'_>]) {
    if props.is_empty() {
        w.line("public init() {}");
        return;
    }
    let params: Vec<String> = props
        .iter()
        .map(|p| match &p.default {
            Some(value) => format!("{}: {} = {value}", names::label(&p.ident), p.ty),
            None => format!("{}: {}", names::label(&p.ident), p.ty),
        })
        .collect();
    let one_line = params.join(", ");
    if one_line.len() <= 80 {
        w.open(format!("public init({one_line})"));
    } else {
        w.line("public init(").indent();
        for (i, p) in params.iter().enumerate() {
            let comma = if i + 1 < params.len() { "," } else { "" };
            w.line(format!("{p}{comma}"));
        }
        w.dedent().line(") {").indent();
    }
    for p in props {
        w.line(format!("self.{0} = {0}", p.ident));
    }
    w.close();
}

/// `static func read` over the members of an object, returning a `target`.
fn write_read(w: &mut CodeWriter, tree: &Tree<'_>, head: &str, props: &[Property<'_>], form: Form) {
    w.open(head);
    if props.is_empty() {
        w.line("_ = try reader.object()");
        w.line("return .init()");
        w.close();
        return;
    }
    w.line(".init(").indent();
    for (i, p) in props.iter().enumerate() {
        let read = read_fn(tree, &p.field.ty, form);
        let wire = swift_str(&p.field.wire);
        let value = match (&p.default, p.optional) {
            // What is there for a computed field is not looked at: it is computed again.
            _ if form == Form::Draft && p.field.derived.is_some() => {
                format!("try? reader.optional({wire}, {read})")
            }
            (_, true) => format!("try reader.optional({wire}, {read})"),
            (Some(default), false) => {
                format!("try reader.value({wire}, {read}, default: {default})")
            }
            (None, false) => format!("try reader.required({wire}, {read})"),
        };
        let end = if i + 1 < props.len() { "," } else { ")" };
        w.line(format!("{}: {value}{end}", names::label(&p.ident)));
    }
    w.dedent();
    w.close();
}

fn write_write(
    w: &mut CodeWriter,
    tree: &Tree<'_>,
    head: &str,
    props: &[Property<'_>],
    form: Form,
) {
    w.open(head);
    if props.is_empty() {
        w.line(".object(JsonObject())");
        w.close();
        return;
    }
    w.line("var object = JsonObject()");
    for p in props {
        let write = write_fn(tree, &p.field.ty, form);
        let wire = swift_str(&p.field.wire);
        let ident = &p.ident;
        w.line(if p.optional {
            format!("object[{wire}] = value.{ident}.map({write})")
        } else {
            format!("object[{wire}] = {write}(value.{ident})")
        });
    }
    w.line("return .object(object)");
    w.close();
}

/// The schema of an object, with its rules when the declaration has any.
fn write_schema(w: &mut CodeWriter, tree: &Tree<'_>, fields: &[Field], rules: bool) {
    if fields.is_empty() {
        w.line(format!(
            "public static let schema = VeldSchema.object([]{})",
            if rules { ", rules: rules" } else { "" }
        ));
        return;
    }
    w.line("public static let schema = VeldSchema.object(")
        .indent();
    w.line("[").indent();
    for f in fields {
        let mut args = vec![swift_str(&f.wire), schema_expr(tree, &f.ty, &f.constraints)];
        if f.optional {
            args.push("optional: true".into());
        }
        if let Some(l) = &f.default {
            args.push(format!("default: {}", default_json(f, l)));
        }
        if f.server_set() {
            args.push("serverSet: true".into());
        }
        if f.derived.is_some() {
            args.push("derived: true".into());
        }
        w.line(format!(".init({}),", args.join(", ")));
    }
    w.dedent();
    w.line(if rules { "], rules: rules)" } else { "])" });
    w.dedent();
}

const READ: &str = "public static func read(_ reader: VeldReader) throws -> Self";
const WRITE: &str = "public static func write(_ value: Self) -> Json";

fn write_model(
    w: &mut CodeWriter,
    tree: &Tree<'_>,
    d: &Decl,
    fields: &[Field],
    diags: &mut Vec<GenDiagnostic>,
) {
    let name = tree.type_name(d.id);
    let props = properties(tree, d, fields, Form::Full, diags);
    w.open(format!("extension {}", tree.namespace(d.package)));
    doc_comment(
        w,
        doc_text(d.docs.as_deref(), d.deprecated.as_deref()).as_deref(),
    );
    w.open(format!(
        "public struct {}: Sendable, Hashable",
        tree.short_name(d.id)
    ));
    write_properties(w, &props);
    if !props.is_empty() {
        w.blank();
    }
    write_init(w, &props);
    w.close().close().blank();

    let ruled = rules::has_rules(d);
    w.open(format!("extension {name}: VeldValue"));
    w.line(format!("public static let sig = {}", swift_str(&d.sig)));
    w.blank();
    write_schema(w, tree, fields, ruled);
    w.blank();
    write_read(w, tree, READ, &props, Form::Full);
    w.blank();
    write_write(w, tree, WRITE, &props, Form::Full);
    w.close();
    if ruled {
        w.blank();
        rules::write_rule_set(w, tree, d, diags);
    }
    if tree.has_input(d.id) {
        write_input(w, tree, d, fields);
    }
    if tree.has_draft(d.id) {
        write_draft(w, tree, d, fields);
    }
}

/// The value of a request: without the fields the server sets or computes.
fn write_input(w: &mut CodeWriter, tree: &Tree<'_>, d: &Decl, fields: &[Field]) {
    let name = tree.type_name(d.id);
    // Problems of the defaults were reported for the full type.
    let props = properties(tree, d, fields, Form::Input, &mut Vec::new());
    w.blank().open(format!("extension {name}"));
    w.line(format!(
        "/// A `{}` in a request: without the fields the server sets or computes.",
        d.name
    ));
    w.open("public struct Input: Sendable, Hashable");
    write_properties(w, &props);
    if !props.is_empty() {
        w.blank();
    }
    write_init(w, &props);
    write_conversion(w, tree, &name, &props, Form::Input);
    w.close().close().blank();
    write_form_conformance(w, tree, d, &props, Form::Input);
}

/// A value that is being filled in, for the partial check of a form.
fn write_draft(w: &mut CodeWriter, tree: &Tree<'_>, d: &Decl, fields: &[Field]) {
    let name = tree.type_name(d.id);
    let props = properties(tree, d, fields, Form::Draft, &mut Vec::new());
    w.blank().open(format!("extension {name}"));
    w.line(format!(
        "/// A `{}` that is still being filled in, such as a form. `check()` gives the rules the",
        d.name
    ));
    w.line("/// filled-in part breaks; `derive()` computes the fields that follow from it.");
    w.open("public struct Draft: Sendable, Hashable");
    write_properties(w, &props);
    if !props.is_empty() {
        w.blank();
    }
    write_init(w, &props);
    write_conversion(w, tree, &name, &props, Form::Draft);
    w.close().close().blank();
    write_form_conformance(w, tree, d, &props, Form::Draft);
}

/// `init(_ value: Full)` of an `Input` or a `Draft`.
fn write_conversion(
    w: &mut CodeWriter,
    tree: &Tree<'_>,
    full: &str,
    props: &[Property<'_>],
    form: Form,
) {
    w.blank();
    if props.is_empty() {
        w.line(format!("public init(_ value: {full}) {{}}"));
        return;
    }
    w.open(format!("public init(_ value: {full})"));
    for p in props {
        let from = format!("value.{}", p.ident);
        let converted = if p.field.optional {
            match convert(tree, &p.field.ty, form, "$0") {
                Some(code) => format!("{from}.map {{ {code} }}"),
                None => from,
            }
        } else {
            convert(tree, &p.field.ty, form, &from).unwrap_or(from)
        };
        w.line(format!("self.{} = {converted}", p.ident));
    }
    w.close();
}

/// The conversion of a full value to one of its forms, `None` when they are the same type.
fn convert(tree: &Tree<'_>, ty: &Type, form: Form, value: &str) -> Option<String> {
    match ty {
        Type::Scalar(_) => None,
        Type::List(t) => {
            convert(tree, t, form, "$0").map(|code| format!("{value}.map {{ {code} }}"))
        }
        Type::Map(t) => {
            convert(tree, t, form, "$0").map(|code| format!("{value}.mapValues {{ {code} }}"))
        }
        Type::Page(t) => {
            convert(tree, t, form, "$0").map(|code| format!("{value}.map {{ {code} }}"))
        }
        Type::Decl(id) => {
            let name = tree.form_name(*id, form);
            (name != tree.type_name(*id)).then(|| format!("{name}({value})"))
        }
    }
}

/// The name of a form inside the type it is a form of, and the protocol it conforms to.
fn nested(form: Form) -> (&'static str, &'static str) {
    match form {
        Form::Draft => ("Draft", "VeldDraft"),
        Form::Input | Form::Full => ("Input", "VeldInput"),
    }
}

fn write_form_conformance(
    w: &mut CodeWriter,
    tree: &Tree<'_>,
    d: &Decl,
    props: &[Property<'_>],
    form: Form,
) {
    let name = tree.type_name(d.id);
    let (own, protocol) = nested(form);
    w.open(format!("extension {name}.{own}: {protocol}"));
    if form == Form::Input {
        w.line(format!("public static let sig = {name}.sig"));
    }
    w.line(format!("public static let schema = {name}.schema"));
    w.blank();
    write_read(w, tree, READ, props, form);
    w.blank();
    write_write(w, tree, WRITE, props, form);
    w.close();
}

fn write_enum(w: &mut CodeWriter, tree: &Tree<'_>, d: &Decl, e: &Enum) {
    let idents = case_idents(e);
    w.open(format!("extension {}", tree.namespace(d.package)));
    doc_comment(
        w,
        doc_text(d.docs.as_deref(), d.deprecated.as_deref()).as_deref(),
    );
    w.open(format!(
        "public enum {}: String, Sendable, Hashable, CaseIterable",
        tree.short_name(d.id)
    ));
    for (v, ident) in e.variants.iter().zip(&idents) {
        doc_comment(
            w,
            doc_text(v.docs.as_deref(), v.deprecated.as_deref()).as_deref(),
        );
        if names::bare(ident) == v.wire {
            w.line(format!("case {ident}"));
        } else {
            w.line(format!("case {ident} = {}", swift_str(&v.wire)));
        }
    }
    w.close().close().blank();
    w.open(format!("extension {}: VeldValue", tree.type_name(d.id)));
    w.line(format!("public static let sig = {}", swift_str(&d.sig)));
    w.line("public static let schema = VeldSchema.enumeration(allCases.map(\\.rawValue))");
    w.blank();
    w.line(format!("{READ} {{ try Read.enumeration(reader) }}"));
    w.blank();
    w.line(format!("{WRITE} {{ Write.enumeration(value) }}"));
    w.close();
    if e.is_state_machine() {
        w.blank();
        crate::machine::write_helpers(w, &tree.type_name(d.id), e, &idents);
    }
}

pub fn arm_idents(u: &Union) -> Vec<String> {
    names::unique(u.arms.iter().map(|a| names::case(&a.label, &[])).collect())
}

fn write_union(w: &mut CodeWriter, tree: &Tree<'_>, d: &Decl, u: &Union) {
    let name = tree.type_name(d.id);
    w.open(format!("extension {}", tree.namespace(d.package)));
    doc_comment(
        w,
        doc_text(d.docs.as_deref(), d.deprecated.as_deref()).as_deref(),
    );
    write_union_cases(w, tree, d.id, u, Form::Full);
    w.close().blank();
    w.open(format!("extension {name}: VeldValue"));
    w.line(format!("public static let sig = {}", swift_str(&d.sig)));
    w.blank();
    w.line("public static let schema = VeldSchema.union(")
        .indent();
    w.line(format!("{},", swift_str(&u.discriminator)));
    w.line("[").indent();
    for a in &u.arms {
        w.line(format!(
            ".init({}, .of({}.self)),",
            swift_str(&a.label),
            tree.type_name(a.decl)
        ));
    }
    w.dedent().line("])").dedent();
    w.blank();
    write_union_codec(w, tree, u, Form::Full);
    w.close();
    if tree.has_input(d.id) {
        write_union_form(w, tree, d, u, Form::Input);
    }
    if tree.has_draft(d.id) {
        write_union_form(w, tree, d, u, Form::Draft);
    }
}

fn write_union_form(w: &mut CodeWriter, tree: &Tree<'_>, d: &Decl, u: &Union, form: Form) {
    let name = tree.type_name(d.id);
    let (own, protocol) = nested(form);
    let docs = match form {
        Form::Draft => "that is still being filled in",
        Form::Input | Form::Full => "in a request: without the fields the server sets or computes",
    };
    w.blank().open(format!("extension {name}"));
    w.line(format!("/// A `{}` {docs}.", d.name));
    write_union_cases(w, tree, d.id, u, form);
    w.close().blank();
    w.open(format!("extension {name}.{own}: {protocol}"));
    if form == Form::Input {
        w.line(format!("public static let sig = {name}.sig"));
    }
    w.line(format!("public static let schema = {name}.schema"));
    w.blank();
    write_union_codec(w, tree, u, form);
    w.close();
}

fn write_union_cases(w: &mut CodeWriter, tree: &Tree<'_>, id: DeclId, u: &Union, form: Form) {
    let name = match form {
        Form::Full => tree.short_name(id),
        Form::Input | Form::Draft => nested(form).0,
    };
    let indirect = if tree.is_indirect(id) {
        "indirect "
    } else {
        ""
    };
    w.open(format!("public {indirect}enum {name}: Sendable, Hashable"));
    let idents = arm_idents(u);
    for (a, ident) in u.arms.iter().zip(&idents) {
        w.line(format!("case {ident}({})", tree.form_name(a.decl, form)));
    }
    if form != Form::Full {
        w.blank();
        w.open(format!("public init(_ value: {})", tree.type_name(id)));
        w.line("switch value {");
        for (a, ident) in u.arms.iter().zip(&idents) {
            let ty = Type::Decl(a.decl);
            let inner = convert(tree, &ty, form, "value").unwrap_or_else(|| "value".into());
            w.line(format!(
                "case .{ident}(let value): self = .{ident}({inner})"
            ));
        }
        w.line("}");
        w.close();
    }
    w.close();
}

fn write_union_codec(w: &mut CodeWriter, tree: &Tree<'_>, u: &Union, form: Form) {
    let disc = swift_str(&u.discriminator);
    let idents = arm_idents(u);
    w.open(READ);
    w.line(format!(
        "switch try reader.required({disc}, Read.string) {{"
    ));
    for (a, ident) in u.arms.iter().zip(&idents) {
        w.line(format!(
            "case {}: return .{ident}(try {}.read(reader))",
            swift_str(&a.label),
            tree.form_name(a.decl, form)
        ));
    }
    w.line(format!("default: throw reader.unknownArm({disc})"));
    w.line("}");
    w.close();
    w.blank();
    w.open(WRITE);
    w.line("switch value {");
    for (a, ident) in u.arms.iter().zip(&idents) {
        w.line(format!(
            "case .{ident}(let value): return Write.arm({disc}, {}, {}.write(value))",
            swift_str(&a.label),
            tree.form_name(a.decl, form)
        ));
    }
    w.line("}");
    w.close();
}

fn write_error(
    w: &mut CodeWriter,
    tree: &Tree<'_>,
    d: &Decl,
    e: &ErrorDecl,
    diags: &mut Vec<GenDiagnostic>,
) {
    let fields = &e.fields.fields;
    let props = properties(tree, d, fields, Form::Full, diags);
    w.open(format!("extension {}", tree.namespace(d.package)));
    doc_comment(
        w,
        doc_text(d.docs.as_deref(), d.deprecated.as_deref()).as_deref(),
    );
    w.open(format!(
        "public struct {}: Sendable, Hashable",
        tree.short_name(d.id)
    ));
    w.open("public struct Payload: Sendable, Hashable");
    write_properties(w, &props);
    if !props.is_empty() {
        w.blank();
    }
    write_init(w, &props);
    w.close().blank();
    w.line("public var data: Payload");
    w.line("public var context: VeldErrorContext");
    w.blank();
    let status = match e.default_status {
        Some(s) => format!("status: Int = {s}"),
        None => "status: Int".to_string(),
    };
    let empty = if props.iter().all(|p| p.default.is_some()) {
        " = Payload()"
    } else {
        ""
    };
    w.open(format!("public init(_ data: Payload{empty}, {status})"));
    w.line("self.data = data");
    w.line("context = VeldErrorContext(status: status)");
    w.close();
    w.close().close().blank();

    w.open(format!("extension {}: VeldError", tree.type_name(d.id)));
    w.line(format!("public static let sig = {}", swift_str(&d.sig)));
    w.line(format!("public static let title = {}", swift_str(&d.name)));
    w.blank();
    write_schema(w, tree, fields, false);
    w.blank();
    write_read(
        w,
        tree,
        "public static func readPayload(_ reader: VeldReader) throws -> Payload",
        &props,
        Form::Full,
    );
    w.blank();
    write_write(
        w,
        tree,
        "public static func writePayload(_ value: Payload) -> Json",
        &props,
        Form::Full,
    );
    w.close();
}
