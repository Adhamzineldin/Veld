//! The client of a service: one method per endpoint over the `ClientCore` of the runtime.

use veld_codegen::{CodeWriter, FileSet, GenDiagnostic, naming};
use veld_ir::{AuthKind, Binding, Endpoint, Method, Param, Service, Type};

use crate::names;
use crate::package::folder;
use crate::policy::{self, Policies};
use crate::tree::{Form, Tree};
use crate::types::{read_fn, schema_expr, swift_type, write_fn};
use crate::util::{add_file, call, doc_comment, one_line, swift_file, swift_str};

/// The member of the client that holds the runtime.
const CORE: &str = "veldCore";

/// The names the client adds to a request, which a declared parameter must not have.
const IF_MATCH: &str = "ifMatch";
pub const KEY: &str = "idempotencyKey";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Http,
    Sse,
    Ws,
}

pub fn kind(ep: &Endpoint) -> Kind {
    if ep.method == Method::Ws {
        Kind::Ws
    } else if ep.success.stream {
        Kind::Sse
    } else {
        Kind::Http
    }
}

/// The names of the members of a client, by endpoint.
pub struct Members {
    /// The method, in backticks when Swift reserves it.
    pub method: String,
    request: String,
    endpoint: String,
    can: String,
}

pub fn members(svc: &Service) -> Vec<Members> {
    let methods: Vec<String> = [CORE, "init", "service"]
        .iter()
        .map(|n| (*n).to_string())
        .chain(svc.endpoints.iter().map(|e| names::member(&e.name)))
        .collect();
    let all = names::unique(methods);
    let pascal: Vec<String> = svc
        .endpoints
        .iter()
        .map(|e| format!("{}Request", naming::pascal(&e.name)))
        .collect();
    let extra = |prefix: &str, suffix: &str| {
        let own = all.iter().cloned().chain(
            svc.endpoints
                .iter()
                .map(|e| format!("{prefix}{}{suffix}", naming::pascal(&e.name))),
        );
        names::unique(own.collect()).split_off(all.len())
    };
    let endpoints = extra("endpoint", "");
    let cans = extra("can", "");
    all.iter()
        .skip(3)
        .zip(names::unique(pascal))
        .zip(endpoints.into_iter().zip(cans))
        .map(|((method, request), (endpoint, can))| Members {
            method: method.clone(),
            request,
            endpoint,
            can,
        })
        .collect()
}

/// Writes `<Service>Client.swift` for every service.
///
/// # Errors
/// `E0801` for what the client cannot express, `E0899` for a path that is taken.
pub fn emit(
    files: &mut FileSet,
    tree: &Tree<'_>,
    policies: &Policies,
    validate: bool,
    dir: &str,
) -> Result<(), Vec<GenDiagnostic>> {
    let mut diags = Vec::new();
    for id in &tree.services {
        let svc = tree.service(*id);
        let name = tree.client_name(*id);
        let mut w = CodeWriter::with_unit("    ");
        write_client(&mut w, tree, svc, name, validate);
        for (ep, m) in svc.endpoints.iter().zip(members(svc)) {
            refuse_reserved(svc, ep, &mut diags);
            w.blank().line(format!("// MARK: {}", ep.name)).blank();
            w.open(format!("extension {name}"));
            if has_request(ep) {
                write_request(&mut w, tree, ep, &m);
            }
            write_endpoint(&mut w, tree, ep, &m);
            write_method(&mut w, tree, ep, &m);
            if policy::is_guarded(ep) {
                w.blank();
                policy::write_can(&mut w, tree, policies, (svc, ep), &m.can, &mut diags);
            }
            w.close();
        }
        let path = format!("{dir}/{}/{name}.swift", folder(tree, svc.package));
        add_file(files, &path, swift_file(&w.finish()))?;
    }
    if diags.is_empty() { Ok(()) } else { Err(diags) }
}

