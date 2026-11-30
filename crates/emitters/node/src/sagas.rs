//! Sagas (`spec/platform.md` sections 17 and 18, `spec/targets/typescript.md` section 5m): the
//! runtime `runtime/sagas.ts`, and for every service with a saga endpoint `server/<service>-sagas.ts`
//! with the plan of each saga, the types of the hooks and `resume<Service>Sagas`.
//!
//! A saga is experimental: a server gets one only with the target option `sagas = "experimental"`.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use veld_codegen::naming;
use veld_codegen::{CodeWriter, FileSet, GenDiagnostic, GenRequest};
use veld_emit_typescript::client::RequestNames;
use veld_emit_typescript::derived::to_source;
use veld_emit_typescript::expr::{EndpointPrinter, EndpointScope};
use veld_emit_typescript::tree::{FileCtx, Tree};
use veld_emit_typescript::util::{add_file, method_key, prop_key, ts_str};
use veld_emit_typescript::validate::schema_expr;
use veld_ir::{
    Constraints, Endpoint, Expr, ExprType, Saga, SagaCall, SagaValue, Service, ServiceId,
};

use crate::server::module_of as service_module;

/// The embedded `runtime/sagas.ts`.
const RUNTIME: &str = include_str!("../runtime/sagas.ts");

/// The value of the target option `sagas`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SagasMode {
    /// Sagas are generated, and may change in a later version.
    Experimental,
}

/// Whether the endpoint is a saga.
pub(crate) fn is_saga(ep: &Endpoint) -> bool {
    ep.saga.is_some()
}

/// Whether the service has a saga endpoint.
pub(crate) fn service_has_sagas(svc: &Service) -> bool {
    svc.endpoints.iter().any(is_saga)
}

/// Whether the service has an `@idempotent` endpoint that is not a saga: only that one uses the
/// `IdempotencyStore`.
pub(crate) fn service_has_store_endpoint(svc: &Service) -> bool {
    svc.endpoints
        .iter()
        .any(|ep| ep.idempotency.is_some() && !is_saga(ep))
}

/// Whether the hooks of the service have an `idempotency` member: a store for an endpoint that
/// uses one, or the caller hook that a keyed endpoint scoped to the caller shares.
pub(crate) fn service_has_idempotency_hook(svc: &Service) -> bool {
    service_has_store_endpoint(svc)
        || svc
            .endpoints
            .iter()
            .any(|ep| ep.idempotency.as_ref().is_some_and(|i| i.caller))
}

fn sagas_of(svc: &Service) -> impl Iterator<Item = &Endpoint> {
    svc.endpoints.iter().filter(|ep| is_saga(ep))
}

