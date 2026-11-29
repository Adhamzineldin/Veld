//! Sagas (`spec/platform.md` sections 17 and 18, `spec/targets/java.md` section 19): for every
//! service with a saga endpoint, `<Service>Sagas` with the plan of each saga, the record of the
//! values its steps answer and `resume`. The orchestrator itself is the runtime (`Sagas`,
//! `SagaPlan`, `SagaState`, `SagaStore`).
//!
//! A saga is experimental: a server gets one only with the target option `sagas = "experimental"`.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use veld_codegen::naming;
use veld_codegen::{CodeWriter, FileSet, GenDiagnostic, GenRequest};
use veld_ir::{
    DeclKind, Endpoint, Expr, ExprKind, ExprType, Ir, Root, Saga, SagaCall, SagaValue, Scalar,
    Service, ServiceId, Type,
};

use crate::rule_expr::{EndpointScope, JavaExpr, ScopeVar};
use crate::spec::{RequestNames, method_name, param_idents};
use crate::tree::{FileCtx, Tree, java_path};
use crate::types::{codec_expr, java_type, nullable};
use crate::util::{add_file, doc_comment, java_str, member_ident, unique};

/// The value of the target option `sagas`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SagasMode {
    /// Sagas are generated, and may change in a later version.
    Experimental,
}

/// Whether the endpoint is a saga.
#[must_use]
pub fn is_saga(ep: &Endpoint) -> bool {
    ep.saga.is_some()
}

/// Whether the service has a saga endpoint.
#[must_use]
pub fn service_has_sagas(svc: &Service) -> bool {
    svc.endpoints.iter().any(is_saga)
}

/// Whether any of the services has a saga endpoint.
#[must_use]
pub fn services_have_sagas(ir: &Ir, services: &[ServiceId]) -> bool {
    services.iter().any(|s| service_has_sagas(ir.service(*s)))
}

fn sagas_of(svc: &Service) -> impl Iterator<Item = &Endpoint> {
    svc.endpoints.iter().filter(|ep| is_saga(ep))
}

/// The services the sagas of the request call, in service order, each once.
fn callees(req: &GenRequest<'_>) -> Vec<ServiceId> {
    let mut out = BTreeSet::new();
    for sid in &req.services {
        for ep in sagas_of(req.ir.service(*sid)) {
            if let Some(saga) = &ep.saga {
                out.extend(saga.calls().map(|c| c.service));
            }
        }
    }
    out.into_iter().collect()
}

/// The request with the services its sagas call added to the ones whose clients are generated: a
/// step goes through the generated client of its service, so every service a saga calls is
/// consumed, the saga's own service and the services of its own package included.
#[must_use]
pub fn with_callees<'a>(req: &GenRequest<'a>) -> GenRequest<'a> {
    let mut consumes = req.consumes.clone();
    for sid in callees(req) {
        if !consumes.contains(&sid) {
            consumes.push(sid);
        }
    }
    GenRequest {
        consumes,
        ..req.clone()
    }
}

/// `E0801` for a server with a saga and no `sagas = "experimental"`, at the first saga endpoint.
///
/// # Errors
/// The first saga endpoint of the request, when the option is not set.
pub fn require_option(
    req: &GenRequest<'_>,
    option: Option<SagasMode>,
) -> Result<(), Vec<GenDiagnostic>> {
    if option.is_some() {
        return Ok(());
    }
    for sid in &req.services {
        let svc = req.ir.service(*sid);
        if let Some(ep) = sagas_of(svc).next() {
            let mut d = GenDiagnostic::new(
                "E0801",
                format!(
                    "{}.{}: a `saga` endpoint needs the target option `sagas = \"experimental\"`: the feature `sagas` is experimental in this version",
                    svc.name, ep.name
                ),
            );
            d.origin = Some(ep.origin.clone());
            return Err(vec![d]);
        }
    }
    Ok(())
}

/// What a saga endpoint cannot have in the `java` generator: tenancy is enforced on what a handler
/// returns, and a saga returns what a step answered.
#[must_use]
pub fn refusals(tree: &Tree<'_>, svc: &Service) -> Vec<GenDiagnostic> {
    let mut out = Vec::new();
    for ep in sagas_of(svc) {
        if tree.platform.tenancy {
            let mut d = GenDiagnostic::new(
                "E0801",
                format!(
                    "{}.{}: a `saga` endpoint in a server that enforces tenancy is not supported by the `java` generator: the answer of a saga is not checked for the caller's tenant",
                    svc.name, ep.name
                ),
            );
            d.origin = Some(ep.origin.clone());
            out.push(d);
        }
    }
    out
}

