//! The `rust` generator (server and client): serde models, typed errors, a framework-agnostic
//! server core with an axum adapter, and a client generic over its HTTP transport.
//!
//! See `spec/targets/rust.md`.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod block;
pub mod brokers;
pub mod client;
pub mod conditional;
pub mod config;
pub mod endpoints;
pub mod events;
pub mod flags;
pub mod guards;
mod handlers;
pub mod messages;
pub mod models;
pub mod outbox;
pub mod package;
pub mod platform;
pub mod policies;
pub mod retention;
pub mod rules;
pub mod runtime;
pub mod sagas;
pub mod server;
pub mod testing;
pub mod timed;
pub mod tree;
pub mod types;
pub mod util;
pub mod warn;

use std::collections::BTreeMap;

use serde::Deserialize;
use veld_codegen::handlers::Handlers;
use veld_codegen::{
    Capabilities, FileSet, FrameworkInfo, GenDiagnostic, GenRequest, Generator, LanguageInfo,
    Profile, Role, check_capabilities, naming, runtime_config::RuntimeModel,
};
use veld_ir::{Feature, ServiceId};

use crate::client::Transports;
use crate::runtime::Features;
use crate::tree::Tree;

/// The server framework of a target that names none.
pub const DEFAULT_SERVER_FRAMEWORK: &str = "axum";
/// The client transport of a target that names none.
pub const DEFAULT_CLIENT_FRAMEWORK: &str = "reqwest";

/// Options of the `rust` generator.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Options {
    /// The name of the generated crate. Default: `<package of the first service>-<role>`.
    pub crate_name: Option<String>,
    /// The HTTP transport of the clients inside a server (`consumes`): `reqwest` (default),
    /// `ureq` or `none` (bring your own `veld::client::Transport`).
    pub transport: Option<String>,
    /// `false` skips run-time request validation by default (the types are unchanged).
    pub validate: Option<bool>,
    /// `true` adds the test handler (`spec/rules.md` section 12.4) next to every service that has
    /// endpoint rules: a second entry point, in a file of its own, for `veld test --live`. Server
    /// role only. Never mount it in production.
    pub testing: Option<bool>,
    /// The broker adapters of events phase E2 (`spec/events.md` section 10.7): `"kafka"`,
    /// `"rabbitmq"` or a list of both. Server role only; a target none of whose services
    /// publishes or subscribes cannot have it.
    pub messaging: Option<brokers::Messaging>,
    /// `true` adds a `capture` of the request to the event of `on_rule_violation`: the parameters,
    /// the facts, the caller and the clock, without the values of `@pii` and `@secret` fields
    /// (`spec/rules.md` section 17.3). **A capture contains whatever the caller sent.** Server role
    /// only (a client has none); the hooks can turn it off per server. Default: `false`.
    pub capture_violations: Option<bool>,
    /// `"experimental"` lets a server have a `saga` endpoint (`spec/platform.md` section 17): the
    /// orchestrator, the store and `resume_<service>_sagas`. Without it a contract with a saga is
    /// `E0801` for the server; a client needs no option. Any other value is `E0802`.
    pub sagas: Option<sagas::SagasMode>,
}

/// The Rust generator (roles `server` and `client`).
#[derive(Debug, Default, Clone, Copy)]
pub struct Rust;

fn server_frameworks() -> Vec<FrameworkInfo> {
    vec![FrameworkInfo {
        id: "axum".into(),
        versions: vec!["0.8".into()],
        min_language: None,
    }]
}

fn client_frameworks() -> Vec<FrameworkInfo> {
    vec![
        FrameworkInfo {
            id: "reqwest".into(),
            versions: vec!["0.13".into()],
            min_language: None,
        },
        FrameworkInfo {
            id: "ureq".into(),
            versions: vec!["2".into()],
            min_language: None,
        },
    ]
}