/// The services the sagas of `services` call, in service order, each once.
pub(crate) fn callees(req: &GenRequest<'_>) -> Vec<ServiceId> {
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

/// The request with the services its sagas call added to the ones whose clients are generated:
/// a step goes through the generated client of its service, so every service a saga calls is
/// consumed, the saga's own service and the services of its own package included.
pub(crate) fn with_callees<'a>(req: &GenRequest<'a>) -> GenRequest<'a> {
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
pub(crate) fn require_option(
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

/// What a saga endpoint cannot have in the `node` generator: tenancy is enforced on what a handler
/// returns, and a saga returns what a step answered.
pub(crate) fn unsupported(
    tree: &Tree<'_>,
    svc: &Service,
    ep: &Endpoint,
    diags: &mut Vec<GenDiagnostic>,
) {
    if is_saga(ep) && tree.uses_tenancy() {
        let mut d = GenDiagnostic::new(
            "E0801",
            format!(
                "{}.{}: a `saga` endpoint in a server that enforces tenancy is not supported by the `node` generator: the answer of a saga is not checked for the caller's tenant",
                svc.name, ep.name
            ),
        );
        d.origin = Some(ep.origin.clone());
        diags.push(d);
    }
}

/// Adds `runtime/sagas.ts` and the module of every service with a saga. `keys` maps a service
/// to the key of its client in `createClients`. Returns the module paths for the barrel.
pub fn emit(
    files: &mut FileSet,
    tree: &Tree<'_>,
    keys: &BTreeMap<ServiceId, String>,
) -> Result<Vec<String>, Vec<GenDiagnostic>> {
    if !tree.uses_sagas() {
        return Ok(Vec::new());
    }
    add_file(
        files,
        &format!("{}.ts", tree.sagas_module()),
        RUNTIME.to_string(),
    )?;
    let names = RequestNames::new(tree.ir, &tree.services);
    let mut modules = Vec::new();
    let mut diags = Vec::new();
    for sid in &tree.services {
        let svc = tree.ir.service(*sid);
        if !service_has_sagas(svc) {
            continue;
        }
        let module = module_of(tree, svc);
        let mut fc = FileCtx::new(tree, &module);
        let mut w = CodeWriter::new();
        write_service(&mut w, &mut fc, (&names, keys), svc, &mut diags);
        add_file(files, &format!("{module}.ts"), fc.finish(&w.finish()))?;
        modules.push(module);
    }
    if diags.is_empty() {
        Ok(modules)
    } else {
        Err(diags)
    }
}

/// Root-relative module path of the sagas of a service.
pub(crate) fn module_of(tree: &Tree<'_>, svc: &Service) -> String {
    format!("{}server/{}-sagas", tree.root, naming::kebab(&svc.name))
}

/// The name of the hooks type the application gives the orchestrator.
pub(crate) fn hooks_name(svc: &Service) -> String {
    format!("{}SagaHooks", naming::pascal(&svc.name))
}

/// The name of the plan constant of a saga endpoint.
pub(crate) fn plan_name(ep: &Endpoint) -> String {
    format!("{}Plan", naming::camel(&ep.name))
}

fn clients_name(svc: &Service) -> String {
    format!("{}SagaClients", naming::pascal(&svc.name))
}

/// `.name`, or `['name']` for a name that is not an identifier.
fn access(name: &str) -> String {
    let key = method_key(name);
    if key.starts_with('\'') {
        format!("[{key}]")
    } else {
        format!(".{key}")
    }
}

fn endpoint_of<'a>(tree: &'a Tree<'_>, call: &SagaCall) -> Option<&'a Endpoint> {
    tree.ir
        .service(call.service)
        .endpoints
        .iter()
        .find(|e| e.name == call.endpoint)
}

fn used_services(svc: &Service) -> Vec<ServiceId> {
    let mut out = BTreeSet::new();
    for ep in sagas_of(svc) {
        if let Some(saga) = &ep.saga {
            out.extend(saga.calls().map(|c| c.service));
        }
    }
    out.into_iter().collect()
}

fn write_service(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    (names, keys): (&RequestNames, &BTreeMap<ServiceId, String>),
    svc: &Service,
    diags: &mut Vec<GenDiagnostic>,
) {
    let sagas_module = fc.tree.sagas_module();
    let clients = clients_name(svc);
    let store = {
        fc.import(&sagas_module, "SagaStore", false);
        "SagaStore"
    };
    fc.import(&sagas_module, "SagaOptions", false);
    fc.import(&sagas_module, "SagaState", false);
    fc.import("runtime", "Clients", false);
    let mut used = Vec::new();
    for sid in used_services(svc) {
        match keys.get(&sid) {
            Some(k) => used.push(ts_str(k)),
            None => diags.push(GenDiagnostic::new(
                "E0801",
                format!(
                    "{}: the saga calls `{}`, which has no generated client",
                    svc.name,
                    fc.tree.ir.service(sid).name
                ),
            )),
        }
    }
    w.line(format!(
        "/** The clients the sagas of `{}` call their steps through: the ones `createClients` builds, with the application's own credentials. */",
        svc.name
    ));
    w.line(format!(
        "export type {clients} = Pick<Clients, {}>;",
        used.join(" | ")
    ));
    w.blank();
    w.line(format!(
        "/** What the application gives the orchestrator of `{}` (spec/platform.md section 18): the store of its sagas, the clients of the services its steps call, and the hook of a saga that is stuck. */",
        svc.name
    ));
    w.open(format!("export interface {}", hooks_name(svc)));
    w.line(format!("store: {store};"));
    w.line(format!("clients: {clients};"));
    w.line("onSagaStuck?: (state: SagaState) => void | Promise<void>;");
    w.line("options?: SagaOptions;");
    w.close();
    w.blank();
    let mut plans = Vec::new();
    for ep in sagas_of(svc) {
        write_saga(w, fc, (names, keys), (svc, ep), diags);
        plans.push(plan_name(ep));
    }
    write_resume(w, fc, svc, &plans);
}

fn steps_name(request: &str) -> String {
    format!("{request}Steps")
}

fn write_saga(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    (names, keys): (&RequestNames, &BTreeMap<ServiceId, String>),
    (svc, ep): (&Service, &Endpoint),
    diags: &mut Vec<GenDiagnostic>,
) {
    let Some(saga) = &ep.saga else { return };
    let request = names.get(svc.id, &ep.name);
    fc.import(&service_module(fc.tree, svc), &request, false);
    let steps = steps_name(&request);
    w.line(format!(
        "/** The values the steps of `{}` answered, by step name: what a later call reads. A step without a body has none. */",
        ep.name
    ));
    w.open(format!("export interface {steps}"));
    for step in &saga.steps {
        let Some(callee) = endpoint_of(fc.tree, &step.call).filter(|e| e.success.ty.is_some())
        else {
            continue;
        };
        let key = keys.get(&step.call.service).cloned().unwrap_or_default();
        w.line(format!(
            "{}: Awaited<ReturnType<Clients[{}][{}]>>;",
            prop_key(&step.name),
            ts_str(&key),
            ts_str(&method_name(&callee.name))
        ));
    }
    w.close();
    w.blank();
    w.line(format!(
        "/** The plan of `{}`: the steps, their calls and the arguments of each, the timeout and the errors that pass through. */",
        ep.name
    ));
    let plan = fc.tree.sagas_module();
    fc.import(&plan, "SagaPlan", false);
    w.open_with(format!("export const {}: SagaPlan =", plan_name(ep)), " {");
    w.line(format!("operation: {},", ts_str(&ep.sig)));
    w.line(format!("timeoutMs: {},", saga.timeout_ms));
    write_parameters(w, fc, ep);
    w.open_with("steps:", " [");
    let ctx = Ctx {
        svc,
        ep,
        request: &request,
        steps: &steps,
        keys,
    };
    for step in &saga.steps {
        w.open_with("", "{");
        w.line(format!("name: {},", ts_str(&step.name)));
        write_value_schema(w, fc, &step.call);
        write_call(w, fc, &ctx, ("call", &step.call), diags);
        if let Some(c) = &step.compensate {
            write_call(w, fc, &ctx, ("compensate", c), diags);
        }
        w.close_with("},");
    }
    w.close_with("],");
    write_errors(w, fc, (svc, ep), saga, diags);
    match &ep.success.ty {
        Some(t) => w.line(format!(
            "success: {},",
            schema_expr(fc, t, &Constraints::default())
        )),
        None => w.line("success: null,"),
    };
    w.line(format!("status: {},", ep.success.status));
    w.close_with("};");
    w.blank();
}

/// `value:` the schema of what the step answers, which the state stores in wire form (spec/platform.md
/// 18.1 item 13), or `null` for a call without a body.
fn write_value_schema(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, call: &SagaCall) {
    match endpoint_of(fc.tree, call).and_then(|e| e.success.ty.as_ref()) {
        Some(ty) => w.line(format!(
            "value: {},",
            schema_expr(fc, ty, &Constraints::default())
        )),
        None => w.line("value: null,"),
    };
}

/// The method name of an endpoint in the clients.
fn method_name(endpoint: &str) -> String {
    naming::member(naming::Lang::Ts, endpoint)
}

fn write_parameters(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, ep: &Endpoint) {
    let list: Vec<String> = ep
        .params
        .iter()
        .filter(|p| !p.stream)
        .map(|p| {
            format!(
                "{{ name: {}, schema: {} }},",
                ts_str(&p.name),
                schema_expr(fc, &p.ty, &p.constraints)
            )
        })
        .collect();
    if list.is_empty() {
        w.line("parameters: [],");
        return;
    }
    w.open_with("parameters:", " [");
    for l in list {
        w.line(l);
    }
    w.close_with("],");
}

fn write_errors(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    (svc, ep): (&Service, &Endpoint),
    saga: &Saga,
    diags: &mut Vec<GenDiagnostic>,
) {
    let Some(failed) = fc.tree.prelude_decl("SagaFailed") else {
        let mut d = GenDiagnostic::new(
            "E0801",
            format!("{}.{}: the prelude has no `SagaFailed`", svc.name, ep.name),
        );
        d.origin = Some(ep.origin.clone());
        diags.push(d);
        return;
    };
    let status = ep
        .errors
        .iter()
        .find(|e| e.decl == failed)
        .map_or(502, |e| e.status);
    let mut named: BTreeMap<String, String> = BTreeMap::new();
    let class = fc.value_ref(failed);
    named.insert("SagaFailed".to_string(), format!("{class}.sig"));
    let mut passes = Vec::new();
    for id in &saga.passes {
        let decl = fc.tree.ir.decl(*id);
        let class = fc.value_ref(*id);
        named.insert(decl.name.clone(), format!("{class}.sig"));
        passes.push(format!("{class}.sig"));
    }
    let list: Vec<String> = named
        .iter()
        .map(|(n, sig)| format!("{}: {sig}", prop_key(n)))
        .collect();
    w.line(format!("errors: {{ {} }},", list.join(", ")));
    w.line(format!("passes: [{}],", passes.join(", ")));
    w.line(format!("failedStatus: {status},"));
}

/// What printing the calls of one saga needs.
struct Ctx<'a> {
    svc: &'a Service,
    ep: &'a Endpoint,
    request: &'a str,
    steps: &'a str,
    keys: &'a BTreeMap<ServiceId, String>,
}

