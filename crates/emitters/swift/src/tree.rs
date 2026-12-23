//! What the output holds and what everything is called: the services, the declarations they reach,
//! the namespace of each package, and which declarations need an `Input`, a `Draft` or a box.

use std::collections::{BTreeMap, BTreeSet};

use veld_codegen::names::kind_word;
use veld_codegen::{GenDiagnostic, GenRequest, naming};
use veld_ir::{Decl, DeclId, DeclKind, Ir, PackageId, PackageKind, Service, ServiceId, Type};

use crate::names;

/// Which form of a declaration a type stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// The value as the server answers it.
    Full,
    /// The value in a request: without the fields the server sets or computes.
    Input,
    /// A value being filled in, for the partial check.
    Draft,
}

/// The plan of one output.
#[derive(Debug)]
pub struct Tree<'a> {
    pub ir: &'a Ir,
    /// The services with a client, in the order of the request.
    pub services: Vec<ServiceId>,
    /// The declarations of the output, in id order.
    pub decls: Vec<DeclId>,
    namespaces: BTreeMap<PackageId, String>,
    types: BTreeMap<DeclId, String>,
    clients: BTreeMap<ServiceId, String>,
    /// Declarations that hold, at any depth, a field the server sets or computes.
    server_side: BTreeSet<DeclId>,
    /// Models and unions with a draft: those that hold, at any depth, a rule or a derived field,
    /// and what lies below them with a field the server sets.
    drafted: BTreeSet<DeclId>,
    /// Declarations a request carries.
    requested: BTreeSet<DeclId>,
}

impl<'a> Tree<'a> {
    /// Plans the output of a request that passed `precheck`.
    ///
    /// # Errors
    /// `E0801` for two names of the contract that would be one name in Swift.
    pub fn new(req: &GenRequest<'a>) -> Result<Self, Vec<GenDiagnostic>> {
        let ir = req.ir;
        let mut services = Vec::new();
        for sid in req.services.iter().chain(&req.consumes) {
            if !services.contains(sid) {
                services.push(*sid);
            }
        }
        let mut decls = reached(ir, &services);
        decls.sort_unstable();
        decls.dedup();
        let mut packages: BTreeSet<PackageId> = decls.iter().map(|d| ir.decl(*d).package).collect();
        packages.extend(services.iter().map(|s| ir.service(*s).package));
        let endpoints = services.iter().flat_map(|s| &ir.service(*s).endpoints);
        let allows = endpoints.flat_map(|e| &e.rules.allows);
        packages.extend(allows.map(|a| ir.policy(a.policy).package));
        let namespaces = namespaces(ir, &packages)?;
        let types = type_names(ir, &decls, &namespaces)?;
        let clients = client_names(ir, &services);
        let mut tree = Self {
            ir,
            services,
            decls,
            namespaces,
            types,
            clients,
            server_side: BTreeSet::new(),
            drafted: BTreeSet::new(),
            requested: BTreeSet::new(),
        };
        tree.server_side = tree.closure(|d| {
            d.fields()
                .iter()
                .any(|f| f.server_set() || f.derived.is_some())
        });
        tree.drafted = tree.closure(|d| {
            matches!(d.kind, DeclKind::Model(_))
                && (d.rules().iter().any(|r| r.rollout.is_none()) || d.has_derived())
        });
        let below = tree.reachable(tree.drafted.iter().copied().collect());
        tree.drafted.extend(below.intersection(&tree.server_side));
        tree.requested = tree.request_side();
        Ok(tree)
    }

    /// The declarations that satisfy `seed`, and those that hold one of them.
    fn closure(&self, seed: impl Fn(&Decl) -> bool) -> BTreeSet<DeclId> {
        let mut found: BTreeSet<DeclId> = self
            .decls
            .iter()
            .copied()
            .filter(|id| seed(self.ir.decl(*id)))
            .collect();
        loop {
            let more: Vec<DeclId> = self
                .decls
                .iter()
                .copied()
                .filter(|id| !found.contains(id))
                .filter(|id| {
                    children(self.ir.decl(*id))
                        .iter()
                        .any(|c| found.contains(c))
                })
                .collect();
            if more.is_empty() {
                return found;
            }
            found.extend(more);
        }
    }

    fn request_side(&self) -> BTreeSet<DeclId> {
        let mut todo: Vec<DeclId> = Vec::new();
        for sid in &self.services {
            for ep in &self.ir.service(*sid).endpoints {
                for p in &ep.params {
                    p.ty.collect_decls(&mut todo);
                }
            }
        }
        self.reachable(todo)
    }

    /// `todo` and every declaration below it.
    fn reachable(&self, mut todo: Vec<DeclId>) -> BTreeSet<DeclId> {
        let mut found = BTreeSet::new();
        while let Some(id) = todo.pop() {
            if found.insert(id) {
                todo.extend(children(self.ir.decl(id)));
            }
        }
        found
    }

