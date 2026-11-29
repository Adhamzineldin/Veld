//! Sagas (`spec/platform.md` sections 17 and 18, `spec/targets/rust.md` section 20): for every
//! service with a saga endpoint the module `<service>_sagas.rs`, with the plan of each saga, the
//! calls of its steps through the generated clients, the host the orchestrator of
//! `src/veld/sagas.rs` runs on, and `resume_<service>_sagas`.
//!
//! A saga is experimental: a server gets one only with the target option `sagas = "experimental"`.

use std::collections::BTreeSet;

use serde::Deserialize;
use veld_codegen::{CodeWriter, FileSet, GenDiagnostic, GenRequest, Role};
use veld_ir::{
    Endpoint, Expr, ExprKind, ExprType, Ir, Root, Saga, SagaCall, SagaValue, Service, ServiceId,
    Type,
};

use crate::client::client_mod;
use crate::conditional::KEY_PARAM;
use crate::endpoints::request_name;
use crate::models::with_imports;
use crate::rules::{Scope, local_ident, saga_expr};
use crate::server::{service_mod, service_type};
use crate::tree::Tree;
use crate::types::{Ctx, rust_type};
use crate::util::{add_file, lit, method, module, snake, type_name};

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
pub fn svc_has_sagas(svc: &Service) -> bool {
    svc.endpoints.iter().any(is_saga)
}

/// Whether the service has an `@idempotent` endpoint that is not a saga: only that one uses the
/// `IdempotencyStore`.
#[must_use]
pub fn svc_has_store_endpoint(svc: &Service) -> bool {
    svc.endpoints
        .iter()
        .any(|ep| ep.idempotency.is_some() && !is_saga(ep))
}

/// The module of the sagas of a service.
#[must_use]
pub fn sagas_mod(svc: &Service) -> String {
    format!("{}_sagas", module(&svc.name))
}

/// The `resume_<service>_sagas` function and the host type of a service.
fn names(svc: &Service) -> (String, String) {
    (
        format!("resume_{}_sagas", snake(&svc.name).trim_start_matches("r#")),
        format!("{}Sagas", type_name(&svc.name)),
    )
}

fn sagas_of(svc: &Service) -> impl Iterator<Item = &Endpoint> {
    svc.endpoints.iter().filter(|ep| is_saga(ep))
}

/// Whether a server serves a saga.
#[must_use]
pub fn served(req: &GenRequest<'_>) -> bool {
    req.role == Role::Server
        && req.services.iter().any(|s| {
            let svc = req.ir.service(*s);
            crate::events::serves_http(svc) && svc_has_sagas(svc)
        })
}

const ALLOW: &str = "#[allow(clippy::all, unused_imports, unused_variables, unused_mut, unused_parens, unused_braces, unused_comparisons)]";

