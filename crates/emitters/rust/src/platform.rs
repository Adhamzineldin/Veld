//! Platform phase P1 (`spec/platform.md` sections 2 to 5, `spec/targets/rust.md` section 18):
//! field visibility, tenancy, the audit log and rate limits. Which features a crate uses, and the
//! code a declaration or a service gets for them.

use veld_codegen::{CodeWriter, GenDiagnostic, GenRequest, Role, print_expr};
use veld_ir::{Decl, DeclId, Endpoint, Ir, Model, Service, ServiceId, Type};

use crate::rules::{RustPrinter, Scope};
use crate::tree::Tree;
use crate::types::{Ctx, rust_type};
use crate::util::{lit, unsupported};

/// What a crate uses of the four features. A crate that uses none of them is generated exactly
/// as it was before the features existed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flags {
    /// A served answer can reach a `@visible` field: every declaration with one has `show`.
    pub visibility: bool,
    /// A served answer or fact can be tenant-scoped.
    pub tenancy: bool,
    /// A declaration of the crate has a `@tenant` field (either role).
    pub tenant_fields: bool,
    /// An event of a served service has a `@tenant` field: its messages carry `veldtenant`.
    pub tenant_events: bool,
    /// A served endpoint is `@audited`.
    pub audit: bool,
    /// A served endpoint has a `@limit`.
    pub limits: bool,
    /// A client of the crate has an endpoint with a `@limit`.
    pub limits_client: bool,
    /// The schemas carry the `@pii` and `@secret` marks (the crate audits or captures).
    pub pii: bool,
    /// The event of `on_rule_violation` carries a capture (the target option `capture-violations`).
    /// It keeps what the audit log keeps, so the audit machinery is in the crate; it is not one of
    /// the four features.
    pub capture: bool,
}

impl Flags {
    /// Whether a served endpoint uses one of the four features.
    #[must_use]
    pub fn server(&self) -> bool {
        self.visibility || self.tenancy || self.audit || self.limits
    }
}

/// The types an endpoint sends to its caller: the success, a stream item, and every declared
/// error.
fn sent_types(ep: &Endpoint) -> Vec<Type> {
    let mut out: Vec<Type> = ep.success.ty.iter().cloned().collect();
    out.extend(ep.errors.iter().map(|e| Type::Decl(e.decl)));
    out
}

fn served_endpoints<'a>(ir: &'a Ir, served: &[ServiceId]) -> impl Iterator<Item = &'a Endpoint> {
    let ids: Vec<ServiceId> = served.to_vec();
    ids.into_iter()
        .flat_map(move |s| ir.service(s).endpoints.iter())
}

/// Whether an answer of the service can reach a `@visible` field.
#[must_use]
pub fn svc_visibility(ir: &Ir, svc: &Service) -> bool {
    svc.endpoints.iter().any(|ep| ep_visibility(ir, ep))
}

fn ep_visibility(ir: &Ir, ep: &Endpoint) -> bool {
    sent_types(ep).iter().any(|t| ir.type_reaches_visible(t))
}

/// Whether an answer or a fact of the service can be tenant-scoped.
#[must_use]
pub fn svc_tenancy(ir: &Ir, svc: &Service) -> bool {
    svc.endpoints.iter().any(|ep| ep_tenancy(ir, ep))
}

/// Whether the answers or the facts of the endpoint can be tenant-scoped.
#[must_use]
pub fn ep_tenancy(ir: &Ir, ep: &Endpoint) -> bool {
    sent_types(ep).iter().any(|t| ir.type_reaches_tenant(t))
        || ep.rules.facts.iter().any(|f| ir.type_reaches_tenant(&f.ty))
}

/// Whether the service has an audited endpoint.
#[must_use]
pub fn svc_audited(svc: &Service) -> bool {
    svc.endpoints.iter().any(|e| e.audited)
}

/// Whether the service has an endpoint with a limit.
#[must_use]
pub fn svc_limited(svc: &Service) -> bool {
    svc.endpoints.iter().any(|e| e.limit.is_some())
}