    /// The packages of the output with their namespaces, in id order.
    pub fn packages(&self) -> impl Iterator<Item = (PackageId, &str)> {
        self.namespaces.iter().map(|(id, ns)| (*id, ns.as_str()))
    }

    /// The namespace of a package (`OrdersAPI`).
    #[must_use]
    pub fn namespace(&self, package: PackageId) -> &str {
        self.namespaces
            .get(&package)
            .map_or("VeldAPI", String::as_str)
    }

    /// The name of a declaration inside its namespace (`Order`).
    #[must_use]
    pub fn short_name(&self, id: DeclId) -> &str {
        self.types.get(&id).map_or("Json", String::as_str)
    }

    /// The full name of a declaration (`OrdersAPI.Order`).
    #[must_use]
    pub fn type_name(&self, id: DeclId) -> String {
        let ns = self.namespace(self.ir.decl(id).package);
        format!("{ns}.{}", self.short_name(id))
    }

    /// The name of a declaration in one of its forms (`OrdersAPI.Order.Input`).
    #[must_use]
    pub fn form_name(&self, id: DeclId, form: Form) -> String {
        let name = self.type_name(id);
        match form {
            Form::Input if self.has_input(id) => format!("{name}.Input"),
            Form::Draft if self.has_draft(id) => format!("{name}.Draft"),
            Form::Full | Form::Input | Form::Draft => name,
        }
    }

    /// The name of the client of a service (`OrdersClient`).
    #[must_use]
    pub fn client_name(&self, id: ServiceId) -> &str {
        self.clients.get(&id).map_or("Client", String::as_str)
    }

    /// Whether requests carry the declaration in a form of its own.
    #[must_use]
    pub fn has_input(&self, id: DeclId) -> bool {
        self.requested.contains(&id) && self.server_side.contains(&id)
    }

    /// Whether a model or a union has a draft.
    #[must_use]
    pub fn has_draft(&self, id: DeclId) -> bool {
        self.drafted.contains(&id)
            && matches!(
                self.ir.decl(id).kind,
                DeclKind::Model(_) | DeclKind::Union(_)
            )
    }

    /// Whether the value of a field of `owner` is stored in the value of `owner` itself and leads
    /// back to it, so the struct would have no finite size.
    #[must_use]
    pub fn needs_box(&self, owner: DeclId, ty: &Type) -> bool {
        match ty {
            Type::Decl(id) => self.inline_reaches(*id, owner),
            Type::Scalar(_) | Type::List(_) | Type::Map(_) | Type::Page(_) => false,
        }
    }

    /// Whether a union contains itself without a list or map in between.
    #[must_use]
    pub fn is_indirect(&self, union: DeclId) -> bool {
        let mut seen = BTreeSet::new();
        let mut todo = children_inline(self.ir.decl(union));
        while let Some(id) = todo.pop() {
            if id == union {
                return true;
            }
            if seen.insert(id) {
                todo.extend(children_inline(self.ir.decl(id)));
            }
        }
        false
    }

    /// Whether `from` stores a `to` inside itself. A recursive union is `indirect` and ends every
    /// path through it.
    fn inline_reaches(&self, from: DeclId, to: DeclId) -> bool {
        let mut seen = BTreeSet::new();
        let mut todo = vec![from];
        while let Some(id) = todo.pop() {
            if id == to {
                return true;
            }
            let d = self.ir.decl(id);
            let stop = matches!(d.kind, DeclKind::Union(_)) && self.is_indirect(id);
            if seen.insert(id) && !stop {
                todo.extend(children_inline(d));
            }
        }
        false
    }

    /// The top-level aliases: names one package alone declares and nothing else uses.
    #[must_use]
    pub fn aliases(&self, taken: &BTreeSet<String>) -> Vec<(String, String)> {
        let mut by_name: BTreeMap<&str, Vec<DeclId>> = BTreeMap::new();
        for id in &self.decls {
            if !matches!(self.ir.decl(*id).kind, DeclKind::Const(_)) {
                by_name.entry(self.short_name(*id)).or_default().push(*id);
            }
        }
        by_name
            .into_iter()
            .filter(|(name, ids)| {
                ids.len() == 1
                    && !names::no_alias(name)
                    && !taken.contains(*name)
                    && !self.clients.values().any(|c| c == name)
                    && !self.namespaces.values().any(|n| n == name)
            })
            .map(|(name, ids)| (name.to_string(), self.type_name(ids[0])))
            .collect()
    }

    /// A service of the output.
    #[must_use]
    pub fn service(&self, id: ServiceId) -> &'a Service {
        self.ir.service(id)
    }
}