fn write_client(w: &mut CodeWriter, tree: &Tree<'_>, svc: &Service, name: &str, validate: bool) {
    let docs = match svc.docs.as_deref().map(str::trim_end) {
        Some(d) if !d.is_empty() => format!("{d}\n\nThe client of the service `{}`.", svc.name),
        _ => format!("The client of the service `{}`.", svc.name),
    };
    doc_comment(w, Some(&docs));
    w.open(format!("public struct {name}: Sendable"));
    w.line(format!("private let {CORE}: ClientCore"));
    w.blank();
    w.open("public init(_ options: ClientOptions)");
    w.line(format!("{CORE} = ClientCore(Self.service, options)"));
    w.close().blank();
    let mut args = vec![format!("name: {}", swift_str(&svc.name))];
    if let Some(digest) = &svc.rules_digest {
        args.push(format!("rulesDigest: {}", swift_str(digest)));
    }
    if !tree.ir.package(svc.package).messages.is_empty() {
        args.push(format!(
            "messageKeys: {}.messageKeys",
            tree.namespace(svc.package)
        ));
    }
    if !validate {
        args.push("validates: false".into());
    }
    let head = "private static let service = ServiceInfo";
    call(w, 1, head, &args, "");
    w.close();
}

/// A declared parameter with the name of one the client adds could not be told from it.
fn refuse_reserved(svc: &Service, ep: &Endpoint, diags: &mut Vec<GenDiagnostic>) {
    let added = [
        (IF_MATCH, ep.rules.version.is_some(), "@version"),
        (KEY, ep.idempotency.is_some(), "@idempotent"),
    ];
    for (name, on, why) in added {
        if on && ep.params.iter().any(|p| names::member(&p.name) == name) {
            let mut diag = GenDiagnostic::new(
                "E0801",
                format!(
                    "{}.{}: a parameter called `{name}` clashes with the member the client adds for `{why}`",
                    svc.name, ep.name
                ),
            );
            diag.origin = Some(ep.origin.clone());
            diags.push(diag);
        }
    }
}

// ---------------------------------------------------------------------------
// The request
// ---------------------------------------------------------------------------

/// The parameters of a request with their Swift names. The messages of a WebSocket are none.
pub fn parameters(ep: &Endpoint) -> Vec<(&Param, String)> {
    let params: Vec<&Param> = ep.params.iter().filter(|p| !p.stream).collect();
    let idents = names::unique(params.iter().map(|p| names::member(&p.name)).collect());
    params.into_iter().zip(idents).collect()
}

fn has_request(ep: &Endpoint) -> bool {
    !parameters(ep).is_empty() || ep.rules.version.is_some() || ep.idempotency.is_some()
}

/// One property of a request: its documentation, name, type and default.
struct Property {
    docs: Option<String>,
    ident: String,
    ty: String,
    default: &'static str,
}

fn request_properties(tree: &Tree<'_>, ep: &Endpoint) -> Vec<Property> {
    let mut out: Vec<Property> = parameters(ep)
        .into_iter()
        .map(|(p, ident)| {
            let ty = swift_type(tree, &p.ty, Form::Input);
            Property {
                docs: None,
                ident,
                ty: if p.optional { format!("{ty}?") } else { ty },
                default: if p.optional { " = nil" } else { "" },
            }
        })
        .collect();
    if ep.rules.version.is_some() {
        out.push(Property {
            docs: Some(
                "The version the change is based on, sent as `If-Match`. The server answers\n`PreconditionFailed` when it is not the current one.".into(),
            ),
            ident: IF_MATCH.into(),
            ty: "IfMatch?".into(),
            default: " = nil",
        });
    }
    if let Some(i) = &ep.idempotency {
        out.push(Property {
            docs: Some(format!(
                "The idempotency key, sent as `{}`. A retry with the same key and the same\nparameters gets the first answer.",
                one_line(&i.header)
            )),
            ident: KEY.into(),
            ty: if i.required { "String" } else { "String?" }.into(),
            default: if i.required { "" } else { " = nil" },
        });
    }
    out
}