/// The services the sagas of `req.services` call, in service order, each once.
#[must_use]
pub fn callees(req: &GenRequest<'_>) -> Vec<ServiceId> {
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
/// consumed, the saga's own service and the services of its own package included. A client has no
/// saga to run.
#[must_use]
pub fn with_callees<'a>(req: &GenRequest<'a>) -> GenRequest<'a> {
    if req.role != Role::Server {
        return req.clone();
    }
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
/// `E0801` naming the option.
pub fn require_option(
    req: &GenRequest<'_>,
    option: Option<SagasMode>,
) -> Result<(), Vec<GenDiagnostic>> {
    if option.is_some() || req.role != Role::Server {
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

/// What a saga endpoint cannot have in the `rust` generator: tenancy is enforced on what a
/// handler returns, and a saga returns what a step answered.
///
/// # Errors
/// `E0801` at the first saga endpoint of a server that enforces tenancy.
pub fn refusals(req: &GenRequest<'_>, tenancy: bool) -> Result<(), Vec<GenDiagnostic>> {
    if !tenancy || req.role != Role::Server {
        return Ok(());
    }
    for sid in &req.services {
        let svc = req.ir.service(*sid);
        if let Some(ep) = sagas_of(svc).next() {
            let mut d = GenDiagnostic::new(
                "E0801",
                format!(
                    "{}.{}: a `saga` endpoint in a server that enforces tenancy is not supported by the `rust` generator: the answer of a saga is not checked for the caller's tenant",
                    svc.name, ep.name
                ),
            );
            d.origin = Some(ep.origin.clone());
            return Err(vec![d]);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// What the arguments read
// ---------------------------------------------------------------------------

/// The parameters and the facts (steps) an expression reads.
#[derive(Debug, Default)]
struct Roots {
    params: BTreeSet<String>,
    facts: BTreeSet<String>,
}

impl Roots {
    fn add(&mut self, expr: &Expr) {
        match &expr.e {
            ExprKind::Lit(_) | ExprKind::Now(_) => {}
            ExprKind::Path(p) | ExprKind::Has(p) => match &p.root {
                Root::Param(n) => {
                    self.params.insert(n.clone());
                }
                Root::Fact(n) => {
                    self.facts.insert(n.clone());
                }
                Root::SelfValue | Root::Principal | Root::Result | Root::Var(_) => {}
            },
            ExprKind::Not(x) | ExprKind::Neg(x) | ExprKind::Widen(x) | ExprKind::Old(x) => {
                self.add(x);
            }
            ExprKind::Bin(b) => {
                self.add(&b.l);
                self.add(&b.r);
            }
            ExprKind::Call(c) => c.args.iter().for_each(|a| self.add(a)),
            ExprKind::Quant(q) => {
                self.add(&q.list);
                self.add(&q.body);
            }
            ExprKind::List(items) => items.iter().for_each(|a| self.add(a)),
        }
    }
}

fn roots_of(call: &SagaCall) -> Roots {
    let mut roots = Roots::default();
    for a in &call.args {
        for e in a.value.exprs() {
            roots.add(e);
        }
    }
    roots
}

/// Whether the argument is read by more than a plain path to a value that is there (no optional
/// parameter, no optional step of the path): the rules runtime then prints it.
fn needs_rules(ep: &Endpoint, e: &Expr) -> bool {
    let ExprKind::Path(p) = &e.e else {
        return true;
    };
    let optional_root = match &p.root {
        Root::Param(n) => ep.params.iter().any(|x| &x.name == n && x.optional),
        Root::Fact(_) => false,
        Root::SelfValue | Root::Principal | Root::Result | Root::Var(_) => true,
    };
    optional_root || p.steps.iter().any(|s| s.optional)
}

/// Whether a saga of the served services needs the rules runtime to compute an argument.
#[must_use]
pub fn any_computed(req: &GenRequest<'_>) -> bool {
    req.role == Role::Server
        && req.services.iter().any(|s| {
            sagas_of(req.ir.service(*s)).any(|ep| {
                ep.saga.as_ref().is_some_and(|saga| {
                    saga.calls().any(|c| {
                        c.args
                            .iter()
                            .any(|a| a.value.exprs().iter().any(|e| needs_rules(ep, e)))
                    })
                })
            })
        })
}

// ---------------------------------------------------------------------------
// The module of a service
// ---------------------------------------------------------------------------

/// Emits `<pkg>/<service>_sagas.rs` for every served service with a saga. Returns them.
///
/// # Errors
/// `E0801` for an argument or a call that cannot be written.
pub fn emit(files: &mut FileSet, tree: &Tree<'_>) -> Result<Vec<ServiceId>, Vec<GenDiagnostic>> {
    let mut done = Vec::new();
    let mut problems = Vec::new();
    for sid in &tree.services {
        let svc = tree.ir.service(*sid);
        if !svc_has_sagas(svc) || !crate::events::serves_http(svc) {
            continue;
        }
        let here = format!(
            "{}::{}::{}",
            tree.root,
            tree.pkg_mod(svc.package),
            sagas_mod(svc)
        );
        let ctx = Ctx { tree, here: &here };
        let mut w = CodeWriter::with_unit("    ");
        service_file(&mut w, &ctx, svc, &mut problems);
        let path = format!(
            "{}/{}/{}.rs",
            tree.dir,
            tree.pkg_mod(svc.package),
            sagas_mod(svc)
        );
        add_file(files, &path, with_imports(&w.finish()))?;
        done.push(*sid);
    }
    if problems.is_empty() {
        Ok(done)
    } else {
        Err(problems)
    }
}

/// Where a call goes: the client of a consumed service.
struct Callee<'a> {
    svc: &'a Service,
    ep: &'a Endpoint,
    /// The index of the endpoint in the `ENDPOINTS` of its client.
    index: usize,
    /// The tree of the client, for the paths of its types.
    tree: Tree<'a>,
    /// The path of the module of the client.
    module: String,
}

fn callee<'a>(ir: &'a Ir, call: &SagaCall) -> Option<Callee<'a>> {
    let svc = ir.service(call.service);
    let index = svc.endpoints.iter().position(|e| e.name == call.endpoint)?;
    let tree = Tree::new(
        ir,
        &format!("crate::clients::{}", module(&svc.name)),
        "src/clients/x",
        vec![call.service],
        false,
    );
    let module = format!(
        "{}::{}::{}",
        tree.root,
        tree.pkg_mod(svc.package),
        client_mod(svc)
    );
    Some(Callee {
        svc,
        ep: &svc.endpoints[index],
        index,
        tree,
        module,
    })
}

fn clients_type(tree: &Tree<'_>) -> String {
    tree.runtime.as_ref().map_or_else(
        || "crate::runtime_config::Clients".to_string(),
        |r| format!("crate::runtime_config::{}", r.clients_type()),
    )
}

fn service_file(
    w: &mut CodeWriter,
    ctx: &Ctx<'_, '_>,
    svc: &Service,
    problems: &mut Vec<GenDiagnostic>,
) {
    let name = service_type(svc);
    let (resume, host) = names(svc);
    let server = service_mod(svc);
    w.line(format!(
        "//! The sagas of the `{}` service: the plan of each, the calls of their steps through the clients",
        svc.name
    ));
    w.line("//! of the services they call, and the host the orchestrator runs on.");
    w.blank();
    let requests: Vec<String> = sagas_of(svc).map(request_name).collect();
    w.line(format!(
        "use super::{server}::{{ENDPOINTS, {name}Hooks, {}}};",
        requests.join(", ")
    ))
    .blank();
    let sagas: Vec<(usize, &Endpoint)> = sagas_of(svc).enumerate().collect();
    write_plans(w, ctx.tree.ir, svc, &sagas);
    for (si, ep) in &sagas {
        write_calls(w, ctx, (svc, ep), *si, problems);
    }
    write_host(w, ctx, svc, &host, &sagas);
    write_resume(w, svc, &host, &resume, &name);
}

fn endpoint_index(svc: &Service, ep: &Endpoint) -> usize {
    svc.endpoints
        .iter()
        .position(|e| e.name == ep.name)
        .unwrap_or(0)
}

fn write_plans(w: &mut CodeWriter, ir: &Ir, svc: &Service, sagas: &[(usize, &Endpoint)]) {
    w.line(format!(
        "/// The sagas of `{}`: for each, its endpoint, its `timeout`, its steps and the errors it passes through.",
        svc.name
    ));
    w.open_with(
        "pub static SAGAS: veld::sagas::SagaSet =",
        " veld::sagas::SagaSet {",
    );
    w.line("endpoints: &ENDPOINTS,");
    w.open_with("plans:", " &[");
    for (_, ep) in sagas {
        let Some(saga) = &ep.saga else { continue };
        w.open("veld::sagas::SagaPlan");
        w.line(format!("endpoint: {},", endpoint_index(svc, ep)));
        w.line(format!("timeout_ms: {},", saga.timeout_ms));
        w.open_with("steps:", " &[");
        for step in &saga.steps {
            w.line(format!(
                "veld::sagas::SagaStepPlan {{ name: {}, undo: {} }},",
                lit(&step.name),
                step.compensate.is_some()
            ));
        }
        w.close_with("],");
        let passes: Vec<String> = saga
            .passes
            .iter()
            .map(|id| lit(&ir.decl(*id).sig))
            .collect();
        w.line(format!("passes: &[{}],", passes.join(", ")));
        w.close_with("},");
    }
    w.close_with("],");
    w.close_with("};");
    w.blank();
}

fn write_calls(
    w: &mut CodeWriter,
    ctx: &Ctx<'_, '_>,
    (svc, ep): (&Service, &Endpoint),
    si: usize,
    problems: &mut Vec<GenDiagnostic>,
) {
    let Some(saga) = &ep.saga else { return };
    for (i, step) in saga.steps.iter().enumerate() {
        let one = One {
            svc,
            ep,
            saga,
            saga_index: si,
            step: i,
        };
        write_one(w, ctx, &one, false, &step.call, problems);
        if let Some(c) = &step.compensate {
            write_one(w, ctx, &one, true, c, problems);
        }
    }
}

/// The saga and the step a call belongs to.
struct One<'a> {
    svc: &'a Service,
    ep: &'a Endpoint,
    saga: &'a Saga,
    saga_index: usize,
    step: usize,
}

fn call_name(si: usize, step: usize, undo: bool) -> String {
    format!("saga{si}_step{step}_{}", if undo { "undo" } else { "call" })
}

fn problem(one: &One<'_>, what: &str) -> GenDiagnostic {
    let mut d = GenDiagnostic::new("E0801", format!("{}.{}: {what}", one.svc.name, one.ep.name));
    d.origin = Some(one.ep.origin.clone());
    d
}

/// The code of one argument: an expression of `Result`-free `serde_json::Value` (the `?` is in it).
fn value_code(
    ctx: &Ctx<'_, '_>,
    scope: &Scope,
    value: &SagaValue,
    target: &Type,
) -> Result<String, String> {
    match value {
        SagaValue::Expr(e) if matches!(e.t, ExprType::Duration) => {
            // A `duration` has no value in a request of this target (`spec/platform.md` 18.1 item 13).
            Err(
                "an argument that is a duration is not supported by the `rust` generator"
                    .to_string(),
            )
        }
        SagaValue::Expr(e) => saga_expr(ctx, scope.clone(), e, target),
        SagaValue::Object { object } => {
            let Type::Decl(id) = target else {
                return Err("an object value for a type that is not a model".to_string());
            };
            let decl = ctx.tree.ir.decl(*id);
            let mut items = Vec::new();
            for f in object {
                let field = decl
                    .fields()
                    .iter()
                    .find(|x| x.name == f.name)
                    .ok_or_else(|| format!("`{}` has no field `{}`", decl.name, f.name))?;
                let code = value_code(ctx, scope, &f.value, &field.ty)?;
                items.push(format!("({}, {code})", lit(&f.wire)));
            }
            Ok(format!("veld::sagas::object([{}])", items.join(", ")))
        }
    }
}

fn write_one(
    w: &mut CodeWriter,
    ctx: &Ctx<'_, '_>,
    one: &One<'_>,
    undo: bool,
    call: &SagaCall,
    problems: &mut Vec<GenDiagnostic>,
) {
    let ir = ctx.tree.ir;
    let step = &one.saga.steps[one.step];
    let Some(target) = callee(ir, call) else {
        problems.push(problem(
            one,
            "the saga calls an endpoint that does not exist",
        ));
        return;
    };
    let roots = roots_of(call);
    let scope = Scope {
        params: one
            .ep
            .params
            .iter()
            .filter(|p| !p.stream && roots.params.contains(&p.name))
            .map(|p| (p.name.clone(), p.optional))
            .collect(),
        facts: roots.facts.iter().map(|n| (n.clone(), false)).collect(),
        locals: true,
        ..Scope::default()
    };
    // The statements that bring the parameters and the earlier steps into scope.
    let mut lets: Vec<String> = Vec::new();
    if !roots.params.is_empty() {
        lets.push(format!(
            "let saga_p: {} = veld::sagas::params(&ENDPOINTS[{}], saga_state)?;",
            request_name(one.ep),
            endpoint_index(one.svc, one.ep)
        ));
        for p in one
            .ep
            .params
            .iter()
            .filter(|p| roots.params.contains(&p.name))
        {
            lets.push(format!(
                "let {} = &saga_p.{};",
                local_ident(&p.name),
                snake(&p.name)
            ));
        }
    }
    for name in &roots.facts {
        match fact_lets(ctx, one, name) {
            Ok(mut more) => lets.append(&mut more),
            Err(why) => {
                problems.push(problem(one, &why));
                return;
            }
        }
    }
    let mut args = Vec::new();
    for a in &call.args {
        let Some(param) = target.ep.params.iter().find(|p| p.name == a.name) else {
            problems.push(problem(
                one,
                &format!(
                    "the call `{}.{}` has no parameter `{}`",
                    target.svc.name, target.ep.name, a.name
                ),
            ));
            return;
        };
        match value_code(ctx, &scope, &a.value, &param.ty) {
            Ok(code) => args.push(format!(
                "saga_args.insert({}.to_string(), {code});",
                lit(&a.name)
            )),
            Err(why) => {
                problems.push(problem(
                    one,
                    &format!("step `{}`, argument `{}`: {why}", step.name, a.name),
                ));
                return;
            }
        }
    }
    let uses_rules = args.iter().any(|a| a.contains("vr::"));
    let request = format!("{}::{}", target.module, request_name(target.ep));
    let invoke = format!(
        "saga_clients.{}.{}(saga_request).await",
        snake(&target.svc.name),
        method(&target.ep.name)
    );
    let result = if target.ep.success.ty.is_some() {
        format!(
            "veld::sagas::outcome({}::ENDPOINTS[{}].success, {invoke})",
            target.module, target.index
        )
    } else {
        format!("veld::sagas::outcome_unit({invoke})")
    };
    let name = call_name(one.saga_index, one.step, undo);
    w.line(format!(
        "/// The request of the {} of step `{}` of `{}`: its arguments are built before anything is sent, and a",
        if undo { "compensation" } else { "call" },
        step.name,
        one.ep.name,
    ));
    w.line(
        "/// call whose arguments cannot be built is never made (`spec/platform.md` 18.1 item 13).",
    );
    w.line(ALLOW);
    w.open(format!(
        "fn {name}_build(saga_state: &veld::sagas::SagaState, saga_key: &str) -> Result<{request}, veld::Error>"
    ));
    if uses_rules {
        w.line("use veld::rules as vr;");
    }
    if lets.is_empty() {
        w.line("let _ = saga_state;");
    }
    for l in lets {
        w.line(l);
    }
    w.line("let mut saga_args = serde_json::Map::new();");
    for a in args {
        w.line(a);
    }
    w.line(format!(
        "saga_args.insert({}.to_string(), serde_json::Value::String(saga_key.to_string()));",
        lit(KEY_PARAM)
    ));
    w.line("veld::sagas::request(saga_args)");
    w.close().blank();
    w.line(format!(
        "/// The {} of step `{}` of `{}`: `{}.{}`.",
        if undo { "compensation" } else { "call" },
        step.name,
        one.ep.name,
        target.svc.name,
        target.ep.name
    ));
    w.line(ALLOW);
    w.open(format!(
        "async fn {name}<T: veld::client::Transport>(saga_clients: &{}<T>, saga_state: &veld::sagas::SagaState, saga_key: &str) -> Result<serde_json::Value, veld::Error>",
        clients_type(ctx.tree)
    ));
    w.line(format!(
        "let saga_request = {name}_build(saga_state, saga_key)?;"
    ));
    w.line(result);
    w.close().blank();
}

/// `let hold_owned: Hold = veld::sagas::fact(..)?; let hold = &owned;` for the step `name`.
fn fact_lets(ctx: &Ctx<'_, '_>, one: &One<'_>, name: &str) -> Result<Vec<String>, String> {
    let step = one
        .saga
        .steps
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| format!("an argument reads `{name}`, which is no step"))?;
    let target = callee(ctx.tree.ir, &step.call)
        .ok_or_else(|| format!("the step `{name}` calls an endpoint that does not exist"))?;
    let ty = target
        .ep
        .success
        .ty
        .as_ref()
        .ok_or_else(|| format!("the step `{name}` has no value to read"))?;
    let at = Ctx {
        tree: &target.tree,
        here: ctx.here,
    };
    let local = local_ident(name);
    let owned = format!("owned_{}", crate::util::bare(&local));
    Ok(vec![
        format!(
            "let {owned}: {} = veld::sagas::fact({}::ENDPOINTS[{}].success, saga_state, {})?;",
            rust_type(&at, ty, false),
            target.module,
            target.index,
            lit(name)
        ),
        format!("let {local} = &{owned};"),
    ])
}