/// Whether an argument of a saga of the services is computed (not a plain path): the output then
/// carries the rule classes, which the printed code calls.
#[must_use]
pub fn needs_rules(ir: &Ir, services: &[ServiceId]) -> bool {
    services.iter().any(|s| {
        sagas_of(ir.service(*s)).any(|ep| {
            ep.saga.as_ref().is_some_and(|saga| {
                saga.calls().any(|c| {
                    c.args.iter().any(|a| {
                        a.value
                            .exprs()
                            .iter()
                            .any(|e| !matches!(e.e, ExprKind::Path(_)))
                    })
                })
            })
        })
    })
}

/// What the Javadoc of the handler of a service with a saga says about the thread of a request.
pub const HANDLER_NOTE: &str = "A saga endpoint has no method in the service: its orchestrator answers it, and the plans are in the `Sagas` class of the service. A saga runs inside its request, for as long as it takes: the request waits for the answer, and the thread that serves it is blocked until the saga ends (up to its `timeout`, and longer when a compensation is retried). Give a saga a short `timeout` where threads are scarce.";

/// The name of the class that holds the plans of a service: `<Service>Sagas`.
#[must_use]
pub fn class_name(svc: &Service) -> String {
    format!("{}Sagas", naming::pascal(&svc.name))
}

/// The name of the plan constant of a saga endpoint.
#[must_use]
pub fn plan_const(ep: &Endpoint) -> String {
    format!("{}_PLAN", naming::screaming_snake(&ep.name))
}

/// The `<Target>Clients` type of the target: the type of the clients the hooks carry.
#[must_use]
pub fn clients_fqn(tree: &Tree<'_>) -> Option<String> {
    let info = tree.runtime_config.as_ref()?;
    Some(format!("{}.{}", info.package, info.clients_name()))
}

/// The type of the orchestrator hooks of a service: `SagaHooks<RuntimeClients>`.
#[must_use]
pub fn hooks_type(fc: &mut FileCtx<'_, '_>) -> String {
    let clients = match clients_fqn(fc.tree) {
        Some(fqn) => fc.name(&fqn),
        None => "Object".to_string(),
    };
    format!("{}<{clients}>", fc.rt("SagaHooks"))
}

/// The lines the hooks of a service with sagas register besides `builder.sagas(..)`: the store of
/// the idempotency hook, which the router core asks for and a saga never uses.
#[must_use]
pub fn registrations(fc: &mut FileCtx<'_, '_>, svc: &Service, needs_store: bool) -> Vec<String> {
    if !service_has_sagas(svc) || needs_store {
        return Vec::new();
    }
    let sagas = fc.rt("Sagas");
    vec![format!(
        "builder.idempotencyStore({sagas}.unusedIdempotencyStore());"
    )]
}

// -- the emitter ------------------------------------------------------------------------------

/// Everything the plans of one service need to name.
struct Plans<'t, 'a> {
    /// The server's own tree.
    own: &'t Tree<'a>,
    /// The client tree of every service a saga of the service calls.
    callees: BTreeMap<ServiceId, Tree<'a>>,
    /// The getter of each client in `<Target>Clients`.
    getters: BTreeMap<ServiceId, String>,
    /// `RuntimeClients`, as a fully qualified name.
    clients: String,
}

/// What printing one saga needs.
struct Site<'p, 't, 'a> {
    plans: &'p Plans<'t, 'a>,
    svc: &'p Service,
    ep: &'p Endpoint,
    saga: &'p Saga,
    /// The request record of the saga, as the file writes it.
    request: String,
    /// The steps of the saga: the name, the record component and the type of the value.
    steps: Vec<StepInfo>,
    /// `RuntimeClients, CheckoutRequest, CheckoutRequestSteps`, as the file writes them.
    types: String,
}

struct StepInfo {
    name: String,
    ident: String,
    callee: ServiceId,
    ty: Option<Type>,
}

