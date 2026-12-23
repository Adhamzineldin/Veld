//! The Kotlin generator: typed clients for Android and the JVM (`spec/targets/mobile.md`,
//! `spec/targets/kotlin.md`).
//!
//! [`tree`] decides what is generated and where, [`models`] writes a file per declaration,
//! [`client`] a file per service, [`rules`], [`policies`] and [`messages`] the offline rules, and
//! [`runtime`] adds the shared runtime. The generator is pure: the IR in, a file set out.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod clashes;
mod client;
mod examples;
mod expr;
mod messages;
mod models;
mod names;
mod policies;
mod readme;
mod rules;
mod runtime;
mod tree;
mod types;

use serde::Deserialize;
use veld_codegen::{
    Capabilities, FileSet, FrameworkInfo, GenDiagnostic, GenRequest, Generator, Profile, Role,
    check_capabilities,
};
use veld_ir::{Decl, DeclKind, Feature, Origin, ServiceId, Type};

use crate::client::Requests;
use crate::names::segment;
use crate::runtime::Parts;
use crate::tree::{FileCtx, Tree, path};

/// The one framework: OkHttp sends the requests, and WebSockets work.
const OKHTTP: &str = "okhttp";

/// Options of the `kotlin` generator.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    /// The base package of the generated code. Default: `dev.veld.generated.<service package>`.
    pub package: Option<String>,
    /// `false` leaves the check of a request before it is sent off unless a client asks for it.
    /// Default: `true`.
    pub validate: Option<bool>,
}

/// The `kotlin` generator.
#[derive(Debug, Default, Clone, Copy)]
pub struct Kotlin;

impl Generator for Kotlin {
    type Options = Options;

    fn id(&self) -> &'static str {
        "kotlin"
    }

    fn roles(&self) -> &'static [Role] {
        &[Role::Client]
    }

    fn frameworks(&self, role: Role) -> Vec<FrameworkInfo> {
        match role {
            Role::Client => vec![FrameworkInfo {
                id: OKHTTP.to_string(),
                versions: Vec::new(),
                min_language: None,
            }],
            Role::Server => Vec::new(),
        }
    }

    /// `spec/targets/mobile.md` section 2, which `tests/capabilities.rs` compares with this.
    fn capabilities(&self, _role: Role) -> Capabilities {
        Capabilities::all_except(&[])
            .with(Feature::RulesDerived)
            .with(Feature::RulesTimed)
            .with(Feature::RulesFlags)
            .with(Feature::RulesRollout)
            .with(Feature::RulesVersion)
            .with(Feature::Idempotency)
            .with(Feature::Sagas)
            .with(Feature::Timeouts)
            .with(Feature::Limits)
            .with(Feature::Slo)
            .with(Feature::Tenancy)
            .with(Feature::Messages)
    }

    fn warnings(&self, req: &GenRequest<'_>, opts: &Options) -> Vec<GenDiagnostic> {
        validation_off(req, opts)
    }

    fn generate(
        &self,
        req: &GenRequest<'_>,
        opts: &Options,
        profile: &Profile,
    ) -> Result<FileSet, Vec<GenDiagnostic>> {
        let services = services(req)?;
        let missing = check_capabilities(req.ir, req, &self.capabilities(req.role));
        if !missing.is_empty() {
            return Err(missing);
        }
        let okhttp = profile.framework() == Some(OKHTTP);
        if !okhttp {
            web_sockets_need_okhttp(req, &services)?;
        }
        let base = base_package(req, &services, opts)?;
        let tree = Tree::new(req.ir, &base, services);
        let requests = Requests::new(&tree);
        clashes::check(&tree, &requests)?;
        let mut files = FileSet::new();
        declarations(&mut files, &tree)?;
        constants(&mut files, &tree)?;
        functions(&mut files, &tree)?;
        clients(&mut files, &tree, &requests)?;
        let parts = Parts::of(&tree, okhttp);
        runtime::emit(&mut files, &tree, &parts, opts.validate != Some(false))?;
        add(
            &mut files,
            "README.md".to_string(),
            readme::render(&tree, &parts, &requests),
        )?;
        Ok(files)
    }
}