/// Whether the service uses one of the four features of P1.
#[must_use]
pub fn svc_uses(ir: &Ir, svc: &Service) -> bool {
    svc_visibility(ir, svc) || svc_tenancy(ir, svc) || svc_audited(svc) || svc_limited(svc)
}

/// Whether a service has a principal that its P1 features read: the hooks are then typed (the
/// authentication hook returns the model), so the generated code can read the caller.
#[must_use]
pub fn svc_reads_caller(ir: &Ir, svc: &Service) -> bool {
    svc.principal.is_some() && svc_uses(ir, svc)
}

/// Whether the service is served with the platform's clock and typed hooks: it uses one of the four
/// features, or the crate captures violations (the capture holds the caller and the clock).
#[must_use]
pub fn uses_in(tree: &Tree<'_>, svc: &Service) -> bool {
    svc_uses(tree.ir, svc) || tree.p1.capture
}

/// Whether the hooks of the service are typed by its principal (`uses_in` and a principal).
#[must_use]
pub fn reads_caller_in(tree: &Tree<'_>, svc: &Service) -> bool {
    svc.principal.is_some() && uses_in(tree, svc)
}

/// What the crate uses of the four features. `server` is the role; `own` the services the crate
/// serves (or, for a client crate, generates) and `consumed` the ones a server calls.
#[must_use]
pub fn uses(req: &GenRequest<'_>) -> Flags {
    let ir = req.ir;
    let server = req.role == Role::Server;
    let served: Vec<ServiceId> = if server {
        req.services
            .iter()
            .copied()
            .filter(|s| crate::events::serves_http(ir.service(*s)))
            .collect()
    } else {
        Vec::new()
    };
    let clients: &[ServiceId] = if server { &req.consumes } else { &req.services };
    let audit = served_endpoints(ir, &served).any(|e| e.audited);
    Flags {
        visibility: served_endpoints(ir, &served).any(|e| ep_visibility(ir, e)),
        tenancy: served_endpoints(ir, &served).any(|e| ep_tenancy(ir, e)),
        tenant_fields: crate_has_field(req, |f| f.tenant),
        tenant_events: server
            && ir
                .events_of(&req.services)
                .iter()
                .any(|id| ir.decl(*id).tenant_field().is_some()),
        audit,
        limits: served_endpoints(ir, &served).any(|e| e.limit.is_some()),
        limits_client: served_endpoints(ir, clients).any(|e| e.limit.is_some()),
        pii: audit && crate_has_field(req, |f| f.pii || f.secret),
        capture: false,
    }
}

impl Flags {
    /// The flags of a crate whose server captures violations: the schemas carry the marks that the
    /// redaction reads.
    #[must_use]
    pub fn with_capture(self, req: &GenRequest<'_>) -> Flags {
        Flags {
            capture: true,
            pii: self.pii || crate_has_field(req, |f| f.pii || f.secret),
            ..self
        }
    }
}

/// Whether a declaration of any tree of the crate has a field for which `pred` holds.
fn crate_has_field(req: &GenRequest<'_>, pred: fn(&veld_ir::Field) -> bool) -> bool {
    let has = |tree: &Tree<'_>| {
        tree.decls()
            .iter()
            .any(|id| req.ir.decl(*id).fields().iter().any(&pred))
    };
    let main = Tree::new(req.ir, "crate", "src", req.services.clone(), true);
    has(&main)
        || req.consumes.iter().any(|sid| {
            has(&Tree::new(
                req.ir,
                "crate::clients::x",
                "src/clients/x",
                vec![*sid],
                false,
            ))
        })
}

// ---------------------------------------------------------------------------------------------
// Visibility
// ---------------------------------------------------------------------------------------------

/// Whether the model has a `@visible` field.
#[must_use]
pub fn has_visible(m: &Model) -> bool {
    m.fields.iter().any(|f| f.visible.is_some())
}