/// Adds `<Service>Sagas` for every service of the tree with a saga.
///
/// # Errors
/// `E0801` for what the generator cannot print.
pub fn emit(files: &mut FileSet, tree: &Tree<'_>) -> Result<(), Vec<GenDiagnostic>> {
    let mut diags = Vec::new();
    for sid in &tree.services {
        let svc = tree.ir.service(*sid);
        if !service_has_sagas(svc) || !crate::events::serves_http(svc) {
            continue;
        }
        let Some(plans) = Plans::new(tree, svc) else {
            return Err(vec![GenDiagnostic::new(
                "E0801",
                format!(
                    "{}: a saga needs the runtime config of the target, which this target does not have",
                    svc.name
                ),
            )]);
        };
        let package = tree.api_package(svc.package, "server");
        let class = class_name(svc);
        let mut fc = FileCtx::new(tree, &package, &class);
        let mut w = CodeWriter::new();
        write_class(&mut w, &mut fc, &plans, svc, &class, &mut diags);
        add_file(files, &java_path(&package, &class), fc.finish(&w.finish()))?;
    }
    if diags.is_empty() { Ok(()) } else { Err(diags) }
}

impl<'t, 'a> Plans<'t, 'a> {
    fn new(own: &'t Tree<'a>, svc: &Service) -> Option<Self> {
        let info = own.runtime_config.as_ref()?;
        let getters: BTreeMap<ServiceId, String> =
            crate::config::client_getters(own.ir, &info.model)
                .into_iter()
                .collect();
        let mut callees = BTreeMap::new();
        for ep in sagas_of(svc) {
            for call in ep.saga.iter().flat_map(Saga::calls) {
                let callee = own.ir.service(call.service);
                callees.entry(call.service).or_insert_with(|| {
                    Tree::new(
                        own.ir,
                        &crate::consumed_base(&own.base, callee),
                        &own.runtime,
                        vec![call.service],
                    )
                });
            }
        }
        Some(Self {
            own,
            callees,
            getters,
            clients: clients_fqn(own)?,
        })
    }

    /// The client tree of a service a saga calls (`new` made one for each).
    fn callee(&self, id: ServiceId) -> &Tree<'a> {
        self.callees.get(&id).unwrap_or(self.own)
    }
}

fn write_class<'a>(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, 'a>,
    plans: &Plans<'_, 'a>,
    svc: &Service,
    class: &str,
    diags: &mut Vec<GenDiagnostic>,
) {
    doc_comment(
        w,
        Some(&format!(
            "The plans of the sagas of `{}` (spec/platform.md sections 17 and 18): the steps of each, the calls with their arguments, the timeout and the errors that pass through, and `resume`.",
            svc.name
        )),
        &[],
        None,
    );
    w.line("@SuppressWarnings(\"deprecation\")");
    w.open(format!("public final class {class}"));
    w.line(format!("private {class}() {{}}"));
    w.blank();
    write_helpers(w, fc);
    let names = RequestNames::new(plans.own.ir, &plans.own.services);
    let mut constants = Vec::new();
    for ep in sagas_of(svc) {
        write_saga(w, fc, plans, (&names, svc, ep), diags);
        constants.push(plan_const(ep));
    }
    write_resume(w, fc, svc, &constants);
    w.close();
}

/// `read` and `bridge`, the two helpers the plans call.
fn write_helpers(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>) {
    let (json, codec, map) = (fc.rt("Json"), fc.rt("Codec"), fc.name("java.util.Map"));
    w.line("/** The value of a step that answered, in the type of the client that made the call, or `null`. */");
    w.open(format!(
        "private static <T> T read({map}<String, {json}> values, String name, {codec}<T> codec)"
    ));
    w.line(format!("{json} wire = values.get(name);"));
    w.line("return wire == null ? null : codec.decode(wire);");
    w.close();
    w.blank();
    w.line("/** A value of one tree as the same value of another: the models of a client tree are not the ones of the server's own tree, so a value goes through its wire form. */");
    w.open(format!(
        "private static <A, B> B bridge(A value, {codec}<A> from, {codec}<B> to)"
    ));
    w.line("return value == null ? null : to.decode(from.encode(value));");
    w.close();
    w.blank();
}

fn endpoint_of<'i>(ir: &'i Ir, call: &SagaCall) -> Option<&'i Endpoint> {
    ir.service(call.service)
        .endpoints
        .iter()
        .find(|e| e.name == call.endpoint)
}

