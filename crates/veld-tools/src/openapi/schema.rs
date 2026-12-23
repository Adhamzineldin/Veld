//! Schema objects: types, constraints, declarations.

use serde_json::{Map, Value, json};
use veld_codegen::json_schema::{self, apply_constraints, literal_json, put};
use veld_ir::{Decl, DeclId, DeclKind, Field, Ir, Type};

/// Component name of a declaration: `<package>.<Name>`, made safe for
/// component keys (`@acme/billing` becomes `acme_billing`).
pub(super) fn schema_name(ir: &Ir, id: DeclId) -> String {
    let d = ir.decl(id);
    let pkg = &ir.package(d.package).name;
    let safe: String = pkg
        .trim_start_matches('@')
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{safe}.{}", d.name)
}

pub(super) fn schema_ref(ir: &Ir, id: DeclId) -> Value {
    json!({ "$ref": format!("#/components/schemas/{}", schema_name(ir, id)) })
}

/// The schema of a type. `Page<T>` is inlined.
pub(super) fn type_schema(ir: &Ir, ty: &Type) -> Value {
    json_schema::type_schema(ty, &|id| schema_ref(ir, id))
}

/// The property schema of one field.
pub(super) fn field_schema(ir: &Ir, f: &Field) -> Value {
    let mut s = type_schema(ir, &f.ty);
    apply_constraints(&mut s, &f.ty, &f.constraints);
    if let Some(m) = s.as_object_mut() {
        put(m, "description", f.docs.clone().map(Value::from));
        if f.deprecated.is_some() {
            m.insert("deprecated".into(), Value::Bool(true));
        }
        if f.server_set() || f.derived.is_some() {
            m.insert("readOnly".into(), Value::Bool(true));
        }
        if let Some(e) = &f.derived {
            // The expression, as the contract reads it (`spec/rules.md` section 17.2): the server
            // computes the value, so a request never carries it and a response always does.
            m.insert(
                "x-veld-derived".into(),
                Value::from(crate::diff::expr_text::expr_text(e)),
            );
        }
        // `spec/rules.md` section 19.3: extensions only where the annotation is.
        if f.pii {
            m.insert("x-veld-pii".into(), Value::Bool(true));
        }
        if f.secret {
            m.insert("x-veld-secret".into(), Value::Bool(true));
        }
        // `spec/platform.md` section 3: the server sets the tenant; a request never carries it.
        if f.tenant {
            m.insert("x-veld-tenant".into(), Value::Bool(true));
        }
        // `spec/platform.md` section 2: the field may be left out of a response for some callers.
        if f.visible.is_some() {
            m.insert("x-veld-visible".into(), Value::Bool(true));
        }
        put(
            m,
            "default",
            f.default.as_ref().map(|d| literal_json(&f.ty, d)),
        );
        put(
            m,
            "examples",
            f.example.as_ref().map(|e| json!([literal_json(&f.ty, e)])),
        );
    }
    s
}

fn object_of(ir: &Ir, fields: &[&Field]) -> Value {
    let mut props = Map::new();
    let mut required = Vec::new();
    for f in fields {
        props.insert(f.wire.clone(), field_schema(ir, f));
        if !f.optional && f.default.is_none() {
            required.push(Value::from(f.wire.clone()));
        }
    }
    let mut m = Map::new();
    m.insert("type".into(), Value::from("object"));
    m.insert("properties".into(), Value::Object(props));
    if !required.is_empty() {
        m.insert("required".into(), Value::Array(required));
    }
    Value::Object(m)
}

fn decorate(m: &mut Map<String, Value>, d: &Decl) {
    put(m, "description", d.docs.clone().map(Value::from));
    if d.deprecated.is_some() {
        m.insert("deprecated".into(), Value::Bool(true));
    }
    m.insert("x-veld-sig".into(), Value::from(d.sig.clone()));
    super::rules::decorate_decl(d, m);
}

pub(super) fn model_schema(ir: &Ir, d: &Decl) -> Value {
    let own: Vec<&Field> = d
        .fields()
        .iter()
        .filter(|f| f.inherited_from.is_none())
        .collect();
    let parent = match &d.kind {
        DeclKind::Model(m) => m.parent,
        DeclKind::Error(_)
        | DeclKind::Enum(_)
        | DeclKind::Union(_)
        | DeclKind::Const(_)
        | DeclKind::Event(_) => None,
    };
    let mut out = match parent {
        Some(p) => json!({ "allOf": [schema_ref(ir, p), object_of(ir, &own)] }),
        None => object_of(ir, &own),
    };
    if let Some(m) = out.as_object_mut() {
        decorate(m, d);
    }
    out
}

fn union_arm(ir: &Ir, discriminator: &str, label: &str, decl: DeclId) -> Value {
    json!({
        "allOf": [
            schema_ref(ir, decl),
            {
                "type": "object",
                "properties": { discriminator: { "const": label } },
                "required": [discriminator],
            },
        ]
    })
}

/// The component schema of a declaration; `None` for constants.
pub(super) fn decl_schema(ir: &Ir, d: &Decl) -> Option<Value> {
    let mut out = match &d.kind {
        DeclKind::Model(_) | DeclKind::Error(_) => return Some(model_schema(ir, d)),
        DeclKind::Enum(e) => json!({
            "type": "string",
            "enum": e.variants.iter().map(|v| Value::from(v.wire.clone())).collect::<Vec<_>>(),
        }),
        DeclKind::Union(u) => {
            let arms: Vec<Value> = u
                .arms
                .iter()
                .map(|a| union_arm(ir, &u.discriminator, &a.label, a.decl))
                .collect();
            let mapping: Map<String, Value> = u
                .arms
                .iter()
                .map(|a| {
                    (
                        a.label.clone(),
                        Value::from(format!("#/components/schemas/{}", schema_name(ir, a.decl))),
                    )
                })
                .collect();
            json!({
                "oneOf": arms,
                "discriminator": { "propertyName": u.discriminator, "mapping": mapping },
            })
        }
        // An event is not a component schema (`spec/events.md` section 13).
        DeclKind::Const(_) | DeclKind::Event(_) => return None,
    };
    if let Some(m) = out.as_object_mut() {
        decorate(m, d);
    }
    Some(out)
}
