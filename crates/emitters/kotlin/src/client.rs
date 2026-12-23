//! One Kotlin file per service: the client, its request classes and its endpoint descriptions.

use std::collections::BTreeMap;

use veld_codegen::{CodeWriter, GenDiagnostic, naming};
use veld_ir::{
    AuthKind, Binding, Constraints, Decl, Endpoint, Method, Param, Scalar, Service, ServiceId, Type,
};

use crate::names::{call, constant, deprecated, kdoc, kt_str, method, property, unique, writer};
use crate::policies::{can_wanted, write_can};
use crate::tree::{FileCtx, Tree};
use crate::types::{codec, schema};

const IF_MATCH: &str = "ifMatch";
const KEY: &str = "idempotencyKey";

/// The class of a service's client.
#[must_use]
pub fn class_name(svc: &Service) -> String {
    format!("{}Client", naming::pascal(&svc.name))
}

/// The names of the request classes, by service and endpoint position. The service's own name goes in
/// front when two services of a package share an endpoint name, or a declaration has the name.
#[derive(Debug)]
pub struct Requests(BTreeMap<(ServiceId, usize), String>);

impl Requests {
    #[must_use]
    pub fn new(tree: &Tree<'_>) -> Self {
        let base = |ep: &Endpoint| format!("{}Request", naming::pascal(&ep.name));
        let mut counts: BTreeMap<(u32, String), usize> = BTreeMap::new();
        for d in tree.decls.iter().map(|id| tree.ir.decl(*id)) {
            counts.insert((d.package.0, d.name.clone()), 1);
        }
        for sid in &tree.services {
            let svc = tree.ir.service(*sid);
            for ep in &svc.endpoints {
                *counts.entry((svc.package.0, base(ep))).or_default() += 1;
            }
        }
        let mut names = BTreeMap::new();
        for sid in &tree.services {
            let svc = tree.ir.service(*sid);
            for (i, ep) in svc.endpoints.iter().enumerate() {
                let name = base(ep);
                let shared = counts
                    .get(&(svc.package.0, name.clone()))
                    .is_some_and(|n| *n > 1);
                let prefix = if shared {
                    naming::pascal(&svc.name)
                } else {
                    String::new()
                };
                names.insert((*sid, i), format!("{prefix}{name}"));
            }
        }
        Self(names)
    }

    /// The request classes of a service, for the endpoints that have one.
    #[must_use]
    pub fn of(&self, svc: &Service) -> Vec<String> {
        let endpoints = svc.endpoints.iter().enumerate();
        endpoints
            .filter(|(_, ep)| has_request(ep))
            .filter_map(|(i, _)| self.0.get(&(svc.id, i)).cloned())
            .collect()
    }

    /// The request class of an endpoint, by its position.
    #[must_use]
    pub fn get(&self, svc: &Service, at: usize) -> String {
        self.0.get(&(svc.id, at)).cloned().unwrap_or_default()
    }
}

/// The parameters a request carries: all but the messages of a WebSocket.
pub fn shown(ep: &Endpoint) -> impl Iterator<Item = &Param> {
    ep.params.iter().filter(|p| !p.stream)
}

fn has_request(ep: &Endpoint) -> bool {
    shown(ep).next().is_some() || ep.rules.version.is_some() || ep.idempotency.is_some()
}

/// Whether every member of the request may be left out.
#[must_use]
pub fn all_optional(ep: &Endpoint) -> bool {
    shown(ep).all(|p| p.optional) && !ep.idempotency.as_ref().is_some_and(|i| i.required)
}

/// The `suspend` function, or the one that opens a stream, of each endpoint.
#[must_use]
pub fn method_names(svc: &Service) -> Vec<String> {
    Members::new(svc).call
}

/// A name for each endpoint's members: they share one class.
struct Members {
    call: Vec<String>,
    blocking: Vec<String>,
    can: Vec<String>,
    spec: Vec<String>,
}