fn write_request(w: &mut CodeWriter, tree: &Tree<'_>, ep: &Endpoint, m: &Members) {
    let props = request_properties(tree, ep);
    w.line(format!(
        "/// The parameters of `{}`.",
        names::bare(&m.method)
    ));
    w.open(format!("public struct {}: Sendable, Hashable", m.request));
    for p in &props {
        doc_comment(w, p.docs.as_deref());
        w.line(format!("public var {}: {}", p.ident, p.ty));
    }
    w.blank();
    let params: Vec<String> = props
        .iter()
        .map(|p| format!("{}: {}{}", names::label(&p.ident), p.ty, p.default))
        .collect();
    let line = params.join(", ");
    if line.len() <= 76 {
        w.open(format!("public init({line})"));
    } else {
        w.line("public init(").indent();
        w.line(params.join(",\n"));
        w.dedent().line(") {").indent();
    }
    for p in &props {
        w.line(format!("self.{0} = {0}", p.ident));
    }
    w.close().blank();
    write_parts(w, tree, ep);
    w.close().blank();
}

/// `func veldParts()`: the parameters in wire form.
fn write_parts(w: &mut CodeWriter, tree: &Tree<'_>, ep: &Endpoint) {
    w.open("func veldParts() -> RequestParts");
    w.line("var parts = RequestParts()");
    for (p, ident) in parameters(ep) {
        let write = write_fn(tree, &p.ty, Form::Input);
        let value = if p.optional {
            format!("self.{ident}.map({write})")
        } else {
            format!("{write}(self.{ident})")
        };
        let args = [place(p), schema_expr(tree, &p.ty, &p.constraints), value];
        call(w, 3, "parts.add", &args, "");
    }
    if ep.rules.version.is_some() {
        w.line(format!(
            "parts.addHeader(\"If-Match\", self.{IF_MATCH}?.text)"
        ));
    }
    if let Some(i) = &ep.idempotency {
        w.line(format!(
            "parts.addHeader({}, self.{KEY})",
            swift_str(&i.header)
        ));
    }
    w.line("return parts");
    w.close();
}

fn place(p: &Param) -> String {
    let name = swift_str(&p.name);
    match p.binding {
        Binding::Path => format!(".path({name})"),
        Binding::Query => format!(".query({name})"),
        Binding::QueryObject => ".queryObject".to_string(),
        Binding::Header => {
            format!(
                ".header({})",
                swift_str(p.header.as_deref().unwrap_or(&p.name))
            )
        }
        Binding::Body => ".body".to_string(),
    }
}

// ---------------------------------------------------------------------------
// The endpoint and its method
// ---------------------------------------------------------------------------

fn write_endpoint(w: &mut CodeWriter, tree: &Tree<'_>, ep: &Endpoint, m: &Members) {
    let mut args = vec![
        format!("sig: {}", swift_str(&ep.sig)),
        format!(
            "method: {}, path: {}",
            swift_str(ep.method.as_str()),
            swift_str(&ep.path)
        ),
    ];
    match ep.auth.kind {
        AuthKind::None => {}
        AuthKind::Bearer => args.push("auth: .bearer".into()),
        AuthKind::Basic => args.push("auth: .basic".into()),
        AuthKind::ApiKey => args.push(format!(
            "auth: .apiKey(header: {})",
            swift_str(ep.auth.header.as_deref().unwrap_or("X-API-Key"))
        )),
    }
    if !ep.errors.is_empty() {
        let errors: Vec<String> = ep
            .errors
            .iter()
            .map(|e| format!("    .of({}.self),\n", tree.type_name(e.decl)))
            .collect();
        args.push(format!("errors: [\n{}]", errors.concat()));
    }
    if let (Some(ms), Kind::Http) = (&ep.timeout_ms, kind(ep)) {
        args.push(format!("timeout: {ms}"));
    }
    if ep.limit.is_some() && (ep.method == Method::Get || ep.idempotency.is_some()) {
        args.push("retriesOnLimit: true".into());
    }
    w.line(format!("private static let {} = Endpoint(", m.endpoint))
        .indent();
    w.line(format!("{})", args.join(",\n")));
    w.dedent().blank();
}

