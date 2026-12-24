//! The words of events and of the values in examples for `rfind`: channels and handlers
//! (`spec/events.md`), the caller of an example, its `returns`, and the pattern of its outcome.
//!
//! An outcome of the prelude quotes names of the contract in strings: `InvalidTransition { from:
//! "paid" }` names a state. Those strings are listed like any other use, because the example
//! stops saying what it said when the name changes.

use veld_compiler::index::{Index, IndexedFile};
use veld_compiler::syntax::ast::{self, DeclKind, ValueKind};
use veld_compiler::{FileId, Span};

use crate::query::{decl_fields, service_ast};
use crate::rfind::{Collector, What};
use crate::scope::{
    self, LocalKind, Phase, Scope, Ty, call_target, endpoint_scope, principal_of, resolve_type,
    success_type,
};

/// What `local` stands for when it is an import of `file`: the files of the module it comes from
/// and the name it has there.
fn imported<'a>(
    ix: &'a Index,
    file: FileId,
    local: &'a str,
) -> Option<(impl Iterator<Item = &'a IndexedFile>, &'a str)> {
    let f = ix.file(file)?;
    f.ast.uses.iter().find_map(|u| {
        let imp = u
            .imports
            .iter()
            .find(|i| i.alias.as_ref().unwrap_or(&i.name).name == local)?;
        let package = u.package.as_ref().map_or(&f.package, |p| &p.name);
        let module = u.module_path();
        let files = ix
            .files
            .iter()
            .filter(move |x| x.package == *package && x.module == module);
        Some((files, imp.name.name.as_str()))
    })
}

fn policy_in(f: &IndexedFile, name: &str) -> Option<(FileId, usize)> {
    let at = f.ast.policies.iter().position(|p| p.name.name == name)?;
    Some((f.id, at))
}

fn channel_in(f: &IndexedFile, name: &str) -> Option<(FileId, usize)> {
    let named = |d: &ast::Decl| matches!(d.kind, DeclKind::Channel(_)) && d.name().name == name;
    Some((f.id, f.ast.decls.iter().position(named)?))
}

/// The policy a name stands for: an import, then this file. A name that is not imported yet
/// falls back to the package and then to anywhere, so that hover works while the `use` is missing.
#[must_use]
pub(crate) fn policy_named(ix: &Index, file: FileId, name: &str) -> Option<(FileId, usize)> {
    named(ix, file, name, policy_in)
}

/// The channel a name stands for: its file and its position among the declarations there.
#[must_use]
pub(crate) fn channel_named(ix: &Index, file: FileId, name: &str) -> Option<(FileId, usize)> {
    named(ix, file, name, channel_in)
}

fn named(
    ix: &Index,
    file: FileId,
    name: &str,
    find_in: fn(&IndexedFile, &str) -> Option<(FileId, usize)>,
) -> Option<(FileId, usize)> {
    if let Some((mut files, there)) = imported(ix, file, name) {
        return files.find_map(|f| find_in(f, there));
    }
    let own = ix.file(file)?;
    let in_package = |f: &&IndexedFile| f.package == own.package;
    find_in(own, name)
        .or_else(|| {
            let mut files = ix.files.iter().filter(in_package);
            files.find_map(|f| find_in(f, name))
        })
        .or_else(|| ix.files.iter().find_map(|f| find_in(f, name)))
}

/// The identifier that defines a policy.
fn policy_span(ix: &Index, (file, index): (FileId, usize)) -> Option<Span> {
    Some(ix.file(file)?.ast.policies.get(index)?.name.span)
}

/// The identifier that defines a channel.
fn channel_span(ix: &Index, (file, index): (FileId, usize)) -> Option<Span> {
    Some(ix.file(file)?.ast.decls.get(index)?.name().span)
}

/// The first `on .. -> name` of a service: where its handler `name` is defined.
fn handler_span(sd: &ast::ServiceDecl, name: &str) -> Option<Span> {
    let mut handlers = sd.subscribes.iter().flat_map(|s| &s.handlers);
    let first = handlers.find(|h| h.handler.name == name)?;
    Some(first.handler.span)
}