fn write_call(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    ctx: &Ctx<'_>,
    (member_name, call): (&str, &SagaCall),
    diags: &mut Vec<GenDiagnostic>,
) {
    let Some(callee) = endpoint_of(fc.tree, call) else {
        diags.push(GenDiagnostic::new(
            "E0801",
            format!(
                "{}: the saga calls an endpoint that does not exist",
                ctx.svc.name
            ),
        ));
        return;
    };
    let key = ctx.keys.get(&call.service).cloned().unwrap_or_default();
    let mut printer = EndpointPrinter::new(fc.tree.ir, "veldRules", EndpointScope::default());
    let args: Vec<String> = call
        .args
        .iter()
        .map(|a| {
            format!(
                "{}: {}",
                prop_key(&a.name),
                value_code(fc, &mut printer, (&a.value, ctx), diags)
            )
        })
        .collect();
    fc.import(&fc.tree.sagas_module(), "SagaCallInit", false);
    let service = clients_name(ctx.svc);
    w.open_with(format!("{member_name}:"), " {");
    w.line(format!("service: {},", ts_str(&key)));
    w.line(format!("endpoint: {},", ts_str(&callee.name)));
    // The arguments are built first, apart from the call: an argument that cannot be built fails
    // the step at once (spec/platform.md 18.1 item 13), it is never "no answer".
    w.open_with(
        format!("prepare: (p: {}, f: {}) =>", ctx.request, ctx.steps),
        " {",
    );
    if args.is_empty() {
        w.line("const args = {};");
    } else {
        w.line(format!("const args = {{ {} }};", args.join(", ")));
    }
    w.line(format!(
        "return (c: {service}, key: string, init: SagaCallInit) => c{}{}({{ ...args, idempotencyKey: key }}, init);",
        access(&key),
        access(&callee.name),
    ));
    w.close_with("},");
    w.close_with("},");
}