fn write_host(
    w: &mut CodeWriter,
    ctx: &Ctx<'_, '_>,
    svc: &Service,
    host: &str,
    sagas: &[(usize, &Endpoint)],
) {
    let name = service_type(svc);
    let _ = ctx;
    w.line(format!(
        "/// What the orchestrator of the sagas of `{}` runs on: the hooks of the application.",
        svc.name
    ));
    w.line(format!("pub struct {host}<'h, H>(pub &'h H);"))
        .blank();
    w.open(format!(
        "impl<H: {name}Hooks> veld::sagas::SagaHost for {host}<'_, H>"
    ));
    w.line("type Store = H::SagaStore;").blank();
    w.open("fn store(&self) -> &H::SagaStore");
    w.line("self.0.saga_store()");
    w.close().blank();
    w.open("fn time(&self) -> &dyn veld::sagas::SagaTime");
    w.line("self.0.saga_time()");
    w.close().blank();
    w.open("fn build(&self, plan: usize, step: usize, undo: bool, state: &veld::sagas::SagaState, key: &str) -> Result<(), veld::Error>");
    w.open("match (plan, step, undo)");
    for (si, ep) in sagas {
        let Some(saga) = &ep.saga else { continue };
        for (i, step) in saga.steps.iter().enumerate() {
            w.line(format!(
                "({si}, {i}, false) => {}_build(state, key).map(|_request| ()),",
                call_name(*si, i, false)
            ));
            if step.compensate.is_some() {
                w.line(format!(
                    "({si}, {i}, true) => {}_build(state, key).map(|_request| ()),",
                    call_name(*si, i, true)
                ));
            }
        }
    }
    w.line("_ => Err(veld::Error::other(\"not a step of a saga\")),");
    w.close();
    w.close().blank();
    w.open("fn call<'a>(&'a self, plan: usize, step: usize, undo: bool, state: &'a veld::sagas::SagaState, key: &'a str) -> impl std::future::Future<Output = Result<serde_json::Value, veld::Error>> + Send + 'a");
    w.line("let clients = self.0.saga_clients();");
    w.open("async move");
    w.open("match (plan, step, undo)");
    for (si, ep) in sagas {
        let Some(saga) = &ep.saga else { continue };
        for (i, step) in saga.steps.iter().enumerate() {
            w.line(format!(
                "({si}, {i}, false) => {}(clients, state, key).await,",
                call_name(*si, i, false)
            ));
            if step.compensate.is_some() {
                w.line(format!(
                    "({si}, {i}, true) => {}(clients, state, key).await,",
                    call_name(*si, i, true)
                ));
            }
        }
    }
    w.open("_ =>");
    w.line("let _ = (state, key);");
    w.line("Err(veld::Error::other(\"not a step of a saga\"))");
    w.close();
    w.close().close();
    w.close().blank();
    w.open("fn stuck<'a>(&'a self, state: &'a veld::sagas::SagaState) -> impl std::future::Future<Output = ()> + Send + 'a");
    w.line("self.0.on_saga_stuck(state)");
    w.close();
    w.close().blank();
}

fn write_resume(w: &mut CodeWriter, svc: &Service, host: &str, resume: &str, name: &str) {
    w.line(format!(
        "/// Goes on with the sagas of `{}` that are `running` or `compensating` in the store: claims each",
        svc.name
    ));
    w.line("/// and continues where its saved state ends (`spec/platform.md` section 18, item 6). Run it when the");
    w.line("/// server starts and on an interval.");
    w.line("///");
    w.line("/// # Errors");
    w.line("/// When the store fails.");
    w.open(format!(
        "pub async fn {resume}<H: {name}Hooks>(hooks: &H, options: &veld::sagas::ResumeOptions) -> Result<veld::sagas::ResumeReport, veld::Error>"
    ));
    w.line(format!(
        "veld::sagas::resume(&{host}(hooks), &SAGAS, options).await"
    ));
    w.close();
}
