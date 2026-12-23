//! The endpoints of services as tools of the Model Context Protocol (`spec/mcp.md`): names,
//! descriptions with the rules in words, and the JSON Schema of the arguments.
//!
//! `veld export mcp` prints them, and the `mcp` option of the TypeScript client writes a server
//! that calls them. Both read this one definition.

mod describe;
mod input;

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use veld_ir::{Auth, AuthKind, Endpoint, Ir, Method, Service, ServiceId};

/// The argument that becomes the `If-Match` of an endpoint with a version guard.
pub const IF_MATCH: &str = "ifMatch";

/// The argument that becomes the key of an `@idempotent` endpoint.
pub const IDEMPOTENCY_KEY: &str = "idempotencyKey";

/// The value of `schema` in the document.
pub const DOCUMENT: &str = "veld.mcp/1";

/// One endpoint as a tool.
#[derive(Debug, Clone)]
pub struct Tool<'a> {
    pub name: String,
    pub service: ServiceId,
    pub endpoint: &'a Endpoint,
    /// The tool as `tools/list` answers it.
    pub definition: Value,
}

/// True when the endpoint is a tool: one answer to one request, and not `@agent(hidden)`.
#[must_use]
pub fn is_offered(ep: &Endpoint) -> bool {
    !(ep.agent_hidden
        || ep.method == Method::Ws
        || ep.success.stream
        || ep.params.iter().any(|p| p.stream))
}

/// The tools of `services`, in the order of the contract.
#[must_use]
pub fn tools<'a>(ir: &'a Ir, services: &[ServiceId]) -> Vec<Tool<'a>> {
    let offered: Vec<(&Service, &Endpoint)> = services
        .iter()
        .map(|id| ir.service(*id))
        .flat_map(|s| s.endpoints.iter().map(move |e| (s, e)))
        .filter(|(_, e)| is_offered(e))
        .collect();
    let names = names(ir, &offered);
    offered
        .into_iter()
        .zip(names)
        .map(|((s, e), name)| Tool {
            definition: definition(ir, s, e, &name),
            name,
            service: s.id,
            endpoint: e,
        })
        .collect()
}

/// The document of `veld export mcp`.
#[must_use]
pub fn document(ir: &Ir, services: &[ServiceId]) -> Value {
    let tools = tools(ir, services);
    let mut auth: BTreeMap<String, (Value, Vec<&str>)> = BTreeMap::new();
    for t in &tools {
        let scheme = scheme(&t.endpoint.auth);
        auth.entry(scheme.to_string())
            .or_insert_with(|| (scheme, Vec::new()))
            .1
            .push(&t.name);
    }
    let auth: Vec<Value> = auth
        .into_values()
        .map(|(mut scheme, names)| {
            scheme["tools"] = json!(names);
            scheme
        })
        .collect();
    let definitions: Vec<&Value> = tools.iter().map(|t| &t.definition).collect();
    json!({ "schema": DOCUMENT, "tools": definitions, "auth": auth })
}

/// `Service_endpoint`; with the package in front where two services would share a name.
fn names(ir: &Ir, offered: &[(&Service, &Endpoint)]) -> Vec<String> {
    let short: Vec<String> = offered
        .iter()
        .map(|(s, e)| format!("{}_{}", s.name, e.name))
        .collect();
    let mut used: BTreeMap<String, usize> = BTreeMap::new();
    offered
        .iter()
        .zip(&short)
        .map(|((s, _), name)| {
            let name = if short.iter().filter(|n| *n == name).count() > 1 {
                format!("{}_{name}", safe(&ir.package(s.package).name))
            } else {
                name.clone()
            };
            let n = used.entry(name.clone()).or_default();
            *n += 1;
            if *n > 1 { format!("{name}_{n}") } else { name }
        })
        .collect()
}

/// A package name in the letters a tool name may have (`@acme/billing` is `acme_billing`).
fn safe(package: &str) -> String {
    package
        .trim_start_matches('@')
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

fn definition(ir: &Ir, s: &Service, e: &Endpoint, name: &str) -> Value {
    json!({
        "name": name,
        "description": describe::endpoint(ir, s, e),
        "inputSchema": input::schema(ir, e),
        "annotations": annotations(e),
        "_meta": {
            "veld/operation": { "method": e.method.as_str(), "path": e.path, "sig": e.sig },
            "veld/auth": scheme(&e.auth),
        },
    })
}

/// The hints of the protocol. A call that does not only read may change something for good, whatever
/// its name says, so a client asks its user first.
fn annotations(e: &Endpoint) -> Value {
    let reads = matches!(e.method, Method::Get | Method::Head | Method::Options);
    let mut m = Map::new();
    m.insert("readOnlyHint".into(), Value::Bool(reads));
    if !reads {
        m.insert("destructiveHint".into(), Value::Bool(true));
        let repeatable =
            matches!(e.method, Method::Put | Method::Delete) || e.idempotency.is_some();
        m.insert("idempotentHint".into(), Value::Bool(repeatable));
    }
    m.insert("openWorldHint".into(), Value::Bool(false));
    Value::Object(m)
}

fn scheme(a: &Auth) -> Value {
    match a.kind {
        AuthKind::None => json!({ "scheme": "none" }),
        AuthKind::Bearer => json!({ "scheme": "bearer" }),
        AuthKind::Basic => json!({ "scheme": "basic" }),
        AuthKind::ApiKey => json!({
            "scheme": "apiKey",
            "header": a.header.as_deref().unwrap_or("X-Api-Key"),
        }),
    }
}