/// What the generator supports: everything. A server generates events (phase E1); a client
/// supports the feature by generating nothing for it (`spec/events.md` section 14).
fn all_capabilities() -> Capabilities {
    Capabilities::all_except(&[])
        .with(Feature::RulesRollout)
        .with(Feature::RulesVersion)
        .with(Feature::Idempotency)
        .with(Feature::RulesDerived)
        .with(Feature::EventsDelivery)
        .with(Feature::RulesTimed)
        .with(Feature::RulesFlags)
        .with(Feature::Timeouts)
        .with(Feature::Slo)
        .with(Feature::EventsOutbox)
        .with(Feature::Visibility)
        .with(Feature::Tenancy)
        .with(Feature::Audit)
        .with(Feature::Limits)
        .with(Feature::Messages)
        .with(Feature::Retention)
        .with(Feature::Sagas)
}

fn precheck(req: &GenRequest<'_>, caps: &Capabilities) -> Result<(), Vec<GenDiagnostic>> {
    if req.services.is_empty() {
        return Err(vec![GenDiagnostic::new(
            "E0803",
            "no services selected for generation",
        )]);
    }
    if let Some(bad) = req
        .services
        .iter()
        .chain(&req.consumes)
        .find(|s| s.index() >= req.ir.services.len())
    {
        return Err(vec![GenDiagnostic::new(
            "E0803",
            format!("unknown service id {}", bad.0),
        )]);
    }
    let diags = check_capabilities(req.ir, req, caps);
    if diags.is_empty() { Ok(()) } else { Err(diags) }
}

fn crate_name(req: &GenRequest<'_>, opts: &Options) -> Result<String, Vec<GenDiagnostic>> {
    if let Some(n) = &opts.crate_name {
        let ok = !n.is_empty()
            && n.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && n.starts_with(|c: char| c.is_ascii_alphabetic());
        return if ok {
            Ok(n.clone())
        } else {
            Err(vec![GenDiagnostic::new(
                "E0802",
                format!("invalid options for generator `rust`: `{n}` is not a valid crate name"),
            )])
        };
    }
    let home = req.ir.package(req.ir.service(req.services[0]).package);
    let pkg = naming::kebab(home.name.trim_start_matches('@').replace('/', "-").as_str());
    Ok(format!(
        "{}-{}",
        if pkg.is_empty() { "veld" } else { pkg.as_str() },
        req.role.name()
    ))
}

fn transports(
    req: &GenRequest<'_>,
    opts: &Options,
    profile: &Profile,
) -> Result<Transports, Vec<GenDiagnostic>> {
    if req.role == Role::Client {
        return Ok(
            match profile.framework().unwrap_or(DEFAULT_CLIENT_FRAMEWORK) {
                "ureq" => Transports {
                    reqwest: false,
                    ureq: true,
                },
                _ => Transports {
                    reqwest: true,
                    ureq: false,
                },
            },
        );
    }
    if req.consumes.is_empty() {
        return Ok(Transports::default());
    }
    match opts.transport.as_deref().unwrap_or("reqwest") {
        "reqwest" => Ok(Transports {
            reqwest: true,
            ureq: false,
        }),
        "ureq" => Ok(Transports {
            reqwest: false,
            ureq: true,
        }),
        "none" => Ok(Transports::default()),
        other => Err(vec![GenDiagnostic::new(
            "E0802",
            format!(
                "invalid options for generator `rust`: unknown transport `{other}`; expected one of: reqwest, ureq, none"
            ),
        )]),
    }
}

impl Generator for Rust {
    type Options = Options;