/// The declarations the endpoints reach, those the policy functions and the `can...` functions
/// take, and `ValidationError`, which the local check raises.
fn reached(ir: &Ir, services: &[ServiceId]) -> Vec<DeclId> {
    let mut decls = ir.reachable_decls(services);
    let mut todo: Vec<DeclId> = Vec::new();
    for sid in services {
        let svc = ir.service(*sid);
        for ep in &svc.endpoints {
            if ep.rules.allows.is_empty() && ep.rules.transition.is_none() {
                continue;
            }
            todo.extend(svc.principal.iter().map(|p| p.decl));
            for f in &ep.rules.facts {
                f.ty.collect_decls(&mut todo);
            }
            for a in &ep.rules.allows {
                for p in &ir.policy(a.policy).params {
                    p.ty.collect_decls(&mut todo);
                }
            }
        }
    }
    let prelude = |d: &&Decl| {
        matches!(d.name.as_str(), "ValidationError" | "ValidationIssue")
            && ir.package(d.package).kind == PackageKind::Prelude
    };
    todo.extend(ir.decls.iter().filter(prelude).map(|d| d.id));
    while let Some(id) = todo.pop() {
        if !decls.contains(&id) {
            decls.push(id);
            todo.extend(children(ir.decl(id)));
        }
    }
    decls
}

/// The declarations the fields or the arms of a declaration name.
fn children(d: &Decl) -> Vec<DeclId> {
    let mut out = Vec::new();
    for f in d.fields() {
        f.ty.collect_decls(&mut out);
    }
    if let DeclKind::Union(u) = &d.kind {
        out.extend(u.arms.iter().map(|a| a.decl));
    }
    out
}

/// The declarations a value stores inside itself, without a list, map or page in between.
fn children_inline(d: &Decl) -> Vec<DeclId> {
    let mut out: Vec<DeclId> = d
        .fields()
        .iter()
        .filter_map(|f| match &f.ty {
            Type::Decl(id) => Some(*id),
            Type::Scalar(_) | Type::List(_) | Type::Map(_) | Type::Page(_) => None,
        })
        .collect();
    if let DeclKind::Union(u) = &d.kind {
        out.extend(u.arms.iter().map(|a| a.decl));
    }
    out
}

fn namespaces(
    ir: &Ir,
    packages: &BTreeSet<PackageId>,
) -> Result<BTreeMap<PackageId, String>, Vec<GenDiagnostic>> {
    let mut out: BTreeMap<PackageId, String> = BTreeMap::new();
    for id in packages {
        let p = ir.package(*id);
        let name = if p.kind == PackageKind::Prelude {
            "VeldAPI".to_string()
        } else {
            let pascal = naming::pascal(&p.name);
            let digit = pascal.starts_with(|c: char| c.is_ascii_digit());
            format!("{}{pascal}API", if digit { "P" } else { "" })
        };
        if let Some((other, _)) = out.iter().find(|(_, n)| **n == name) {
            return Err(vec![GenDiagnostic::new(
                "E0801",
                format!(
                    "the packages `{}` and `{}` both become the Swift namespace `{name}`; rename one of them",
                    ir.package(*other).name,
                    p.name
                ),
            )]);
        }
        out.insert(*id, name);
    }
    Ok(out)
}

fn type_names(
    ir: &Ir,
    decls: &[DeclId],
    namespaces: &BTreeMap<PackageId, String>,
) -> Result<BTreeMap<DeclId, String>, Vec<GenDiagnostic>> {
    let spaces: BTreeSet<String> = namespaces.values().cloned().collect();
    let mut taken: BTreeMap<(PackageId, String), DeclId> = BTreeMap::new();
    let mut out = BTreeMap::new();
    let mut diags = Vec::new();
    for id in decls {
        let d = ir.decl(*id);
        // A constant is a property of the namespace, not a type.
        let name = if matches!(d.kind, DeclKind::Const(_)) {
            names::member(&d.name)
        } else {
            names::type_name(&d.name, &spaces)
        };
        if let Some(other) = taken.insert((d.package, name.clone()), *id) {
            let mut diag = GenDiagnostic::new(
                "E0801",
                format!(
                    "{} `{}` and {} `{}` of the package `{}` both become `{name}` in Swift; rename one of them",
                    kind_word(d),
                    d.name,
                    kind_word(ir.decl(other)),
                    ir.decl(other).name,
                    ir.package(d.package).name
                ),
            );
            diag.origin = Some(d.origin.clone());
            diags.push(diag);
        }
        out.insert(*id, name);
    }
    if diags.is_empty() {
        Ok(out)
    } else {
        Err(diags)
    }
}

/// `<Service>Client`; services of one name in two packages get the package in front.
fn client_names(ir: &Ir, services: &[ServiceId]) -> BTreeMap<ServiceId, String> {
    let short = |id: ServiceId| naming::pascal(&ir.service(id).name);
    services
        .iter()
        .map(|id| {
            let twice = services.iter().filter(|o| short(**o) == short(*id)).count() > 1;
            let package = naming::pascal(&ir.package(ir.service(*id).package).name);
            let prefix = if twice { package } else { String::new() };
            (*id, format!("{prefix}{}Client", short(*id)))
        })
        .collect()
}