impl Members {
    fn new(svc: &Service) -> Self {
        let n = svc.endpoints.len();
        let plain: Vec<String> = svc.endpoints.iter().map(|e| method(&e.name)).collect();
        let mut all = plain.clone();
        all.extend(
            plain
                .iter()
                .map(|m| format!("{}Blocking", m.trim_matches('`').trim_end_matches('_'))),
        );
        all.extend(
            svc.endpoints
                .iter()
                .map(|e| format!("can{}", naming::pascal(&e.name))),
        );
        let mut call = unique(all);
        let can = call.split_off(2 * n);
        let blocking = call.split_off(n);
        let mut spec = vec!["SERVICE".to_string()];
        spec.extend(svc.endpoints.iter().map(|e| constant(&e.name)));
        Self {
            call,
            blocking,
            can,
            spec: unique(spec).split_off(1),
        }
    }
}

/// The body of the file of a service.
pub fn emit(
    fc: &mut FileCtx<'_, '_>,
    svc: &Service,
    requests: &Requests,
) -> Result<String, Vec<GenDiagnostic>> {
    let refused = refusals(svc);
    if !refused.is_empty() {
        return Err(refused);
    }
    let mut w = writer();
    for (i, ep) in svc
        .endpoints
        .iter()
        .enumerate()
        .filter(|(_, e)| has_request(e))
    {
        request(&mut w, fc, ep, &requests.get(svc, i));
        w.blank();
    }
    client(&mut w, fc, svc, requests)?;
    Ok(w.finish())
}

/// `E0801` for a parameter that has the name of a member the generator adds.
fn refusals(svc: &Service) -> Vec<GenDiagnostic> {
    let mut out = Vec::new();
    for ep in &svc.endpoints {
        let added = [
            (
                IF_MATCH,
                "`If-Match` of `@version`",
                ep.rules.version.is_some(),
            ),
            (KEY, "key of `@idempotent`", ep.idempotency.is_some()),
        ];
        for (name, what, present) in added {
            if present && ep.params.iter().any(|p| property(&p.name) == name) {
                let mut diag = GenDiagnostic::new(
                    "E0801",
                    format!(
                        "{}.{}: generator `kotlin` cannot represent a parameter called `{name}` on an endpoint that takes it as the {what}",
                        svc.name, ep.name
                    ),
                );
                diag.origin = Some(ep.origin.clone());
                out.push(diag);
            }
        }
    }
    out
}

/// The request class of an endpoint, and its wire form by parameter name.
fn request(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, ep: &Endpoint, name: &str) {
    let (json, map, string) = (fc.rt("Json"), fc.kt("Map"), fc.kt("String"));
    let names = unique(shown(ep).map(|p| property(&p.name)).collect());
    let mut wire = Vec::new();
    kdoc(w, Some(&format!("What `{}` takes.", ep.name)));
    w.open_with(format!("public data class {name}"), "(");
    for (p, id) in shown(ep).zip(&names) {
        let (ty, c) = (fc.ty(&p.ty), codec(fc, &p.ty));
        let key = kt_str(&p.name);
        if p.optional {
            w.line(format!("public val {id}: {ty}? = null,"));
            wire.push(format!("{key} to {id}?.let({c}::write)"));
        } else {
            w.line(format!("public val {id}: {ty},"));
            wire.push(format!("{key} to {c}.write({id})"));
        }
    }
    if ep.rules.version.is_some() {
        w.line("/** The version this call expects: `IfMatch.version(3)`. Without it the server may refuse. */");
        w.line(format!(
            "public val {IF_MATCH}: {}? = null,",
            fc.rt("IfMatch")
        ));
        wire.push(format!(
            "\"{IF_MATCH}\" to {IF_MATCH}?.let {{ {json}.of(it.toString()) }}"
        ));
    }
    if let Some(i) = &ep.idempotency {
        w.line("/** Names this call: the server answers a repeated one without doing it again. */");
        if i.required {
            w.line(format!("public val {KEY}: {string},"));
            wire.push(format!("\"{KEY}\" to {json}.of({KEY})"));
        } else {
            w.line(format!("public val {KEY}: {string}? = null,"));
            wire.push(format!("\"{KEY}\" to {KEY}?.let {{ {json}.of(it) }}"));
        }
    }
    w.close_with(") {");
    w.indent();
    call(
        w,
        &format!("internal fun wire(): {map}<{string}, {json}?> = mapOf"),
        &wire,
        "",
    );
    w.close();
}