fn write_saga<'a>(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, 'a>,
    plans: &Plans<'_, 'a>,
    (names, svc, ep): (&RequestNames, &Service, &Endpoint),
    diags: &mut Vec<GenDiagnostic>,
) {
    let Some(saga) = &ep.saga else { return };
    let record = names.get(svc.id, &ep.name);
    let request = fc.name(&format!(
        "{}.{record}",
        plans.own.api_package(svc.package, "server")
    ));
    let steps_type = format!("{record}Steps");
    let idents = unique(saga.steps.iter().map(|s| member_ident(&s.name)).collect());
    let steps = saga
        .steps
        .iter()
        .zip(idents)
        .map(|(s, ident)| StepInfo {
            name: s.name.clone(),
            ident,
            callee: s.call.service,
            ty: endpoint_of(plans.own.ir, &s.call).and_then(|e| e.success.ty.clone()),
        })
        .collect();
    let site = Site {
        plans,
        svc,
        ep,
        saga,
        types: format!("{}, {request}, {steps_type}", fc.name(&plans.clients)),
        request,
        steps,
    };
    write_steps_record(w, fc, &site, &steps_type);
    write_plan(w, fc, &site, &steps_type, diags);
}

/// The record of the values the steps answered: what a later call reads.
fn write_steps_record<'a>(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, 'a>,
    site: &Site<'_, '_, 'a>,
    name: &str,
) {
    let (json, map) = (fc.rt("Json"), fc.name("java.util.Map"));
    w.line(format!(
        "/** The values the steps of `{}` answered, by step name: what a later call reads. A step that has not answered, or has no body, is `null`. */",
        site.ep.name
    ));
    let mut comps = Vec::new();
    let mut reads = Vec::new();
    for s in &site.steps {
        let Some(ty) = &s.ty else { continue };
        let (java, codec) = fc.through(site.plans.callee(s.callee), |c| {
            (java_type(c, ty, true), codec_expr(c, ty))
        });
        comps.push(format!("{java} {}", s.ident));
        reads.push(format!("read(values, {}, {codec})", java_str(&s.name)));
    }
    w.line("@SuppressWarnings(\"deprecation\")");
    w.open(format!("public record {name}({})", comps.join(", ")));
    w.open(format!(
        "static {name} fromWire({map}<String, {json}> values)"
    ));
    w.line(format!("return new {name}({});", reads.join(", ")));
    w.close();
    w.close();
    w.blank();
}

fn write_plan<'a>(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, 'a>,
    site: &Site<'_, '_, 'a>,
    steps_type: &str,
    diags: &mut Vec<GenDiagnostic>,
) {
    let (plan, list, map) = (
        fc.rt("SagaPlan"),
        fc.name("java.util.List"),
        fc.name("java.util.Map"),
    );
    let types = &site.types;
    let Some((errors, passes, failed_status)) = errors_of(fc, site, diags) else {
        return;
    };
    w.line(format!(
        "/** The plan of `{}`: the steps, their calls and the arguments of each, the timeout and the errors that pass through. */",
        site.ep.name
    ));
    w.line(format!(
        "public static final {plan}<{types}> {} =",
        plan_const(site.ep)
    ));
    w.indent().indent();
    w.line(format!("new {plan}<{types}>("));
    w.indent().indent();
    w.line(format!("{},", java_str(&site.ep.sig)));
    w.line(format!("{}L,", site.saga.timeout_ms));
    w.line(format!("{}::fromWire,", site.request));
    w.line(format!("{steps_type}::fromWire,"));
    w.line(format!("{list}.<{plan}.Step<{types}>>of("));
    w.indent().indent();
    let count = site.saga.steps.len();
    for (i, step) in site.saga.steps.iter().enumerate() {
        write_step(w, fc, site, step, i + 1 == count, diags);
    }
    w.dedent().dedent();
    w.line(format!("{map}.ofEntries({errors}),"));
    w.line(format!("{list}.of({passes}),"));
    w.line(format!("{failed_status},"));
    w.line(format!("{},", site.ep.success.ty.is_some()));
    w.line(format!("{});", site.ep.success.status));
    w.dedent().dedent();
    w.dedent().dedent();
    w.blank();
}