fn value_code(
    fc: &mut FileCtx<'_, '_>,
    printer: &mut EndpointPrinter<'_>,
    (value, ctx): (&SagaValue, &Ctx<'_>),
    diags: &mut Vec<GenDiagnostic>,
) -> String {
    match value {
        SagaValue::Expr(e) => expr_code(fc, printer, e, (ctx, diags)),
        SagaValue::Object { object } => {
            let fields: Vec<String> = object
                .iter()
                .map(|f| {
                    format!(
                        "{}: {}",
                        prop_key(&f.name),
                        value_code(fc, printer, (&f.value, ctx), diags)
                    )
                })
                .collect();
            format!("{{ {} }}", fields.join(", "))
        }
    }
}

/// A plain path is read as the application sees it; anything else is computed with the rule
/// helpers and turned back into the source form of its type. A `duration` has no source form in
/// the clients of this target, so an argument of that type is `E0801`.
fn expr_code(
    fc: &mut FileCtx<'_, '_>,
    printer: &mut EndpointPrinter<'_>,
    e: &Expr,
    (ctx, diags): (&Ctx<'_>, &mut Vec<GenDiagnostic>),
) -> String {
    if matches!(e.t, ExprType::Duration) {
        let mut d = GenDiagnostic::new(
            "E0801",
            format!(
                "{}.{}: generator `node` cannot represent an argument that is a duration in a saga",
                ctx.svc.name, ctx.ep.name
            ),
        );
        d.origin = Some(ctx.ep.origin.clone());
        diags.push(d);
        return "undefined".to_string();
    }
    if let Some(raw) = printer.raw_path(e) {
        return raw;
    }
    fc.rules_ns();
    let code = printer.print(e);
    match &e.t {
        ExprType::Type(ty) => to_source(fc, ty, &code),
        ExprType::Duration => code,
    }
}

fn write_resume(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, svc: &Service, plans: &[String]) {
    let name = naming::pascal(&svc.name);
    let sagas = fc.tree.sagas_module();
    fc.import(&sagas, "SagaPlan", false);
    fc.import(&sagas, "SagaResumeReport", false);
    fc.import(&sagas, "resumeSagas", true);
    fc.import(
        &service_module(fc.tree, svc),
        &format!("{name}Hooks"),
        false,
    );
    w.line(format!(
        "/** The plans of the sagas of `{}`, by the signature of their endpoint. */",
        svc.name
    ));
    w.open_with(
        format!(
            "export const {}SagaPlans: Readonly<Record<string, SagaPlan>> =",
            naming::camel(&svc.name)
        ),
        " {",
    );
    for p in plans {
        w.line(format!("[{p}.operation]: {p},"));
    }
    w.close_with("};");
    w.blank();
    w.line(format!(
        "/** Goes on with the sagas of `{}` that are `running` or `compensating` in the store: claims each and continues where its saved state ends (spec/platform.md section 18, item 6). Run it when the server starts and on an interval. */",
        svc.name
    ));
    w.open(format!(
        "export function resume{name}Sagas(hooks: {name}Hooks, options?: SagaOptions): Promise<SagaResumeReport>"
    ));
    w.line(format!(
        "return resumeSagas({}SagaPlans, hooks.sagas, options);",
        naming::camel(&svc.name)
    ));
    w.close();
}

/// The set of services a saga calls and what the tree has of them: used to name the clients.
pub(crate) fn client_keys(
    entries: &[veld_emit_typescript::runtime_config::ClientEntry],
) -> BTreeMap<ServiceId, String> {
    entries.iter().map(|e| (e.service, e.key.clone())).collect()
}