fn client(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    svc: &Service,
    requests: &Requests,
) -> Result<(), Vec<GenDiagnostic>> {
    let (options, core) = (fc.rt("ClientOptions"), fc.rt("ClientCore"));
    let members = Members::new(svc);
    let docs = svc
        .docs
        .clone()
        .unwrap_or_else(|| format!("A client of the service `{}`.", svc.name));
    kdoc(
        w,
        Some(&format!(
            "{}\n\nEvery `suspend` function has a `Blocking` twin for Java and for threads that may wait. A call\nfails with a typed error of the contract, `VeldHttpError` or `VeldTransportError`.",
            docs.trim()
        )),
    );
    w.open(format!(
        "public class {}(options: {options})",
        class_name(svc)
    ));
    w.line(format!("private val core = {core}(options, SERVICE)"));
    for (i, ep) in svc.endpoints.iter().enumerate() {
        w.blank();
        let names = Names {
            request: has_request(ep).then(|| requests.get(svc, i)),
            call: &members.call[i],
            blocking: &members.blocking[i],
            spec: &members.spec[i],
        };
        match (ep.method, ep.success.stream) {
            (Method::Ws, _) => ws_method(w, fc, ep, &names),
            (_, true) => sse_method(w, fc, ep, &names),
            (_, false) => http_methods(w, fc, ep, &names),
        }
    }
    w.blank();
    companion(w, fc, svc, &members)?;
    w.close();
    Ok(())
}

struct Names<'n> {
    request: Option<String>,
    call: &'n str,
    blocking: &'n str,
    spec: &'n str,
}

impl Names<'_> {
    /// The `request` parameter and the wire values it gives.
    fn request(&self, ep: &Endpoint) -> (Vec<String>, &'static str) {
        match &self.request {
            None => (Vec::new(), "emptyMap()"),
            Some(r) if all_optional(ep) => {
                (vec![format!("request: {r} = {r}()")], "request.wire()")
            }
            Some(r) => (vec![format!("request: {r}")], "request.wire()"),
        }
    }
}

fn docs_of(ep: &Endpoint, ir: &veld_ir::Ir, note: &str) -> String {
    let mut out = String::new();
    if let Some(d) = ep.docs.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        out.push_str(&format!("{d}\n\n"));
    }
    out.push_str(&format!("`{} {}`", ep.method.as_str(), ep.path));
    let mut errors: Vec<String> = Vec::new();
    for e in &ep.errors {
        let name = format!("`{}`", ir.decl(e.decl).name);
        if !errors.contains(&name) {
            errors.push(name);
        }
    }
    if !errors.is_empty() {
        out.push_str(&format!(" raises {}.", errors.join(", ")));
    }
    if !note.is_empty() {
        out.push_str(&format!("\n{note}"));
    }
    out
}

fn http_methods(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, ep: &Endpoint, names: &Names<'_>) {
    let options = fc.rt("CallOptions");
    let docs = docs_of(ep, fc.tree.ir, "");
    let (mut params, values) = names.request(ep);
    params.push(format!("call: {options} = {options}()"));
    let answer = ep.success.ty.as_ref().map(|t| fc.ty(t));
    let args = format!("({}, {values}, call)", names.spec);
    for (head, name, how) in [
        ("public suspend fun", names.call, "call"),
        ("public fun", names.blocking, "callBlocking"),
    ] {
        kdoc(w, Some(&docs));
        deprecated(w, ep.deprecated.as_deref());
        if how == "callBlocking" {
            w.line("@JvmOverloads");
        }
        let sig = format!("{head} {name}({})", params.join(", "));
        match &answer {
            Some(ty) => {
                w.line(format!("{sig}: {ty} ="));
                w.indent();
                w.line(format!("core.{how}{args}"));
                w.dedent();
            }
            None => {
                w.open(sig);
                w.line(format!("core.{how}{args}"));
                w.close();
            }
        }
        if how == "call" {
            w.blank();
        }
    }
}