/// `"SagaFailed", X.VELD_SIG, ..`, the signatures that pass through and the status of `SagaFailed`.
fn errors_of(
    fc: &mut FileCtx<'_, '_>,
    site: &Site<'_, '_, '_>,
    diags: &mut Vec<GenDiagnostic>,
) -> Option<(String, String, u16)> {
    let tree = site.plans.own;
    let Some(failed) = tree.prelude_decl("SagaFailed") else {
        let mut d = GenDiagnostic::new(
            "E0801",
            format!(
                "{}.{}: the prelude has no `SagaFailed`",
                site.svc.name, site.ep.name
            ),
        );
        d.origin = Some(site.ep.origin.clone());
        diags.push(d);
        return None;
    };
    let status = site
        .ep
        .errors
        .iter()
        .find(|e| e.decl == failed)
        .map_or(502, |e| e.status);
    let mut named: BTreeMap<String, String> = BTreeMap::new();
    named.insert(
        "SagaFailed".to_string(),
        format!("{}.VELD_SIG", fc.decl(failed)),
    );
    let mut passes = Vec::new();
    for id in &site.saga.passes {
        let sig = format!("{}.VELD_SIG", fc.decl(*id));
        named.insert(tree.ir.decl(*id).name.clone(), sig.clone());
        passes.push(sig);
    }
    let map = fc.name("java.util.Map");
    let errors: Vec<String> = named
        .iter()
        .map(|(n, sig)| format!("{map}.entry({}, {sig})", java_str(n)))
        .collect();
    Some((errors.join(", "), passes.join(", "), status))
}

fn write_step<'a>(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, 'a>,
    site: &Site<'_, '_, 'a>,
    step: &veld_ir::SagaStep,
    last: bool,
    diags: &mut Vec<GenDiagnostic>,
) {
    let plan = fc.rt("SagaPlan");
    w.line(format!("new {plan}.Step<{}>(", site.types));
    w.indent().indent();
    w.line(format!("{},", java_str(&step.name)));
    write_call(w, fc, site, &step.call, ",", diags);
    match &step.compensate {
        Some(c) => write_call(w, fc, site, c, "", diags),
        None => {
            w.line("null");
        }
    }
    w.dedent().dedent();
    // The last step also closes `List.of(`.
    w.line(if last {
        ")),".to_string()
    } else {
        "),".to_string()
    });
}

fn write_call<'a>(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, 'a>,
    site: &Site<'_, '_, 'a>,
    call: &SagaCall,
    end: &str,
    diags: &mut Vec<GenDiagnostic>,
) {
    let ir = site.plans.own.ir;
    let Some(callee) = endpoint_of(ir, call) else {
        diags.push(GenDiagnostic::new(
            "E0801",
            format!(
                "{}: the saga calls an endpoint that does not exist",
                site.svc.name
            ),
        ));
        return;
    };
    let plan = fc.rt("SagaPlan");
    let svc = ir.service(call.service);
    let getter = site
        .plans
        .getters
        .get(&call.service)
        .cloned()
        .unwrap_or_default();
    let (locals, request) = request_code(fc, site, call, callee, diags);
    let invoke = format!("clients.{getter}().{}({request})", method_name(callee));
    w.line(format!(
        "new {plan}.Call<{}>({}, {},",
        site.types,
        java_str(&svc.name),
        java_str(&callee.name)
    ));
    w.indent().indent();
    // The arguments are built first, apart from the call: an argument that cannot be built fails
    // the step at once (spec/platform.md section 18.1, item 13), it is never "no answer".
    w.line("(p, f) -> {");
    w.indent();
    for l in &locals {
        w.line(l.clone());
    }
    let send = match &callee.success.ty {
        Some(ty) => {
            let codec = fc.through(site.plans.callee(call.service), |c| codec_expr(c, ty));
            format!("(clients, key) -> {codec}.encode({invoke});")
        }
        None => format!("(clients, key) -> {{ {invoke}; return null; }};"),
    };
    w.line(format!("return {send}"));
    w.dedent();
    w.line(format!("}}){end}"));
    w.dedent().dedent();
}