    fn id(&self) -> &'static str {
        "rust"
    }

    fn roles(&self) -> &'static [Role] {
        &[Role::Server, Role::Client]
    }

    fn frameworks(&self, role: Role) -> Vec<FrameworkInfo> {
        if role == Role::Server {
            server_frameworks()
        } else if role == Role::Client {
            client_frameworks()
        } else {
            Vec::new()
        }
    }

    fn language(&self) -> Option<LanguageInfo> {
        None
    }

    fn capabilities(&self, _role: Role) -> Capabilities {
        // Everything: invariants, endpoint rules, state machines, policies and events are
        // generated (`spec/targets/rust.md` sections 10 and 13). The limits that depend on the
        // framework or the endpoint are reported as `E0801` by `generate`: the blocking `ureq`
        // transport cannot open WebSockets, and an endpoint rule on a `ws` endpoint is not
        // supported.
        all_capabilities()
    }

    fn warnings(&self, req: &GenRequest<'_>, opts: &Options) -> Vec<GenDiagnostic> {
        warn::validation_off(req, opts.validate)
    }

    fn handlers(&self, req: &GenRequest<'_>, opts: &Options) -> Option<Handlers> {
        if req.role != Role::Server {
            return None;
        }
        Some(handlers::of(&main_tree(req), &crate_name(req, opts).ok()?))
    }

    fn generate(
        &self,
        req: &GenRequest<'_>,
        opts: &Options,
        profile: &Profile,
    ) -> Result<FileSet, Vec<GenDiagnostic>> {
        if req.role != Role::Server && req.role != Role::Client {
            return Err(vec![GenDiagnostic::new(
                "E0803",
                "generator `rust` supports the `server` and `client` roles only",
            )]);
        }
        // A saga is experimental: the capability is declared, and the option is the opt-in. The
        // clients of the services a saga calls are generated like those of `consumes`.
        sagas::require_option(req, opts.sagas)?;
        let extended = sagas::with_callees(req);
        let req = &extended;
        precheck(req, &self.capabilities(req.role))?;
        let model = RuntimeModel::for_request(req, profile).map_err(|d| vec![d])?;
        let runtime = model.as_ref().map(config::RuntimeCfg::of);
        let name = crate_name(req, opts)?;
        let tr = transports(req, opts, profile)?;
        let mut used = req.services.clone();
        used.extend(req.consumes.iter().copied());
        let used_features = req.ir.http_features_used(&used);
        let streaming = used_features.contains(&Feature::StreamingSse)
            || used_features.contains(&Feature::StreamingWs);
        let server = req.role == Role::Server;
        // The clients are the services of a client target, or the consumed services of a server.
        let client_services = if server { &req.consumes } else { &req.services };
        let client_ws = req
            .ir
            .features_used(client_services)
            .contains(&Feature::StreamingWs);
        if client_ws && tr.ureq {
            return Err(util::unsupported(
                "generator `rust` cannot open WebSockets on the `ureq` transport (it is blocking and has no WebSocket client); use the `reqwest` framework, or serve this contract from another generator",
            ));
        }
        refuse_ws_blocks(req)?;
        platform::refusals(req)?;
        if server {
            outbox::refusals(req.ir, &req.services)?;
        }
        conditional::check(req.ir, &used)?;
        if opts.testing == Some(true) && req.role != Role::Server {
            return Err(vec![GenDiagnostic::new(
                "E0802",
                "invalid options for generator `rust`: `testing` is an option of the server role",
            )]);
        }
        let testing = opts.testing == Some(true);
        let chosen = brokers::choose(opts.messaging.as_ref(), req.role, &main_tree(req))?;
        let idempotency = server && conditional::any_idempotent(req.ir, &served_http(req));
        // A policy is generated, in either role, for an `allow` of a generated service: its
        // functions use the rules runtime.
        let policies = used.iter().any(|s| {
            req.ir
                .service(*s)
                .endpoints
                .iter()
                .any(|e| !e.rules.allows.is_empty())
        });
        let guards = server
            && req.services.iter().any(|s| {
                let svc = req.ir.service(*s);
                guards::svc_has_guards(svc) || svc.endpoints.iter().any(conditional::has_guard)
            });
        // A flagged invariant of an event: the publisher and the consumer take a provider.
        let event_flags = server && flags::events_flagged(&main_tree(req));
        let flags = used_features.contains(&Feature::RulesFlags)
            || event_flags
            || req
                .ir
                .http_features_used(&req.consumes)
                .contains(&Feature::RulesFlags);
        let timeouts = used_features.contains(&Feature::Timeouts)
            || req
                .ir
                .http_features_used(&req.consumes)
                .contains(&Feature::Timeouts);
        let slo = server
            && served_http(req)
                .iter()
                .any(|s| req.ir.service(*s).endpoints.iter().any(|e| e.slo.is_some()));
        let timed = server
            && served_http(req).iter().any(|s| {
                req.ir
                    .service(*s)
                    .endpoints
                    .iter()
                    .any(|e| e.rules.transition.as_ref().is_some_and(|t| t.is_timed()))
            });
        let flags_http = server && !served_flag_services(req, flags).is_empty();
        let flags_server = flags_http || (server && event_flags);
        let p1 = platform::uses(req);
        sagas::refusals(req, p1.tenancy)?;
        let sagas = sagas::served(req);
        // The test handler of a service that is only idempotent, or whose only rules are flagged
        // invariants, runs the steps of the pipeline too: it needs the endpoint rules runtime. So
        // does a server of a platform feature of P1: its clock reading (`rules::clock_ms`) is there.
        let endpoint_rules = server
            && (block::served_has_blocks(req.ir, &req.services)
                || p1.server()
                || (testing && (idempotency || flags_http)));
        let etag = server && conditional::any_version(req.ir, &served_http(req));
        let version = etag
            || conditional::any_guard(req.ir, if server { &req.consumes } else { &req.services });
        // A declaration that no endpoint reaches is emitted too, and it calls `vr::audit` for its
        // audited rules: the rollout regions are kept for every audited rule the crate has.
        let rollout = used_features.contains(&Feature::RulesRollout) || crate_has_audited(req);
        // A runtime config with `rules.output` needs the rules runtime to carry the mode.
        let derived = crate_has_derived(req);
        let rules = crate_has_rules(req)
            || sagas::any_computed(req)
            || derived
            || p1.server()
            || flags
            || endpoint_rules
            || policies
            || rollout
            || runtime.as_ref().is_some_and(|r| r.output);
        // A server whose services only publish or subscribe has no HTTP surface at all: no server
        // core, no adapter, no framework dependency.
        let serving = server
            && req
                .services
                .iter()
                .any(|s| events::serves_http(req.ir.service(*s)));
        // The capture of a violation exists where there is an event of `on_rule_violation`: a served
        // service with rules. It keeps what the audit log keeps, so it brings the audit machinery
        // and the marks of the schemas with it.
        let capture = server && serving && rules && opts.capture_violations == Some(true);
        let p1 = if capture { p1.with_capture(req) } else { p1 };
        // A member with catalogs: the runtime has the language rule and the keys; the server writes
        // its answers in the language of the request.
        let served_catalogs = messages::uses(&main_tree(req));
        // A server's clients of the services it consumes have the catalogs of those services, as a
        // client target of them would: the runtime has the language rule and the keys for them too.
        let catalogs = served_catalogs || consumed_have_catalogs(req);
        let f = Features {
            events: main_tree(req).uses_events(),
            version,
            etag,
            idempotency,
            conditional: etag || idempotency,
            rules,
            // The clock of the capture is the one of the endpoint rules.
            endpoint_rules: endpoint_rules || capture,
            guards,
            timed,
            slo,
            timeouts,
            flags,
            event_flags,
            outbox: server && outbox::served_emits(req.ir, &served_http(req)),
            flags_server,
            policies,
            rollout,
            server: serving,
            client: !server || !req.consumes.is_empty(),
            sse: streaming,
            ws_server: serving
                && req
                    .ir
                    .features_used(&req.services)
                    .contains(&Feature::StreamingWs),
            ws_client: client_ws,
            axum: serving && profile.framework().unwrap_or(DEFAULT_SERVER_FRAMEWORK) == "axum",
            reqwest: tr.reqwest,
            ureq: tr.ureq,
            config: model.is_some(),
            derived,
            test_events: server
                && testing
                && req
                    .services
                    .iter()
                    .any(|s| !req.ir.service(*s).subscriptions.is_empty()),
            kafka: chosen.contains(&brokers::Broker::Kafka),
            rabbitmq: chosen.contains(&brokers::Broker::RabbitMq),
            visibility: serving && p1.visibility,
            tenancy: serving && p1.tenancy,
            tenant_fields: p1.tenant_fields,
            tenant_events: p1.tenant_events,
            audit_log: serving && (p1.audit || capture),
            capture,
            messages: catalogs,
            messages_server: served_catalogs && serving,
            retention: server && !req.ir.retention_plan(&req.services).is_empty(),
            sagas,
            limits: serving && p1.limits,
            limits_client: p1.limits_client,
            pii: p1.pii,
        };
        let mut files = FileSet::new();
        runtime::emit(&mut files, &f)?;
        package::emit_cargo(&mut files, &name, &f)?;
        let runtime_type = model.as_ref().map(RuntimeModel::type_name);
        package::emit_readme(&mut files, &name, req.role, &f, runtime_type.as_deref())?;
        let validate = opts.validate != Some(false);
        let main = main_tree(req)
            .with_validate(validate)
            .with_rules(rules)
            .with_rollout(rollout)
            .with_derived(derived)
            .with_idempotency(idempotency)
            .with_timed(timed)
            .with_timeouts(timeouts)
            .with_slo(slo)
            .with_flags(flags)
            .with_messages(catalogs)
            .with_p1(p1_of(p1, serving))
            .with_runtime(runtime);
        if let Some(model) = &model {
            config::emit(&mut files, model, req.ir, req.role, tr)?;
        }
        models::emit(&mut files, &main)?;
        policies::emit(&mut files, &main)?;
        if !files.contains("src/prelude.rs") {
            util::add_file(&mut files, "src/prelude.rs", format!("{}\n", util::HEADER))?;
        }
        let mut mods: BTreeMap<ServiceId, Vec<String>> = BTreeMap::new();
        for sid in &req.services {
            let svc = req.ir.service(*sid);
            let m = if !server {
                client::client_mod(svc)
            } else if events::serves_http(svc) {
                server::service_mod(svc)
            } else {
                continue;
            };
            mods.entry(*sid).or_default().push(m);
        }
        messages::emit(&mut files, &main, server, &mut mods)?;
        if server {
            retention::emit(&mut files, &main, profile)?;
        }
        if server {
            server::emit(&mut files, &main)?;
            for sid in events::emit(&mut files, &main)? {
                mods.entry(sid)
                    .or_default()
                    .push(events::events_mod(req.ir.service(sid)));
            }
            for sid in sagas::emit(&mut files, &main)? {
                mods.entry(sid)
                    .or_default()
                    .push(sagas::sagas_mod(req.ir.service(sid)));
            }
            for sid in testing::emit(&mut files, &main, opts.testing == Some(true))? {
                mods.entry(sid)
                    .or_default()
                    .push(testing::test_mod(req.ir.service(sid)));
            }
        } else {
            client::emit(&mut files, &main, tr)?;
        }
        let packages = package::emit_modules(&mut files, &main, &mods)?;
        let has_clients = emit_consumed(
            &mut files,
            req,
            tr,
            (validate, rules, derived, timeouts),
            (slo, p1_of(p1, serving), catalogs),
        )?;
        package::emit_lib(&mut files, &packages, has_clients, &f, req.role)?;
        Ok(files)
    }
}