/// The services of the request, each once.
fn services(req: &GenRequest<'_>) -> Result<Vec<ServiceId>, Vec<GenDiagnostic>> {
    let refuse = |text: String| vec![GenDiagnostic::new("E0803", text)];
    if req.role != Role::Client {
        let text = format!("generator `kotlin` has no role `{}`", req.role.name());
        return Err(refuse(text));
    }
    let mut out: Vec<ServiceId> = Vec::new();
    for s in req.services.iter().chain(&req.consumes) {
        if s.index() >= req.ir.services.len() {
            return Err(refuse(format!("unknown service id {}", s.0)));
        }
        if !out.contains(s) {
            out.push(*s);
        }
    }
    if out.is_empty() {
        return Err(refuse("no services selected for generation".to_string()));
    }
    Ok(out)
}

/// The library of Android has no WebSocket, so a `ws` endpoint needs the framework that has one.
fn web_sockets_need_okhttp(
    req: &GenRequest<'_>,
    services: &[ServiceId],
) -> Result<(), Vec<GenDiagnostic>> {
    let found: Vec<GenDiagnostic> = services
        .iter()
        .flat_map(|s| &req.ir.service(*s).endpoints)
        .filter(|ep| ep.method == veld_ir::Method::Ws)
        .map(|ep| {
            let mut diag = GenDiagnostic::new(
                "E0801",
                format!(
                    "generator `kotlin` needs `framework = \"okhttp\"` for the WebSocket endpoint `{}`: the platform library of Android has no WebSocket",
                    ep.name
                ),
            );
            diag.origin = Some(ep.origin.clone());
            diag
        })
        .collect();
    if found.is_empty() { Ok(()) } else { Err(found) }
}

/// The base package: the option, or `dev.veld.generated.<package of the first service>`.
fn base_package(
    req: &GenRequest<'_>,
    services: &[ServiceId],
    opts: &Options,
) -> Result<String, Vec<GenDiagnostic>> {
    if let Some(p) = &opts.package {
        let valid = !p.is_empty()
            && p.split('.').all(|s| {
                let mut chars = s.chars();
                chars
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && names::quoted(s) == s
            });
        return if valid {
            Ok(p.clone())
        } else {
            Err(vec![GenDiagnostic::new(
                "E0802",
                format!(
                    "invalid options for generator `kotlin`: `{p}` is not a valid package name"
                ),
            )])
        };
    }
    let home = services
        .first()
        .map(|s| req.ir.package(req.ir.service(*s).package).name.as_str())
        .unwrap_or_default();
    let name = home.trim_start_matches('@').replace('/', "_");
    Ok(format!("dev.veld.generated.{}", segment(&name)))
}

fn add(files: &mut FileSet, path: String, text: String) -> Result<(), Vec<GenDiagnostic>> {
    files
        .add(path, text)
        .map_err(|e| vec![GenDiagnostic::new("E0899", e.to_string())])
}