/// The locals that build the arguments (`Type a0 = ..;`, in the types of the callee's client) and
/// `new HoldRequest(a0, null, key)`: the request record of the client of the callee, with an
/// argument for each parameter, `null` for one not given, and the key.
fn request_code<'a>(
    fc: &mut FileCtx<'_, 'a>,
    site: &Site<'_, '_, 'a>,
    call: &SagaCall,
    callee: &Endpoint,
    diags: &mut Vec<GenDiagnostic>,
) -> (Vec<String>, String) {
    let tree = site.plans.callee(call.service);
    let names = RequestNames::new(tree.ir, &tree.services);
    let svc = tree.ir.service(call.service);
    let class = fc.name(&format!(
        "{}.{}",
        tree.api_package(svc.package, "client"),
        names.get(svc.id, &callee.name)
    ));
    let mut locals = Vec::new();
    let mut args = Vec::new();
    for (param, _) in param_idents(callee) {
        match call.args.iter().find(|a| a.name == param.name) {
            Some(arg) => {
                let code = value_code(fc, site, (&arg.value, &param.ty), call.service, diags);
                let ty = fc.through(tree, |c| java_type(c, &param.ty, param.optional));
                let local = format!("a{}", locals.len());
                locals.push(format!("{ty} {local} = {code};"));
                args.push(local);
            }
            None => args.push(zero(&param.ty, param.optional)),
        }
    }
    if callee.rules.version.is_some() {
        args.push("null".to_string());
    }
    args.push("key".to_string());
    (locals, format!("new {class}({})", args.join(", ")))
}

/// What stands for a value that was not given: `null`, or the zero of a primitive.
fn zero(ty: &Type, nullable: bool) -> String {
    match (ty, nullable) {
        (Type::Scalar(Scalar::Int), false) => "0".to_string(),
        (Type::Scalar(Scalar::Long), false) => "0L".to_string(),
        (Type::Scalar(Scalar::Float), false) => "0.0".to_string(),
        (Type::Scalar(Scalar::Bool), false) => "false".to_string(),
        _ => "null".to_string(),
    }
}

/// The argument of a call, in the types of the callee's client tree. `target` is the type the
/// callee expects.
fn value_code<'a>(
    fc: &mut FileCtx<'_, 'a>,
    site: &Site<'_, '_, 'a>,
    (value, target): (&SagaValue, &Type),
    callee: ServiceId,
    diags: &mut Vec<GenDiagnostic>,
) -> String {
    match value {
        SagaValue::Expr(e) => expr_code(fc, site, e, target, callee, diags),
        SagaValue::Object { object } => {
            let model = match target {
                Type::Decl(id) => match &site.plans.own.ir.decl(*id).kind {
                    DeclKind::Model(m) => Some((*id, m)),
                    DeclKind::Error(_)
                    | DeclKind::Enum(_)
                    | DeclKind::Union(_)
                    | DeclKind::Const(_)
                    | DeclKind::Event(_) => None,
                },
                Type::Scalar(_) | Type::List(_) | Type::Map(_) | Type::Page(_) => None,
            };
            let Some((id, model)) = model else {
                diags.push(unsupported(
                    site,
                    "an object value for a parameter that is not a model",
                ));
                return "null".to_string();
            };
            let mut parts = Vec::new();
            for field in &model.fields {
                let code = match object.iter().find(|f| f.name == field.name) {
                    Some(f) => value_code(fc, site, (&f.value, &field.ty), callee, diags),
                    None => zero(&field.ty, nullable(field)),
                };
                parts.push(code);
            }
            let class = fc.through(site.plans.callee(callee), |c| c.decl(id));
            format!("new {class}({})", parts.join(", "))
        }
    }
}

/// An expression as the callee's client wants it: a plain path is read as it is, anything else is
/// computed with the rule helpers and turned back into the type the developer sees. A value whose
/// type has a declaration is another class in the tree it came from than in the callee's tree, so
/// it goes through its wire form.
fn expr_code<'a>(
    fc: &mut FileCtx<'_, 'a>,
    site: &Site<'_, '_, 'a>,
    e: &Expr,
    target: &Type,
    callee: ServiceId,
    diags: &mut Vec<GenDiagnostic>,
) -> String {
    // A `duration` has no developer-facing form in the clients of this target.
    if matches!(e.t, ExprType::Duration) {
        diags.push(unsupported(site, "an argument that is a duration"));
        return "null".to_string();
    }
    let (code, notes) = {
        let mut printer = JavaExpr::for_endpoint(fc, scope_of(site));
        let code = printer.app_value(e);
        (code, printer.unsupported().to_vec())
    };
    for note in notes {
        diags.push(unsupported(site, &note));
    }
    let Some(code) = code else {
        diags.push(unsupported(site, "an argument that is a duration"));
        return "null".to_string();
    };
    let ExprType::Type(ty) = &e.t else {
        return code;
    };
    if !has_decl(ty) {
        return code;
    }
    let from_codec = fc.through(source_tree(site, e), |c| codec_expr(c, ty));
    let to_codec = fc.through(site.plans.callee(callee), |c| codec_expr(c, target));
    format!("bridge({code}, {from_codec}, {to_codec})")
}