/// The Rust of one `@visible` expression: over `self`, the caller as `user` and `now`.
fn print_visible(
    ctx: &Ctx<'_, '_>,
    d: &Decl,
    f: &veld_ir::Field,
) -> Result<String, Vec<GenDiagnostic>> {
    let Some(expr) = &f.visible else {
        return Ok(String::new());
    };
    let scope = Scope {
        principal: Some("user".to_string()),
        ..Scope::default()
    };
    let mut printer = RustPrinter::for_block(ctx, scope);
    let printed = print_expr(&mut printer, expr);
    match printer.unsupported.first() {
        Some(what) => Err(unsupported(format!(
            "generator `rust`: `@visible` of `{}.{}`: {what}",
            d.name, f.name
        ))),
        None => Ok(printed.code),
    }
}

/// `impl veld::platform::Visible for <Decl>` and the function that the schema calls.
///
/// # Errors
/// `E0801` when an expression uses something the generator cannot express.
pub fn emit_visible(
    w: &mut CodeWriter,
    ctx: &Ctx<'_, '_>,
    d: &Decl,
    m: &Model,
) -> Result<(), Vec<GenDiagnostic>> {
    let name = crate::util::type_name(&d.name);
    let fields: Vec<&veld_ir::Field> = m.fields.iter().filter(|f| f.visible.is_some()).collect();
    let names: Vec<String> = fields.iter().map(|f| lit(&f.wire)).collect();
    let mut bodies = Vec::new();
    for f in &fields {
        bodies.push(print_visible(ctx, d, f)?);
    }
    w.open(format!("impl veld::platform::Visible for {name}"));
    w.line(format!(
        "const FIELDS: &'static [&'static str] = &[{}];",
        names.join(", ")
    ));
    w.blank();
    w.line(
        "#[allow(clippy::all, unused_variables, unused_parens, unused_braces, unused_comparisons)]",
    );
    w.open(
        "fn hidden(&self, caller: Option<&veld::server::Principal>, now: i64) -> Vec<&'static str>",
    );
    w.line("use veld::rules as vr;");
    w.line("let mut out = Vec::new();");
    for (f, body) in fields.iter().zip(&bodies) {
        let model: Option<DeclId> = f.visible_principal;
        let ty = model.map_or_else(
            || "()".to_string(),
            |id| rust_type(ctx, &Type::Decl(id), false),
        );
        w.line(format!("// {}", f.name));
        w.open_with(
            "let shown =",
            &format!(" match caller.and_then(|c| c.get::<{ty}>()) {{"),
        );
        w.line(format!(
            "Some(user) => (|| -> vr::Res<bool> {{ Ok({body}) }})().unwrap_or(false),"
        ));
        w.line("None => false,");
        w.close_with("};");
        w.line(format!("if !shown {{ out.push({}); }}", lit(&f.wire)));
    }
    w.line("out");
    w.close().close().blank();
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// What the generator does not do
// ---------------------------------------------------------------------------------------------

fn refused(ep: &Endpoint, svc: &Service, what: &str) -> Vec<GenDiagnostic> {
    let mut d = GenDiagnostic::new(
        "E0801",
        format!(
            "generator `rust` does not support {what} on `{}.{}`",
            svc.name, ep.name
        ),
    );
    d.origin = Some(ep.origin.clone());
    vec![d]
}

/// `E0801` at the endpoint for what a server of platform phase P1 cannot do: an audited endpoint
/// that streams or is a `ws` endpoint (`spec/platform.md` section 9.1), and a `ws` endpoint whose
/// messages can hold a `@visible` field or a tenant-scoped value (a message is not filtered).
///
/// # Errors
/// The first such endpoint.
pub fn refusals(req: &GenRequest<'_>) -> Result<(), Vec<GenDiagnostic>> {
    if req.role != Role::Server {
        return Ok(());
    }
    for sid in &req.services {
        let svc = req.ir.service(*sid);
        for ep in &svc.endpoints {
            let kind = crate::endpoints::kind(ep);
            if ep.audited && kind != crate::endpoints::Kind::Http {
                return Err(refused(
                    ep,
                    svc,
                    "`@audited` on an endpoint that streams or is a `ws` endpoint",
                ));
            }
            if kind == crate::endpoints::Kind::Ws
                && (ep_visibility(req.ir, ep) || ep_tenancy(req.ir, ep))
            {
                return Err(refused(
                    ep,
                    svc,
                    "messages that can hold a `@visible` field or a tenant-scoped value on a `ws` endpoint",
                ));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Tenancy
// ---------------------------------------------------------------------------------------------

/// The `TenantKind` of a field's type.
fn tenant_kind(f: &veld_ir::Field) -> &'static str {
    match &f.ty {
        Type::Scalar(veld_ir::Scalar::Int) => "Int",
        Type::Scalar(veld_ir::Scalar::Long) => "Long",
        Type::Scalar(veld_ir::Scalar::String) => "String",
        Type::Scalar(_) | Type::List(_) | Type::Map(_) | Type::Page(_) | Type::Decl(_) => "Uuid",
    }
}

/// The `tenant` member of a schema: the `@tenant` field of the model, if it has one.
#[must_use]
pub fn tenant_mark(m: &Model) -> String {
    match m.fields.iter().find(|f| f.tenant) {
        Some(f) => format!(
            "Some(veld::platform::TenantMark {{ wire: {}, id: {}, kind: veld::platform::TenantKind::{} }})",
            lit(&f.wire),
            lit(f.tenant_id.as_deref().unwrap_or_default()),
            tenant_kind(f)
        ),
        None => "None".to_string(),
    }
}

/// Whether the dispatch of the service has `caller_tenant`: it uses a feature of P1, has typed hooks
/// and a principal whose model has a `@tenant` field.
#[must_use]
pub fn emits_caller_tenant(tree: &Tree<'_>, svc: &Service) -> bool {
    (tree.p1.tenancy || tree.p1.limits)
        && svc_uses(tree.ir, svc)
        && svc_reads_caller(tree.ir, svc)
        && svc
            .principal
            .as_ref()
            .is_some_and(|p| tree.ir.decl(p.decl).tenant_field().is_some())
}

/// `caller_tenant` of a dispatch whose service has a principal with a `@tenant` field: the tenant
/// of the caller, read from the typed principal (`ty` is its Rust type).
pub fn emit_caller_tenant(w: &mut CodeWriter, tree: &Tree<'_>, svc: &Service, ty: &str) {
    let Some(p) = &svc.principal else {
        return;
    };
    let Some(field) = tree.ir.decl(p.decl).tenant_field() else {
        return;
    };
    w.open("fn caller_tenant(&self, ctx: &veld::server::RequestContext) -> Option<veld::platform::Tenant>");
    w.line(format!("let principal = ctx.principal::<{ty}>()?;"));
    w.line(format!(
        "veld::platform::Tenant::of(veld::platform::TenantKind::{}, &principal.{})",
        tenant_kind(field),
        crate::util::snake(&field.name)
    ));
    w.close().blank();
}

// ---------------------------------------------------------------------------------------------
// The audit log
// ---------------------------------------------------------------------------------------------

/// The hook of the audit log: required, so a server without it does not compile.
pub fn audit_hook(w: &mut CodeWriter) {
    w.blank();
    w.line("/// Records the audit event of every request that matched an `@audited` endpoint, once the");
    w.line("/// answer is known and before it is written (`spec/platform.md` section 4). A failing hook does");
    w.line("/// not change the answer: the failure goes to `on_error`. Required: a server that audits and");
    w.line("/// has no hook does not compile.");
    w.line("fn audit<'a>(&'a self, event: &'a veld::platform::AuditEvent) -> impl std::future::Future<Output = Result<(), veld::Error>> + Send + 'a;");
}

/// The signatures of the errors an endpoint declares itself (not the prelude's).
fn own_errors(tree: &Tree<'_>, ep: &Endpoint) -> Vec<String> {
    ep.errors
        .iter()
        .map(|e| tree.ir.decl(e.decl))
        .filter(|d| !crate::tree::is_prelude(tree.ir, d))
        .map(|d| lit(&d.sig))
        .collect()
}

/// `audit_spec`, `audit_principal` and `audit` of a dispatch whose service has an audited endpoint.
pub fn audit_forwards(w: &mut CodeWriter, tree: &Tree<'_>, svc: &Service, typed: Option<&str>) {
    w.open("fn audit_spec(&self, endpoint: usize) -> Option<veld::platform::AuditSpec>");
    w.open("match endpoint");
    for (i, ep) in svc.endpoints.iter().enumerate().filter(|(_, e)| e.audited) {
        w.line(format!(
            "{i} => Some(veld::platform::AuditSpec {{ errors: &[{}] }}),",
            own_errors(tree, ep).join(", ")
        ));
    }
    w.line("_ => None,");
    w.close().close().blank();
    if let Some(ty) = typed {
        w.open("fn audit_principal(&self, ctx: &veld::server::RequestContext) -> Option<(serde_json::Value, &'static veld::schema::Schema)>");
        w.line(format!("let principal = ctx.principal::<{ty}>()?;"));
        w.line(format!(
            "Some((<{ty} as veld::VeldDecl>::to_wire(principal), <{ty} as veld::VeldDecl>::schema()))"
        ));
        w.close().blank();
    }
    w.open("fn audit<'a>(&'a self, event: &'a veld::platform::AuditEvent) -> impl std::future::Future<Output = Result<(), veld::Error>> + Send + 'a");
    w.line("self.hooks.audit(event)");
    w.close().blank();
}

// ---------------------------------------------------------------------------------------------
// The capture of a violation
// ---------------------------------------------------------------------------------------------

/// The hook that turns the capture off: the option `capture-violations` compiles it in, this lets
/// one build run with and without.
pub fn capture_hook(w: &mut CodeWriter) {
    w.blank();
    w.line("/// Whether the events of `on_rule_violation` carry a capture of the request (`spec/rules.md`");
    w.line("/// section 17.3): the parameters, the facts, the caller and the clock, without the values of");
    w.line("/// `@pii` and `@secret` fields. **A capture contains whatever the caller sent**, so do not send it");
    w.line("/// where that data may not go. The default is `true`: the target option `capture-violations`");
    w.line("/// asked for it; return `false` to turn it off for this server.");
    w.line("fn capture_violations(&self) -> bool {");
    w.line("    true");
    w.line("}");
}

/// `audit_principal` (when the audit log does not have it already), `capture_on` and `capture_spec` of
/// a dispatch whose server captures.
pub fn capture_forwards(w: &mut CodeWriter, svc: &Service, typed: Option<&str>, principal: bool) {
    if let Some(ty) = typed.filter(|_| principal) {
        w.open("fn audit_principal(&self, ctx: &veld::server::RequestContext) -> Option<(serde_json::Value, &'static veld::schema::Schema)>");
        w.line(format!("let principal = ctx.principal::<{ty}>()?;"));
        w.line(format!(
            "Some((<{ty} as veld::VeldDecl>::to_wire(principal), <{ty} as veld::VeldDecl>::schema()))"
        ));
        w.close().blank();
    }
    w.open("fn capture_on(&self) -> bool");
    w.line("self.hooks.capture_violations()");
    w.close().blank();
    w.open("fn capture_spec(&self, endpoint: usize) -> Option<veld::platform::CaptureSpec>");
    w.open("match endpoint");
    for (i, ep) in svc.endpoints.iter().enumerate() {
        let facts: Vec<String> = ep.rules.facts.iter().map(|f| lit(&f.name)).collect();
        w.line(format!(
            "{i} => Some(veld::platform::CaptureSpec {{ service: {}, facts: &[{}] }}),",
            lit(&svc.name),
            facts.join(", ")
        ));
    }
    w.line("_ => None,");
    w.close().close().blank();
}

// ---------------------------------------------------------------------------------------------
// Rate limits
// ---------------------------------------------------------------------------------------------

/// Whether an endpoint of the service has a limit counted `by` that subject.
#[must_use]
pub fn svc_limited_by(svc: &Service, by: veld_ir::LimitSubject) -> bool {
    svc.endpoints
        .iter()
        .any(|e| e.limit.is_some_and(|l| l.by == by))
}

/// The members of the hooks of a service with a limit: the limiter (optional), the address for a
/// limit `by: ip` and the caller text for one `by: user` (required: a server without them does not
/// compile). The caller text of an idempotency key is shared when the service has it.
pub fn limit_hooks(w: &mut CodeWriter, address: bool, caller: bool, typed: Option<&str>) {
    w.blank();
    w.line("/// The limiter of the `@limit` endpoints: `take(key, limit, window_seconds)` answers whether the");
    w.line("/// call is allowed. The default is none: the server then counts in memory, per process, and says");
    w.line("/// so once when it starts. A limiter that fails lets the call through; the failure goes to `on_error`.");
    w.open("fn limiter(&self) -> Option<&dyn veld::platform::Limiter>");
    w.line("None");
    w.close();
    if address {
        w.blank();
        w.line("/// The client address of a limit `by: ip`. Only the application knows which proxy header to");
        w.line("/// trust. Required: a server without it does not compile. An `Err` lets the call through and");
        w.line("/// goes to `on_error`.");
        w.line(
            "fn address(&self, ctx: &veld::server::RequestContext) -> Result<String, veld::Error>;",
        );
    }
    if caller {
        let principal = typed.map_or_else(|| "veld::server::Principal".to_string(), str::to_string);
        w.blank();
        w.line("/// The text that tells callers apart for a limit `by: user`: one count per text. Required: a");
        w.line("/// server without it does not compile. An `Err` lets the call through and goes to `on_error`.");
        w.line(format!(
            "fn caller(&self, principal: &{principal}, ctx: &veld::server::RequestContext) -> Result<String, veld::Error>;"
        ));
    }
}

/// `limit_spec`, `limiter`, `limit_caller` and `limit_address` of a dispatch whose service has a
/// limit. `shared` says that the caller text is the one of the idempotency keys.
pub fn limit_forwards(
    w: &mut CodeWriter,
    svc: &Service,
    (address, shared): (bool, bool),
    typed: Option<&str>,
) {
    w.open("fn limit_spec(&self, endpoint: usize) -> Option<veld::platform::LimitSpec>");
    w.open("match endpoint");
    for (i, l) in svc
        .endpoints
        .iter()
        .enumerate()
        .filter_map(|(i, e)| e.limit.map(|l| (i, l)))
    {
        let by = match l.by {
            veld_ir::LimitSubject::User => "User",
            veld_ir::LimitSubject::Tenant => "Tenant",
            veld_ir::LimitSubject::Ip => "Ip",
        };
        w.line(format!(
            "{i} => Some(veld::platform::LimitSpec {{ count: {}, window_seconds: {}, by: veld::platform::LimitBy::{by} }}),",
            l.count,
            l.per.seconds()
        ));
    }
    w.line("_ => None,");
    w.close().close().blank();
    w.open("fn limiter(&self) -> Option<&dyn veld::platform::Limiter>");
    w.line("self.hooks.limiter()");
    w.close().blank();
    if svc_limited_by(svc, veld_ir::LimitSubject::User) {
        w.open("fn limit_caller(&self, ctx: &veld::server::RequestContext) -> Result<String, veld::Error>");
        let principal = typed.map_or_else(
            || "ctx.principal.as_ref()".to_string(),
            |ty| format!("ctx.principal::<{ty}>()"),
        );
        let call = if shared {
            "Ok(self.hooks.idempotency_caller(p, ctx))"
        } else {
            "self.hooks.caller(p, ctx)"
        };
        w.line(format!("match {principal} {{"));
        w.line(format!("    Some(p) => {call},"));
        w.line("    None => Err(veld::Error::other(\"the caller is not known: a limit by user needs it\")),");
        w.line("}");
        w.close().blank();
    }
    if address {
        w.open("fn limit_address(&self, ctx: &veld::server::RequestContext) -> Result<String, veld::Error>");
        w.line("self.hooks.address(ctx)");
        w.close().blank();
    }
}