fn sse_method(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, ep: &Endpoint, names: &Names<'_>) {
    let (options, stream) = (fc.rt("StreamOptions"), fc.rt("VeldStream"));
    let note = "Opens when the first item is read; close it to stop.";
    kdoc(w, Some(&docs_of(ep, fc.tree.ir, note)));
    deprecated(w, ep.deprecated.as_deref());
    w.line("@JvmOverloads");
    let (mut params, values) = names.request(ep);
    params.push(format!("stream: {options} = {options}()"));
    let item = item_type(fc, ep.success.ty.as_ref());
    w.line(format!(
        "public fun {}({}): {stream}<{item}> =",
        names.call,
        params.join(", ")
    ));
    w.indent();
    w.line(format!("core.stream({}, {values}, stream)", names.spec));
    w.dedent();
}

fn item_type(fc: &mut FileCtx<'_, '_>, ty: Option<&Type>) -> String {
    match ty {
        Some(t) => fc.ty(t),
        None => fc.kt("Nothing"),
    }
}

fn ws_method(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, ep: &Endpoint, names: &Names<'_>) {
    let (options, channel) = (fc.rt("ChannelOptions"), fc.rt("VeldChannel"));
    let note = "Returns at once; what is sent before the socket is open waits for it.";
    kdoc(w, Some(&docs_of(ep, fc.tree.ir, note)));
    deprecated(w, ep.deprecated.as_deref());
    w.line("@JvmOverloads");
    let (mut params, values) = names.request(ep);
    params.push(format!("channel: {options} = {options}()"));
    let incoming = ep.params.iter().find(|p| p.stream);
    let sent = item_type(fc, incoming.map(|p| &p.ty));
    let message = incoming.map_or_else(
        || "null".to_string(),
        |p| {
            let body = fc.rt("Body");
            format!(
                "{body}({}, {})",
                schema(fc, &p.ty, &p.constraints),
                codec(fc, &p.ty)
            )
        },
    );
    let received = item_type(fc, ep.success.ty.as_ref());
    w.line(format!(
        "public fun {}({}): {channel}<{sent}, {received}> =",
        names.call,
        params.join(", ")
    ));
    w.indent();
    w.line(format!(
        "core.channel({}, {message}, {values}, channel)",
        names.spec
    ));
    w.dedent();
}

/// The companion: what `X.matches(e, OrdersClient)` asks for, `can<Endpoint>` and the descriptions.
fn companion(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    svc: &Service,
    members: &Members,
) -> Result<(), Vec<GenDiagnostic>> {
    let reference = fc.rt("ServiceRef");
    w.open(format!(
        "public companion object : {reference}({})",
        kt_str(&operation_prefix(svc))
    ));
    for (i, ep) in svc
        .endpoints
        .iter()
        .enumerate()
        .filter(|(_, e)| can_wanted(e))
    {
        write_can(w, fc, (svc, ep, &members.can[i]))?;
        w.blank();
    }
    service_spec(w, fc, svc);
    for (i, ep) in svc.endpoints.iter().enumerate() {
        w.blank();
        endpoint_spec(w, fc, ep, &members.spec[i]);
    }
    w.close();
    Ok(())
}

/// What the signatures of the service's operations start with (`veld:shop/Orders.`).
fn operation_prefix(svc: &Service) -> String {
    let prefix = svc.endpoints.first().and_then(|e| {
        let end = e.sig.rfind(&format!(".{}@", e.name))?;
        e.sig.get(..=end)
    });
    prefix.unwrap_or("veld:").to_string()
}

fn service_spec(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, svc: &Service) {
    let spec = fc.rt("ServiceSpec");
    let mut args = vec![kt_str(&svc.name)];
    let validation: Option<&Decl> = fc.tree.prelude("ValidationError");
    if let Some(d) = validation {
        args.push(format!("validationError = {}", fc.decl(d.id)));
    }
    if let Some(digest) = &svc.rules_digest {
        args.push(format!("rulesDigest = {}", kt_str(digest)));
    }
    if fc.tree.rules && !fc.tree.ir.package(svc.package).messages.is_empty() {
        let package = fc.tree.package(svc.package);
        let catalogs = fc.name(&format!("{package}.{}", crate::messages::VALUE));
        args.push(format!("messageKeys = {catalogs}.keys"));
    }
    call(w, &format!("private val SERVICE = {spec}"), &args, "");
}