impl Collector<'_> {
    // ---- imports, channels and handlers ------------------------------------------------------

    /// The policies and channels that a `use` names. The compiler's table has the declarations.
    pub(crate) fn imports(&mut self, f: &IndexedFile) {
        for u in &f.ast.uses {
            if !self.live(u.span) {
                continue;
            }
            for imp in &u.imports {
                let local = imp.alias.as_ref().unwrap_or(&imp.name);
                let Some((files, there)) = imported(self.ix, self.file, &local.name) else {
                    continue;
                };
                let files: Vec<_> = files.collect();
                if let Some(p) = files.iter().find_map(|f| policy_in(f, there)) {
                    self.policy_use(p, imp.name.span);
                } else if let Some(c) = files.iter().find_map(|f| channel_in(f, there)) {
                    self.channel_use(c, imp.name.span);
                }
            }
        }
    }

    pub(crate) fn policy_use(&mut self, at: (FileId, usize), span: Span) {
        let what = What::Policy {
            file: at.0,
            index: at.1,
        };
        self.push(what, span, policy_span(self.ix, at));
    }

    fn channel_use(&mut self, at: (FileId, usize), span: Span) {
        let what = What::Channel {
            file: at.0,
            index: at.1,
        };
        self.push(what, span, channel_span(self.ix, at));
    }

    /// A type position that names a channel.
    fn channel_name(&mut self, t: &ast::TypeExpr) {
        if let ast::TypeExprKind::Named { name, .. } = &t.kind
            && let Some(c) = channel_named(self.ix, self.file, &name.name)
        {
            self.channel_use(c, name.span);
        }
    }

    /// A channel: its name, the events it carries and its key.
    pub(crate) fn channel(&mut self, index: usize, c: &ast::ChannelDecl) {
        self.channel_use((self.file, index), c.name.span);
        let events: Vec<_> = c.carries.iter().flat_map(|l| &l.events).collect();
        for e in &events {
            self.type_expr(e);
        }
        for key in &c.keys {
            // Every carried event has the field, so the key is a use of each of them.
            for e in &events {
                let ty = resolve_type(self.ix, self.file, e);
                self.member_use(&ty, &key.field);
            }
        }
    }

    /// The types and the enum defaults of the fields of an event, which the compiler's table
    /// does not have.
    pub(crate) fn event_fields(&mut self, fields: &[ast::Field]) {
        for f in fields {
            if !self.live(f.span) {
                continue;
            }
            self.type_expr(&f.ty);
            let Some(lit) = &f.default else { continue };
            if let ast::LitKind::Variant(name) = &lit.kind
                && let Some(d) = resolve_type(self.ix, self.file, &f.ty).enum_decl(self.ix)
            {
                // The literal is `.name`; the name starts after the dot.
                let id = ast::Ident {
                    name: name.clone(),
                    span: Span {
                        start: lit.span.start + 1,
                        ..lit.span
                    },
                };
                self.variant(d, &id);
            }
        }
    }

    /// The `publishes` lines and the `subscribes` blocks of a service.
    pub(crate) fn messaging(&mut self, service: usize, sd: &ast::ServiceDecl) {
        for c in sd.publishes.iter().flat_map(|p| &p.channels) {
            self.channel_name(c);
        }
        for s in &sd.subscribes {
            if !self.live(s.span) {
                continue;
            }
            self.channel_name(&s.channel);
            for h in &s.handlers {
                self.type_expr(&h.event);
                self.handler(service, sd, &h.handler);
            }
        }
    }

    pub(crate) fn handler(&mut self, service: usize, sd: &ast::ServiceDecl, name: &ast::Ident) {
        if let Some(def) = handler_span(sd, &name.name) {
            self.push(What::Handler { service }, name.span, Some(def));
        }
    }

    /// The channel an event example is delivered on.
    pub(crate) fn event_channel(&mut self, ev: &ast::EventExample) {
        if let Some(c) = &ev.channel {
            self.channel_name(c);
        }
    }

    // ---- values of examples ------------------------------------------------------------------

    /// `as { .. }`: a value of the principal's model.
    pub(crate) fn example_caller(&mut self, value: &ast::Value, scope: &Scope) {
        let ty = principal_of(self.ix, self.file)
            .map_or(Ty::Unknown, |(pf, p)| resolve_type(self.ix, pf, &p.ty));
        self.value(value, &ty, scope);
    }

    /// The success type of an endpoint.
    pub(crate) fn success_of(&self, target: Option<(usize, usize)>) -> Ty {
        let found = target.and_then(|(si, ei)| {
            let file = self.ix.services.get(si)?.file;
            let ep = service_ast(self.ix, si)?.endpoints.get(ei)?;
            success_type(self.ix, file, ep)
        });
        found.unwrap_or(Ty::Unknown)
    }

    /// `ok [value]` or `Error [value]`, as the endpoint `target` answers it.
    pub(crate) fn outcome(
        &mut self,
        o: &ast::Outcome,
        target: Option<(usize, usize)>,
        scope: &Scope,
    ) {
        let Some(error) = &o.error else {
            if let Some(v) = &o.value {
                let ty = self.success_of(target);
                self.value(v, &ty, scope);
            }
            return;
        };
        self.type_expr(error);
        let Some(v) = &o.value else { return };
        let ty = resolve_type(self.ix, self.file, error);
        self.value(v, &ty, scope);
        if let (Ty::Decl(d), Some(at)) = (ty, target)
            && self.ix.decls.get(d).is_some_and(|e| e.is_prelude())
        {
            self.quoted_names(v, at);
        }
    }

    /// The strings of a prelude error that quote a fact, a state, a field or a step.
    fn quoted_names(&mut self, v: &ast::Value, at: (usize, usize)) {
        let ValueKind::Object(fields) = &v.kind else {
            return;
        };
        for f in fields {
            if f.name.name == "issues" {
                self.issue_paths(at, &f.value);
            }
            let Some((text, span)) = self.plain_string(&f.value) else {
                continue;
            };
            match f.name.name.as_str() {
                "resource" => self.quoted_local(at, text, span),
                "step" => self.quoted_step(at, text, span),
                "field" => self.quoted_path(at, text, span),
                "from" | "to" => self.quoted_state(at, text, span),
                _ => {}
            }
        }
    }

    /// A string and the span between its quotes. One with escapes is no name.
    fn plain_string<'v>(&self, v: &'v ast::Value) -> Option<(&'v str, Span)> {
        let ValueKind::Str(text) = &v.kind else {
            return None;
        };
        let span = self.unquoted(v.span);
        let written = self.text().get(span.start as usize..span.end as usize);
        (written == Some(text)).then_some((text, span))
    }

    /// `ValidationError { issues: [{ path: "body.rows[0]" }] }`: a parameter and the fields that
    /// lead from it to the wrong value.
    fn issue_paths(&mut self, at: (usize, usize), issues: &ast::Value) {
        let ValueKind::List(issues) = &issues.kind else {
            return;
        };
        for issue in issues {
            let ValueKind::Object(fields) = &issue.kind else {
                continue;
            };
            for f in fields.iter().filter(|f| f.name.name == "path") {
                if let Some((text, span)) = self.plain_string(&f.value) {
                    self.issue_path(at, text, span);
                }
            }
        }
    }

    /// The names of a path as far as they are known. A path has wire names, so a field that has
    /// another one there ends the search, and `rename_guard` runs the example to see whether what
    /// is left out matters.
    fn issue_path(&mut self, at: (usize, usize), text: &str, span: Span) {
        let scope = endpoint_scope(self.ix, at.0, at.1, Phase::Require);
        let mut start = span.start as usize;
        let mut ty: Option<Ty> = None;
        for part in text.split('.') {
            let name = part.split('[').next().unwrap_or_default();
            let place = Span::new(self.file, start, start + name.len());
            let found = match &ty {
                None => scope
                    .get(name)
                    .filter(|l| matches!(l.kind, LocalKind::Param { .. }))
                    .map(|l| (What::Local(l.clone()), l.def, l.val.ty.clone())),
                Some(ty) => self.wire_member(ty, name),
            };
            let Some((what, def, next)) = found else {
                return;
            };
            self.push(what, place, def);
            // Every `[..]` goes one list deeper.
            let Some(next) = (0..part.matches('[').count()).try_fold(next, |ty, _| match ty {
                Ty::List(item) => Some(*item),
                Ty::Scalar(_)
                | Ty::Decl(_)
                | Ty::Page(_)
                | Ty::Map(_)
                | Ty::Duration
                | Ty::Unknown => None,
            }) else {
                return;
            };
            ty = Some(next);
            start += part.len() + 1;
        }
    }

    /// The field that has the name `name` in the contract and on the wire.
    fn wire_member(&self, ty: &Ty, name: &str) -> Option<(What, Option<Span>, Ty)> {
        let m = scope::member(self.ix, ty, name)?;
        let (owner, index) = m.origin?;
        let field = decl_fields(self.ix, self.ix.decls.get(owner)?).get(index)?;
        let renamed = field.annotations.iter().any(|a| a.name.name == "wire");
        (!renamed).then_some((What::Member { owner, index }, m.span, m.val.ty))
    }

    /// `NotFound { resource: "room" }`: the name of a fact.
    fn quoted_local(&mut self, at: (usize, usize), text: &str, span: Span) {
        let scope = endpoint_scope(self.ix, at.0, at.1, Phase::Require);
        if let Some(l) = scope.get(text)
            && matches!(l.kind, LocalKind::Fact { .. })
        {
            self.push(What::Local(l.clone()), span, l.def);
        }
    }

    /// `SagaFailed { step: "charge" }`.
    fn quoted_step(&mut self, at: (usize, usize), text: &str, span: Span) {
        let scope = scope::saga_scope(self.ix, at.0, at.1, None);
        if let Some(l) = scope.get(text)
            && matches!(l.kind, LocalKind::Step { .. })
        {
            self.push(What::Local(l.clone()), span, l.def);
        }
    }

    /// The members of the path of the endpoint's `transition`, without the fact, and the enum
    /// the path ends in.
    fn transition_path(&self, at: (usize, usize)) -> Option<(Vec<scope::Member>, usize)> {
        let ep = service_ast(self.ix, at.0)?.endpoints.get(at.1)?;
        let mut stmts = ep.block.as_ref()?.stmts.iter();
        let path = stmts.find_map(|s| match s {
            ast::Stmt::Transition(t) => Some(&t.path),
            ast::Stmt::Fact(_)
            | ast::Stmt::Require(_)
            | ast::Stmt::Ensure(_)
            | ast::Stmt::Allow(_) => None,
        })?;
        let (fact, rest) = path.split_first()?;
        let scope = endpoint_scope(self.ix, at.0, at.1, Phase::Require);
        let mut ty = scope.get(&fact.name)?.val.ty.clone();
        let mut members = Vec::new();
        for id in rest {
            let m = scope::member(self.ix, &ty, &id.name)?;
            ty = m.val.ty.clone();
            members.push(m);
        }
        Some((members, ty.enum_decl(self.ix)?))
    }

    /// `InvalidTransition { field: "stay.status" }`: the path inside the fact.
    fn quoted_path(&mut self, at: (usize, usize), text: &str, span: Span) {
        let Some((members, _)) = self.transition_path(at) else {
            return;
        };
        let names: Vec<_> = members.iter().map(|m| m.name.as_str()).collect();
        if names.join(".") != text {
            return;
        }
        let mut start = span.start as usize;
        for m in &members {
            let end = start + m.name.len();
            if let Some((owner, index)) = m.origin {
                let part = Span::new(self.file, start, end);
                self.push(What::Member { owner, index }, part, m.span);
            }
            start = end + 1;
        }
    }

    /// `InvalidTransition { from: "paid" }`: a state, unless it has another name on the wire.
    fn quoted_state(&mut self, at: (usize, usize), text: &str, span: Span) {
        let Some((_, decl)) = self.transition_path(at) else {
            return;
        };
        let entry = self.ix.decls.get(decl).and_then(|e| self.ix.decl_ast(e));
        let Some(DeclKind::Enum(e)) = entry.map(|d| &d.kind) else {
            return;
        };
        let named = |v: &ast::Variant| v.name.name == text && v.wire.is_none();
        if let Some(variant) = e.variants.iter().position(named) {
            let def = e.variants.get(variant).map(|v| v.name.span);
            self.push(What::State { decl, variant }, span, def);
        }
    }

    /// The endpoint that the step `kind` calls, or the one that undoes it.
    pub(crate) fn step_target(&self, kind: &LocalKind, undo: bool) -> Option<(usize, usize)> {
        let LocalKind::Step {
            service,
            endpoint,
            step,
        } = kind
        else {
            return None;
        };
        let ep = service_ast(self.ix, *service)?.endpoints.get(*endpoint)?;
        let st = ep.saga.as_ref()?.steps.get(*step)?;
        let call = if undo {
            st.compensate.as_ref()?
        } else {
            &st.call
        };
        let file = self.ix.services.get(*service)?.file;
        call_target(self.ix, file, &call.service.name, &call.endpoint.name)
    }
}