/// What the trees of the crate are generated with: a crate without an HTTP surface serves
/// nothing, so it has no server features.
fn p1_of(p1: platform::Flags, serving: bool) -> platform::Flags {
    if serving {
        p1
    } else {
        platform::Flags {
            visibility: false,
            tenancy: false,
            audit: false,
            limits: false,
            pii: false,
            capture: false,
            ..p1
        }
    }
}

/// The served services whose endpoints can reach a flag: their hooks name a provider.
fn served_flag_services(req: &GenRequest<'_>, flags: bool) -> Vec<ServiceId> {
    let tree = main_tree(req).with_flags(flags);
    served_http(req)
        .into_iter()
        .filter(|s| flags::svc_reads_flags(&tree, req.ir.service(*s)))
        .collect()
}

/// The services of a server that have an HTTP surface.
fn served_http(req: &GenRequest<'_>) -> Vec<ServiceId> {
    req.services
        .iter()
        .copied()
        .filter(|s| events::serves_http(req.ir.service(*s)))
        .collect()
}

/// `E0801` for an endpoint block on a `ws` endpoint that a server serves: a conversation has no
/// single result and no request/response pair to apply steps 6 and 9 to. A client enforces no
/// block, so it generates.
fn refuse_ws_blocks(req: &GenRequest<'_>) -> Result<(), Vec<GenDiagnostic>> {
    if req.role != Role::Server {
        return Ok(());
    }
    for sid in &req.services {
        let svc = req.ir.service(*sid);
        for ep in &svc.endpoints {
            if endpoints::kind(ep) == endpoints::Kind::Ws && !ep.rules.is_empty() {
                return Err(util::unsupported(format!(
                    "generator `rust` does not support endpoint rules on the `ws` endpoint `{}.{}`",
                    svc.name, ep.name
                )));
            }
        }
    }
    Ok(())
}