fn endpoint_spec(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, ep: &Endpoint, name: &str) {
    let spec = fc.rt("EndpointSpec");
    let answer = match (&ep.success.ty, ep.success.stream) {
        (None, false) if ep.method != Method::Ws => fc.kt("Unit"),
        (ty, _) => item_type(fc, ty.as_ref()),
    };
    w.open_with(format!("private val {name} = {spec}<{answer}>"), "(");
    w.line(format!("sig = {},", kt_str(&ep.sig)));
    w.line(format!("method = \"{}\",", ep.method.as_str()));
    w.line(format!("path = {},", kt_str(&ep.path)));
    match &ep.success.ty {
        Some(t) => {
            let (body, s) = (fc.rt("Body"), schema(fc, t, &Constraints::default()));
            w.line(format!("answer = {body}({s}, {}),", codec(fc, t)));
        }
        None => {
            w.line("answer = null,");
        }
    }
    if let Some(auth) = auth(fc, ep) {
        w.line(format!("auth = {auth},"));
    }
    let params = params(fc, ep);
    if !params.is_empty() {
        w.open_with("params = listOf", "(");
        params.iter().for_each(|p| {
            w.line(format!("{p},"));
        });
        w.close_with("),");
    }
    let mut errors: Vec<String> = Vec::new();
    for e in &ep.errors {
        let error = fc.decl(e.decl);
        if !errors.contains(&error) {
            errors.push(error);
        }
    }
    if !errors.is_empty() {
        call(w, "errors = listOf", &errors, ",");
    }
    if let Some(ms) = ep.timeout_ms.as_ref().and_then(|t| t.parse().ok()) {
        w.line(format!("timeoutMillis = {},", crate::types::long(ms)));
    }
    if ep.limit.is_some() && (ep.method == Method::Get || ep.idempotency.is_some()) {
        w.line("repeatable = true,");
    }
    w.close_with(")");
}

fn auth(fc: &mut FileCtx<'_, '_>, ep: &Endpoint) -> Option<String> {
    let auth = match ep.auth.kind {
        AuthKind::None => return None,
        AuthKind::Bearer => "Bearer".to_string(),
        AuthKind::Basic => "Basic".to_string(),
        AuthKind::ApiKey => match &ep.auth.header {
            Some(header) => format!("ApiKey({})", kt_str(header)),
            None => "ApiKey()".to_string(),
        },
    };
    Some(format!("{}.{auth}", fc.rt("Auth")))
}

fn params(fc: &mut FileCtx<'_, '_>, ep: &Endpoint) -> Vec<String> {
    let (spec, binding) = (fc.rt("ParamSpec"), fc.rt("Binding"));
    let mut out = Vec::new();
    for p in shown(ep) {
        let place = match p.binding {
            Binding::Path => "PATH",
            Binding::Query => "QUERY",
            Binding::QueryObject => "QUERY_OBJECT",
            Binding::Header => "HEADER",
            Binding::Body => "BODY",
        };
        let mut args = vec![
            kt_str(&p.name),
            format!("{binding}.{place}"),
            schema(fc, &p.ty, &p.constraints),
        ];
        if p.optional {
            args.push("optional = true".into());
        }
        if let Some(header) = p.header.as_ref().filter(|_| p.binding == Binding::Header) {
            args.push(format!("key = {}", kt_str(header)));
        }
        out.push(format!("{spec}({})", args.join(", ")));
    }
    let text = schema(fc, &Type::Scalar(Scalar::String), &Constraints::default());
    let mut header = |name: &str, key: &str, optional: bool| {
        let optional = if optional { ", optional = true" } else { "" };
        out.push(format!(
            "{spec}(\"{name}\", {binding}.HEADER, {text}{optional}, key = {})",
            kt_str(key)
        ));
    };
    if ep.rules.version.is_some() {
        header(IF_MATCH, "If-Match", true);
    }
    if let Some(i) = &ep.idempotency {
        header(KEY, &i.header, !i.required);
    }
    out
}
