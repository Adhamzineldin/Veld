//! What one request generates and where each file lives, and the imports of one file.

use std::collections::{BTreeMap, BTreeSet};

use veld_ir::{Decl, DeclId, DeclKind, Ir, PackageId, PackageKind, ServiceId, Type};

use crate::names::{HEADER, segment};

/// The declarations and the layout of one generated client package.
#[derive(Debug)]
pub struct Tree<'a> {
    pub ir: &'a Ir,
    /// The base package.
    pub base: String,
    pub services: Vec<ServiceId>,
    /// The declarations to emit, in id order.
    pub decls: Vec<DeclId>,
    /// The declarations a request can carry.
    in_request: BTreeSet<DeclId>,
    /// Whether a value the client sends or shows can break a rule, or a policy or a state decides.
    pub rules: bool,
    /// Whether some package has message catalogs.
    pub messages: bool,
    /// Whether some declaration is deprecated: generated code still uses it.
    pub deprecated: bool,
}

impl<'a> Tree<'a> {
    #[must_use]
    pub fn new(ir: &'a Ir, base: &str, services: Vec<ServiceId>) -> Self {
        let decls = decls_of(ir, &services);
        let mut sent = Vec::new();
        for sid in &services {
            for ep in &ir.service(*sid).endpoints {
                ep.params.iter().for_each(|p| p.ty.collect_decls(&mut sent));
            }
        }
        let mut tree = Self {
            ir,
            base: base.to_string(),
            in_request: close(ir, sent),
            rules: false,
            messages: false,
            deprecated: false,
            services,
            decls,
        };
        tree.rules = tree.has_rules();
        tree.messages = tree
            .packages()
            .iter()
            .any(|p| !ir.package(*p).messages.is_empty());
        tree.deprecated = tree.has_deprecated();
        tree
    }

    fn has_rules(&self) -> bool {
        let of_decl = self.decls.iter().any(|id| {
            let d = self.ir.decl(*id);
            matches!(d.kind, DeclKind::Model(_)) && (!d.rules().is_empty() || d.has_derived())
        });
        // A digest without a rule to check locally still tells when the server runs other rules.
        let digest = |s: &ServiceId| self.ir.service(*s).rules_digest.is_some();
        of_decl
            || self.services.iter().any(digest)
            || self
                .endpoints()
                .any(|ep| !ep.rules.allows.is_empty() || ep.rules.transition.is_some())
    }

    fn has_deprecated(&self) -> bool {
        let of_decl = self.decls.iter().any(|id| {
            let d = self.ir.decl(*id);
            let variant = matches!(&d.kind, DeclKind::Enum(e) if e.variants.iter().any(|v| v.deprecated.is_some()));
            variant || d.deprecated.is_some() || d.fields().iter().any(|f| f.deprecated.is_some())
        });
        of_decl || self.endpoints().any(|ep| ep.deprecated.is_some())
    }

    /// The endpoints of the services, in order.
    pub fn endpoints(&self) -> impl Iterator<Item = &'a veld_ir::Endpoint> + '_ {
        let ir = self.ir;
        self.services
            .iter()
            .flat_map(move |s| ir.service(*s).endpoints.iter())
    }

    /// Whether a request can carry a value of the declaration.
    #[must_use]
    pub fn is_sent(&self, id: DeclId) -> bool {
        self.in_request.contains(&id)
    }

    /// The package of the shared runtime.
    #[must_use]
    pub fn runtime(&self) -> String {
        format!("{}.runtime", self.base)
    }

    /// The Kotlin package of a contract package.
    #[must_use]
    pub fn package(&self, id: PackageId) -> String {
        let p = self.ir.package(id);
        let mut name = segment(&p.name.trim_start_matches('@').replace('/', "_"));
        if name == "runtime" {
            name.push('_');
        }
        format!("{}.{name}", self.base)
    }

    /// The packages of the services, in order of first appearance.
    #[must_use]
    pub fn packages(&self) -> Vec<PackageId> {
        let mut out: Vec<PackageId> = Vec::new();
        for s in &self.services {
            let p = self.ir.service(*s).package;
            if !out.contains(&p) {
                out.push(p);
            }
        }
        out
    }

    /// The prelude declaration `name`, when the services reach it.
    #[must_use]
    pub fn prelude(&self, name: &str) -> Option<&'a Decl> {
        self.decls
            .iter()
            .map(|id| self.ir.decl(*id))
            .find(|d| d.name == name && self.ir.package(d.package).kind == PackageKind::Prelude)
    }
}

/// Everything the services reach through requests, answers, errors, facts and principals, and the
/// other declarations of their packages. Events are the server's (`spec/events.md` section 14).
fn decls_of(ir: &Ir, services: &[ServiceId]) -> Vec<DeclId> {
    let own: BTreeSet<PackageId> = services.iter().map(|s| ir.service(*s).package).collect();
    let mut stack = ir.reachable_decls(services);
    stack.extend(ir.fact_decls(services));
    stack.extend(
        ir.decls
            .iter()
            .filter(|d| own.contains(&d.package) && !d.is_event())
            .map(|d| d.id),
    );
    // The prelude's errors are there for every client, whatever its endpoints declare.
    stack.extend(
        ir.decls
            .iter()
            .filter(|d| ir.package(d.package).kind == PackageKind::Prelude)
            .map(|d| d.id),
    );
    let endpoints = services.iter().flat_map(|s| &ir.service(*s).endpoints);
    for a in endpoints.flat_map(|ep| &ep.rules.allows) {
        let policy = ir.policies.get(a.policy.index());
        let params = policy.iter().flat_map(|p| &p.params);
        params.for_each(|x| x.ty.collect_decls(&mut stack));
    }
    close(ir, stack)
        .into_iter()
        .filter(|id| !ir.decl(*id).is_event())
        .collect()
}