/// The tree of the crate's own services. A server also has the events of its channels
/// (`spec/events.md` section 14); a client never has them.
fn main_tree<'a>(req: &GenRequest<'a>) -> Tree<'a> {
    let tree = Tree::new(req.ir, "crate", "src", req.services.clone(), true);
    if req.role == Role::Server {
        tree.with_events()
    } else {
        tree
    }
}

/// Whether any declaration that the crate emits has invariants. The flag is per crate: with it,
/// every schema carries its check function and the rules runtime is part of the crate.
fn crate_has_rules(req: &GenRequest<'_>) -> bool {
    let main = main_tree(req);
    main.has_rules()
        || req.consumes.iter().any(|sid| {
            Tree::new(
                req.ir,
                "crate::clients::x",
                "src/clients/x",
                vec![*sid],
                false,
            )
            .has_rules()
        })
}

/// Whether any declaration that the crate emits has a derived field. The flag is per crate: with
/// it, every schema says which of its fields are derived.
fn crate_has_derived(req: &GenRequest<'_>) -> bool {
    let main = main_tree(req);
    main.has_derived()
        || req.consumes.iter().any(|sid| {
            Tree::new(
                req.ir,
                "crate::clients::x",
                "src/clients/x",
                vec![*sid],
                false,
            )
            .has_derived()
        })
}

