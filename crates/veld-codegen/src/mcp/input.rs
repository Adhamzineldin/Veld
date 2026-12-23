//! The JSON Schema of the arguments of a tool: one property for each parameter of the endpoint,
//! by its name in the contract, and the declarations they use under `$defs`.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use veld_ir::{Binding, Decl, DeclId, DeclKind, Endpoint, Enum, Field, Ir, Param, Type, Union};

use super::{IDEMPOTENCY_KEY, IF_MATCH, describe};
use crate::json_schema::{apply_constraints, literal_json, put, type_schema};

/// The names of the declarations under `$defs`.
struct Defs<'a> {
    ir: &'a Ir,
    names: BTreeMap<DeclId, String>,
}

impl Defs<'_> {
    fn refer(&self, id: DeclId) -> Value {
        let name = self.names.get(&id).map_or("", String::as_str);
        json!({ "$ref": format!("#/$defs/{name}") })
    }

    fn of(&self, ty: &Type) -> Value {
        type_schema(ty, &|id| self.refer(id))
    }
}

pub(super) fn schema(ir: &Ir, ep: &Endpoint) -> Value {
    let used = reachable(ir, ep);
    let defs = Defs {
        ir,
        names: names(ir, &used),
    };
    let mut props = Map::new();
    let mut required: Vec<&str> = Vec::new();
    for p in &ep.params {
        props.insert(p.name.clone(), param(&defs, p));
        if !p.optional {
            required.push(&p.name);
        }
    }
    if let Some(v) = &ep.rules.version {
        let text = format!(
            "The `{}` of the {} you read, or \"*\" for any. The call fails with PreconditionFailed when it changed since.",
            v.field, v.fact
        );
        props.insert(
            IF_MATCH.into(),
            json!({ "type": "string", "description": text }),
        );
    }
    if let Some(i) = &ep.idempotency {
        props.insert(IDEMPOTENCY_KEY.into(), json!({
            "type": "string",
            "description": "A text you choose for this one action. Send the same one again to repeat a call whose answer you did not get: it is done once.",
        }));
        if i.required {
            required.push(IDEMPOTENCY_KEY);
        }
    }
    let mut out = Map::new();
    out.insert("type".into(), Value::from("object"));
    out.insert("properties".into(), Value::Object(props));
    if !required.is_empty() {
        out.insert("required".into(), json!(required));
    }
    out.insert("additionalProperties".into(), Value::Bool(false));
    if !used.is_empty() {
        let all: Map<String, Value> = used
            .iter()
            .filter_map(|id| Some((defs.names.get(id)?.clone(), declaration(&defs, *id))))
            .collect();
        out.insert("$defs".into(), Value::Object(all));
    }
    Value::Object(out)
}

fn param(defs: &Defs<'_>, p: &Param) -> Value {
    let mut s = defs.of(&p.ty);
    apply_constraints(&mut s, &p.ty, &p.constraints);
    if p.binding == Binding::Header
        && let (Some(m), Some(h)) = (s.as_object_mut(), &p.header)
    {
        put(
            m,
            "description",
            Some(Value::from(format!("Sent as the header `{h}`."))),
        );
    }
    s
}

/// The fields a caller sends: not the ones the server sets or computes.
fn sent(d: &Decl) -> impl Iterator<Item = &Field> {
    d.fields()
        .iter()
        .filter(|f| !f.server_set() && f.derived.is_none())
}

/// Every declaration the arguments can hold, in the order they are first met.
fn reachable(ir: &Ir, ep: &Endpoint) -> Vec<DeclId> {
    let mut out: Vec<DeclId> = Vec::new();
    let mut next: Vec<DeclId> = Vec::new();
    for p in &ep.params {
        p.ty.collect_decls(&mut next);
    }
    while let Some(id) = (!next.is_empty()).then(|| next.remove(0)) {
        if out.contains(&id) {
            continue;
        }
        out.push(id);
        let d = ir.decl(id);
        for f in sent(d) {
            f.ty.collect_decls(&mut next);
        }
        if let DeclKind::Union(u) = &d.kind {
            next.extend(u.arms.iter().map(|a| a.decl));
        }
    }
    out
}

/// The name of each declaration; with its package where two have the same name.
fn names(ir: &Ir, used: &[DeclId]) -> BTreeMap<DeclId, String> {
    used.iter()
        .map(|id| {
            let d = ir.decl(*id);
            let shared = used.iter().filter(|o| ir.decl(**o).name == d.name).count() > 1;
            let name = if shared {
                format!("{}_{}", super::safe(&ir.package(d.package).name), d.name)
            } else {
                d.name.clone()
            };
            (*id, name)
        })
        .collect()
}

fn declaration(defs: &Defs<'_>, id: DeclId) -> Value {
    let d = defs.ir.decl(id);
    let mut s = match &d.kind {
        DeclKind::Enum(e) => enumeration(e),
        DeclKind::Union(u) => union(defs, u),
        DeclKind::Model(_) | DeclKind::Error(_) | DeclKind::Const(_) | DeclKind::Event(_) => {
            model(defs, d)
        }
    };
    if let Some(m) = s.as_object_mut() {
        put(m, "description", describe::declaration(d).map(Value::from));
    }
    s
}

fn enumeration(e: &Enum) -> Value {
    let values: Vec<&str> = e.variants.iter().map(|v| v.wire.as_str()).collect();
    json!({ "type": "string", "enum": values })
}

fn union(defs: &Defs<'_>, u: &Union) -> Value {
    let arms: Vec<Value> = u
        .arms
        .iter()
        .map(|a| {
            json!({ "allOf": [defs.refer(a.decl), {
                "type": "object",
                "properties": { u.discriminator.as_str(): { "const": a.label } },
                "required": [u.discriminator],
            }]})
        })
        .collect();
    json!({ "oneOf": arms })
}

fn model(defs: &Defs<'_>, d: &Decl) -> Value {
    let mut props = Map::new();
    let mut required: Vec<&str> = Vec::new();
    for f in sent(d) {
        props.insert(f.wire.clone(), field(defs, f));
        if !f.optional && f.default.is_none() {
            required.push(&f.wire);
        }
    }
    let mut m = Map::new();
    m.insert("type".into(), Value::from("object"));
    m.insert("properties".into(), Value::Object(props));
    if !required.is_empty() {
        m.insert("required".into(), json!(required));
    }
    Value::Object(m)
}

fn field(defs: &Defs<'_>, f: &Field) -> Value {
    let mut s = defs.of(&f.ty);
    apply_constraints(&mut s, &f.ty, &f.constraints);
    if let Some(m) = s.as_object_mut() {
        put(m, "description", f.docs.clone().map(Value::from));
        if f.deprecated.is_some() {
            m.insert("deprecated".into(), Value::Bool(true));
        }
        let literal = |l| literal_json(&f.ty, l);
        put(m, "default", f.default.as_ref().map(literal));
        put(
            m,
            "examples",
            f.example.as_ref().map(|e| json!([literal(e)])),
        );
    }
    s
}