fn method_docs(w: &mut CodeWriter, tree: &Tree<'_>, ep: &Endpoint) {
    let mut text = ep.docs.as_deref().map_or("", str::trim_end).to_string();
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(&format!("`{} {}`", ep.method.as_str(), ep.path));
    if !ep.errors.is_empty() {
        let names: Vec<String> = ep
            .errors
            .iter()
            .map(|e| format!("`{}`", tree.type_name(e.decl)))
            .collect();
        text.push_str("\n\n- Throws: the errors of the contract, and `VeldHttpError` or `VeldTransportError`:");
        for name in names {
            text.push_str(&format!("\n  - {name}"));
        }
    }
    doc_comment(w, Some(&text));
    if let Some(m) = &ep.deprecated {
        w.line(if m.is_empty() {
            "@available(*, deprecated)".to_string()
        } else {
            format!(
                "@available(*, deprecated, message: {})",
                swift_str(&one_line(m))
            )
        });
    }
}

fn write_method(w: &mut CodeWriter, tree: &Tree<'_>, ep: &Endpoint, m: &Members) {
    method_docs(w, tree, ep);
    let options = match kind(ep) {
        Kind::Http => "options: CallOptions = CallOptions()",
        Kind::Sse => "options: StreamOptions = StreamOptions()",
        Kind::Ws => "options: WsOptions = WsOptions()",
    };
    let mut params = Vec::new();
    if has_request(ep) {
        params.push(format!("_ request: {}", m.request));
    }
    params.push(options.to_string());
    let parts = if has_request(ep) {
        "request.veldParts()"
    } else {
        "RequestParts()"
    };
    let head = format!("public func {}", m.method);
    let result = match (kind(ep), &ep.success.ty) {
        (Kind::Http, Some(ty)) => {
            format!(" async throws -> {}", swift_type(tree, ty, Form::Full))
        }
        (Kind::Http, None) => " async throws".into(),
        (Kind::Sse, ty) => {
            let item = ty
                .as_ref()
                .map_or("Json".into(), |t| swift_type(tree, t, Form::Full));
            format!(" -> VeldStream<{item}>")
        }
        (Kind::Ws, out) => {
            let sent = ep.params.iter().find(|p| p.stream);
            let input = sent.map_or("Never".into(), |p| swift_type(tree, &p.ty, Form::Input));
            let output = out
                .as_ref()
                .map_or("Never".into(), |t| swift_type(tree, t, Form::Full));
            format!(" throws -> WsChannel<{input}, {output}>")
        }
    };
    call(w, 1, &head, &params, &format!("{result} {{"));
    w.indent();
    write_body(w, tree, ep, m, parts);
    w.close();
}

fn write_body(w: &mut CodeWriter, tree: &Tree<'_>, ep: &Endpoint, m: &Members, parts: &str) {
    let ty = ep.success.ty.as_ref();
    let mut args = vec![
        format!("Self.{}", m.endpoint),
        parts.to_string(),
        "options".into(),
    ];
    match kind(ep) {
        Kind::Http => {
            args.extend(ty.map(|t| read_fn(tree, t, Form::Full)));
            call(w, 2, &format!("try await {CORE}.call"), &args, "");
        }
        Kind::Sse => {
            let read = ty.map_or("Read.json".into(), |t| sendable_read(tree, t));
            args.insert(0, CORE.into());
            args.push(format!("read: {read}"));
            call(w, 2, "VeldStream", &args, "");
        }
        Kind::Ws => {
            let sent = ep.params.iter().find(|p| p.stream);
            let schema = sent.map_or(".json".into(), |p| schema_expr(tree, &p.ty, &p.constraints));
            let write = sent.map_or("NoMessages.write".into(), |p| {
                let f = write_fn(tree, &p.ty, Form::Input);
                if f.contains('(') {
                    format!("{{ {f}($0) }}")
                } else {
                    f
                }
            });
            let read = ty.map_or("NoMessages.read".into(), |t| sendable_read(tree, t));
            args.insert(0, CORE.into());
            args.push(format!("schema: {schema}"));
            args.push(format!("write: {write}"));
            args.push(format!("read: {read}"));
            call(w, 2, "try WsChannel", &args, "");
        }
    }
}

/// The reader as a `@Sendable` closure. A composed one is built inside it.
fn sendable_read(tree: &Tree<'_>, ty: &Type) -> String {
    let read = read_fn(tree, ty, Form::Full);
    if read.contains('(') {
        format!("{{ try {read}($0) }}")
    } else {
        read
    }
}