/// Whether any declaration that the crate emits has an audited invariant (`@rollout(audit)`).
fn crate_has_audited(req: &GenRequest<'_>) -> bool {
    let main = main_tree(req);
    main.has_audited()
        || req.consumes.iter().any(|sid| {
            Tree::new(
                req.ir,
                "crate::clients::x",
                "src/clients/x",
                vec![*sid],
                false,
            )
            .has_audited()
        })
}

/// Whether a service a server consumes belongs to a member with message catalogs.
fn consumed_have_catalogs(req: &GenRequest<'_>) -> bool {
    req.consumes.iter().any(|sid| {
        messages::uses(&Tree::new(
            req.ir,
            "crate::clients::x",
            "src/clients/x",
            vec![*sid],
            false,
        ))
    })
}

/// A client tree under `src/clients/<service>` for each consumed service of a server.
fn emit_consumed(
    files: &mut FileSet,
    req: &GenRequest<'_>,
    tr: Transports,
    (validate, rules, derived, timeouts): (bool, bool, bool, bool),
    (slo, p1, messages): (bool, platform::Flags, bool),
) -> Result<bool, Vec<GenDiagnostic>> {
    if req.consumes.is_empty() {
        return Ok(false);
    }
    let mut names = Vec::new();
    for sid in &req.consumes {
        let svc = req.ir.service(*sid);
        let dir_name = util::module(&svc.name);
        let root = format!("crate::clients::{dir_name}");
        let dir = format!("src/clients/{dir_name}");
        let tree = Tree::new(req.ir, &root, &dir, vec![*sid], false)
            .with_validate(validate)
            .with_rules(rules)
            .with_derived(derived)
            .with_p1(p1)
            .with_slo(slo)
            .with_timeouts(timeouts)
            .with_messages(messages);
        models::emit(files, &tree)?;
        policies::emit(files, &tree)?;
        client::emit(files, &tree, tr)?;
        let mut mods = BTreeMap::from([(*sid, vec![client::client_mod(svc)])]);
        messages::emit(files, &tree, false, &mut mods)?;
        let packages = package::emit_modules(files, &tree, &mods)?;
        let mut text = format!("{}\n\n", util::HEADER);
        for p in packages {
            text.push_str(&format!("pub mod {p};\n"));
        }
        util::add_file(files, &format!("{dir}/mod.rs"), text)?;
        names.push(dir_name);
    }
    names.sort();
    names.dedup();
    let mut text = format!(
        "{}\n\n//! A client for each service this server consumes.\n\n",
        util::HEADER
    );
    for n in names {
        text.push_str(&format!("pub mod {n};\n"));
    }
    util::add_file(files, "src/clients/mod.rs", text)?;
    Ok(true)
}