/// The tree whose classes a plain path reads: the server's own for a parameter, the client tree
/// of the step's service for a step. Anything computed is in the server's own tree.
fn source_tree<'p, 't, 'a>(site: &Site<'p, 't, 'a>, e: &Expr) -> &'p Tree<'a> {
    if let ExprKind::Path(p) = &e.e
        && let Root::Fact(name) = &p.root
        && let Some(step) = site.steps.iter().find(|s| &s.name == name)
    {
        return site.plans.callee(step.callee);
    }
    site.plans.own
}

fn has_decl(ty: &Type) -> bool {
    match ty {
        Type::Scalar(_) => false,
        Type::List(t) | Type::Map(t) => has_decl(t),
        Type::Decl(_) | Type::Page(_) => true,
    }
}

/// The names an argument reads: the parameters of the saga (`p`) and the values of the steps (`f`).
fn scope_of(site: &Site<'_, '_, '_>) -> EndpointScope {
    EndpointScope {
        params: param_idents(site.ep)
            .into_iter()
            .map(|(p, ident)| ScopeVar {
                name: p.name.clone(),
                code: format!("p.{ident}()"),
                ty: p.ty.clone(),
                optional: p.optional,
            })
            .collect(),
        facts: site
            .steps
            .iter()
            .filter_map(|s| {
                s.ty.as_ref().map(|ty| ScopeVar {
                    name: s.name.clone(),
                    code: format!("f.{}()", s.ident),
                    ty: ty.clone(),
                    optional: true,
                })
            })
            .collect(),
        principal: None,
        result: None,
    }
}

fn unsupported(site: &Site<'_, '_, '_>, what: &str) -> GenDiagnostic {
    let mut d = GenDiagnostic::new(
        "E0801",
        format!(
            "{}.{}: generator `java` cannot represent {what} in a saga",
            site.svc.name, site.ep.name
        ),
    );
    d.origin = Some(site.ep.origin.clone());
    d
}

fn write_resume(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, svc: &Service, constants: &[String]) {
    let (plan, sagas, options) = (fc.rt("SagaPlan"), fc.rt("Sagas"), fc.rt("SagaOptions"));
    let map = fc.name("java.util.Map");
    let hooks = format!("{}Hooks", naming::pascal(&svc.name));
    let entries: Vec<String> = constants
        .iter()
        .map(|c| format!("{map}.entry({c}.operation(), {c})"))
        .collect();
    w.line(format!(
        "/** The plans of the sagas of `{}`, by the signature of their endpoint. */",
        svc.name
    ));
    w.line(format!(
        "public static final {map}<String, {plan}<?, ?, ?>> PLANS = {map}.<String, {plan}<?, ?, ?>>ofEntries({});",
        entries.join(", ")
    ));
    w.blank();
    w.line(format!(
        "/** Goes on with the sagas of `{}` that are running or compensating in the store: claims each and continues where its saved state ends (spec/platform.md section 18, item 6). Run it when the server starts and on an interval. */",
        svc.name
    ));
    w.open(format!(
        "public static {sagas}.Report resume({hooks} hooks) throws Exception"
    ));
    w.line("return resume(hooks, null);");
    w.close();
    w.blank();
    w.line("/** Like `resume(hooks)`, with options (a clock, a wait, a bound for the calls, the owner and the lease of a claim) that take the place of the ones of the hooks. */");
    w.open(format!(
        "public static {sagas}.Report resume({hooks} hooks, {options} options) throws Exception"
    ));
    w.line(format!(
        "return {sagas}.resume(PLANS, hooks.sagas(), options);"
    ));
    w.close();
}