/// A file per model, enum, union and error.
fn declarations(files: &mut FileSet, tree: &Tree<'_>) -> Result<(), Vec<GenDiagnostic>> {
    let mut problems = Vec::new();
    for d in tree.decls.iter().map(|id| tree.ir.decl(*id)) {
        if matches!(d.kind, DeclKind::Const(_)) {
            continue;
        }
        let package = tree.package(d.package);
        let mut fc = FileCtx::new(tree, &package, &[&d.name]);
        fc.claim(&models::nested(tree.ir, d));
        match models::emit(&mut fc, d) {
            Ok(body) => add(files, path(&package, &d.name), fc.finish(&body))?,
            Err(found) => problems.extend(found),
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

/// `Constants.kt` of each package that declares constants.
fn constants(files: &mut FileSet, tree: &Tree<'_>) -> Result<(), Vec<GenDiagnostic>> {
    let mut by_package: std::collections::BTreeMap<_, Vec<&Decl>> =
        std::collections::BTreeMap::new();
    for d in tree.decls.iter().map(|id| tree.ir.decl(*id)) {
        if matches!(d.kind, DeclKind::Const(_)) {
            by_package.entry(d.package).or_default().push(d);
        }
    }
    for (id, decls) in by_package {
        let package = tree.package(id);
        let file = clashes::file_name(tree, id, "Constants");
        let mut fc = FileCtx::new(tree, &package, &[]).facade(&file);
        let mut w = names::writer();
        for d in decls {
            constant(&mut w, &mut fc, d)?;
        }
        add(files, path(&package, &file), fc.finish(&w.finish()))?;
    }
    Ok(())
}

fn constant(
    w: &mut veld_codegen::CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    d: &Decl,
) -> Result<(), Vec<GenDiagnostic>> {
    let DeclKind::Const(c) = &d.kind else {
        return Ok(());
    };
    let Some(value) = types::value_literal(fc, &c.ty, &c.value) else {
        let text = format!(
            "the constant `{}` has a value generator `kotlin` cannot write",
            d.name
        );
        let mut diag = GenDiagnostic::new("E0801", text);
        diag.origin = Some(d.origin.clone());
        return Err(vec![diag]);
    };
    let ty = fc.ty(&c.ty);
    let docs = d.docs.as_deref().map_or("", str::trim);
    names::kdoc(w, Some(format!("{docs}\n\nSignature: `{}`", d.sig).trim()));
    names::deprecated(w, d.deprecated.as_deref());
    let primitive = matches!(
        &c.ty,
        Type::Scalar(
            veld_ir::Scalar::String
                | veld_ir::Scalar::Int
                | veld_ir::Scalar::Long
                | veld_ir::Scalar::Float
                | veld_ir::Scalar::Bool
        )
    );
    if primitive {
        w.line(format!(
            "public const val {}: {ty} = {value}",
            names::constant(&d.name)
        ));
    } else {
        w.line("@JvmField");
        w.line(format!(
            "public val {}: {ty} = {value}",
            names::constant(&d.name)
        ));
    }
    w.blank();
    Ok(())
}

/// `Policies.kt` and `Messages.kt` of the packages that have them.
fn functions(files: &mut FileSet, tree: &Tree<'_>) -> Result<(), Vec<GenDiagnostic>> {
    for (id, used) in policies::used(tree) {
        let package = tree.package(id);
        let file = clashes::file_name(tree, id, "Policies");
        let mut fc = FileCtx::new(tree, &package, &[]).facade(&file);
        let body = policies::emit(&mut fc, &used)?;
        add(files, path(&package, &file), fc.finish(&body))?;
    }
    for id in tree.packages() {
        if tree.ir.package(id).messages.is_empty() {
            continue;
        }
        let package = tree.package(id);
        let file = clashes::file_name(tree, id, "Messages");
        let mut fc = FileCtx::new(tree, &package, &[]).facade(&file);
        let body = messages::emit(&mut fc, id);
        add(files, path(&package, &file), fc.finish(&body))?;
    }
    Ok(())
}

fn clients(
    files: &mut FileSet,
    tree: &Tree<'_>,
    requests: &Requests,
) -> Result<(), Vec<GenDiagnostic>> {
    for svc in tree.services.iter().map(|s| tree.ir.service(*s)) {
        let package = tree.package(svc.package);
        let class = client::class_name(svc);
        let own = requests.of(svc);
        let mut names: Vec<&str> = own.iter().map(String::as_str).collect();
        names.push(&class);
        let mut fc = FileCtx::new(tree, &package, &names);
        fc.claim(&["Companion".to_string()]);
        let body = client::emit(&mut fc, svc, requests)?;
        add(files, path(&package, &class), fc.finish(&body))?;
    }
    Ok(())
}

/// `W0904`: `validate = false` leaves rules unchecked (`spec/diagnostics.md`).
fn validation_off(req: &GenRequest<'_>, opts: &Options) -> Vec<GenDiagnostic> {
    let Ok(services) = services(req) else {
        return Vec::new();
    };
    if opts.validate != Some(false) {
        return Vec::new();
    }
    let tree = Tree::new(req.ir, "client", services);
    let mut ruled: Vec<(&str, &Origin)> = Vec::new();
    for d in tree.decls.iter().map(|id| tree.ir.decl(*id)) {
        if let Some(rule) = d.rules().first() {
            ruled.push((&d.qualified, &rule.origin));
        }
    }
    let Some((first, origin)) = ruled.first() else {
        return Vec::new();
    };
    let more = match ruled.len() {
        1 => String::new(),
        n => format!(" and {} more", n - 1),
    };
    let mut diag = GenDiagnostic::new(
        "W0904",
        format!(
            "request validation is off (`validate = false`), so the client does not check the rules of `{first}`{more} before it sends a request"
        ),
    );
    diag.origin = Some((*origin).clone());
    vec![diag]
}