/// `stack` and everything it reaches through fields, parents and arms.
fn close(ir: &Ir, mut stack: Vec<DeclId>) -> BTreeSet<DeclId> {
    let mut seen = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let d = ir.decl(id);
        d.fields()
            .iter()
            .for_each(|f| f.ty.collect_decls(&mut stack));
        match &d.kind {
            DeclKind::Union(u) => stack.extend(u.arms.iter().map(|a| a.decl)),
            DeclKind::Const(c) => c.ty.collect_decls(&mut stack),
            DeclKind::Model(_) | DeclKind::Error(_) | DeclKind::Event(_) | DeclKind::Enum(_) => {}
        }
    }
    seen
}

/// The path of a file in a Kotlin package.
#[must_use]
pub fn path(package: &str, file: &str) -> String {
    format!("{}/{file}.kt", package.replace('.', "/"))
}

/// A file being written: it hands out the names of types and remembers what to import.
#[derive(Debug)]
pub struct FileCtx<'t, 'a> {
    pub tree: &'t Tree<'a>,
    package: String,
    /// Simple name to fully qualified name, for every name the file has used.
    names: BTreeMap<String, String>,
    /// The name of the class Java sees for the functions and constants of the file.
    jvm_name: Option<String>,
}

impl<'t, 'a> FileCtx<'t, 'a> {
    /// The file that declares `own` (its top-level and nested types) in `package`.
    #[must_use]
    pub fn new(tree: &'t Tree<'a>, package: &str, own: &[&str]) -> Self {
        Self {
            tree,
            package: package.to_string(),
            names: own
                .iter()
                .map(|n| ((*n).to_string(), format!("{package}.{n}")))
                .collect(),
            jvm_name: None,
        }
    }

    /// A file of functions and constants, which Java sees as the class `name`.
    #[must_use]
    pub fn facade(mut self, name: &str) -> Self {
        self.jvm_name = Some(name.to_string());
        self
    }

    /// Takes simple names that mean something else inside the file, such as nested classes.
    pub fn claim(&mut self, names: &[String]) {
        for n in names {
            self.names
                .insert(n.clone(), format!("{}.<nested>.{n}", self.package));
        }
    }

    /// The simple name of `fqn` when nothing else in the file has it, else `fqn` itself.
    pub fn name(&mut self, fqn: &str) -> String {
        let (package, simple) = fqn.rsplit_once('.').unwrap_or(("", fqn));
        // A declaration of the same package hides a name Kotlin imports by itself.
        let hidden = package.starts_with("kotlin") && self.declares(simple);
        match self.names.get(simple) {
            Some(known) if known == fqn => simple.to_string(),
            Some(_) => fqn.to_string(),
            None if hidden => fqn.to_string(),
            None => {
                self.names.insert(simple.to_string(), fqn.to_string());
                simple.to_string()
            }
        }
    }

    fn declares(&self, simple: &str) -> bool {
        self.tree.decls.iter().any(|id| {
            let d = self.tree.ir.decl(*id);
            d.name == simple && self.tree.package(d.package) == self.package
        })
    }

    /// A type of the runtime.
    pub fn rt(&mut self, simple: &str) -> String {
        let fqn = format!("{}.{simple}", self.tree.runtime());
        self.name(&fqn)
    }

    /// A type Kotlin imports by itself (`String`, `List`).
    pub fn kt(&mut self, simple: &str) -> String {
        let package = match simple {
            "List" | "Map" | "Set" => "kotlin.collections",
            _ => "kotlin",
        };
        self.name(&format!("{package}.{simple}"))
    }

    /// The type of a declaration.
    pub fn decl(&mut self, id: DeclId) -> String {
        let d = self.tree.ir.decl(id);
        let fqn = format!("{}.{}", self.tree.package(d.package), d.name);
        self.name(&fqn)
    }

    /// The Kotlin type of a contract type.
    pub fn ty(&mut self, t: &Type) -> String {
        crate::types::kotlin_type(self, t)
    }

    /// The text of the file: header, package, the imports `body` needs, `body`.
    #[must_use]
    pub fn finish(&self, body: &str) -> String {
        let mut out = format!("{HEADER}\n");
        if let Some(name) = &self.jvm_name {
            out.push_str(&format!("@file:JvmName(\"{name}\")\n"));
        }
        if self.tree.deprecated {
            out.push_str("@file:Suppress(\"DEPRECATION\")\n");
        }
        out.push_str(&format!("\npackage {}\n", self.package));
        let imports = self.imports(body);
        if !imports.is_empty() {
            out.push('\n');
            imports
                .iter()
                .for_each(|i| out.push_str(&format!("import {i}\n")));
        }
        out.push('\n');
        out.push_str(body);
        out
    }

    /// The names `body` has to import, sorted.
    #[must_use]
    pub fn imports(&self, body: &str) -> BTreeSet<&str> {
        self.names
            .values()
            .map(String::as_str)
            .filter(|fqn| {
                let package = fqn.rsplit_once('.').map_or("", |(p, _)| p);
                let name = fqn.rsplit('.').next().unwrap_or(fqn);
                package != self.package
                    && mentions(body, name)
                    && !package.starts_with("kotlin")
                    && !fqn.contains(".<nested>.")
            })
            .collect()
    }
}

/// Whether `body` has `name` as a whole word.
fn mentions(body: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    body.match_indices(name)
        .any(|(at, _)| !body[..at].ends_with(word) && !body[at + name.len()..].starts_with(word))
}
