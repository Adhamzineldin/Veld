//! Every place that names a thing. "Find references" and rename both read this list, so what the
//! editor shows is what a rename edits.
//!
//! Two tables hold the names: the compiler's (types, imports and literal defaults) and `rfind`
//! (rules, examples, sagas and events). They overlap, and a span they both list counts once.

use veld_compiler::index::Index;
use veld_compiler::{FileId, Span};

use crate::query::{self, Symbol};
use crate::rfind::{self, Found, What};
use crate::scope::LocalKind;

/// What a name denotes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    Symbol(Symbol),
    /// A name the index has no entry for (a fact, a policy, a channel, a lambda variable), known
    /// by the identifier that defines it.
    Defined(Span),
}

/// The name under a cursor.
#[derive(Debug, Clone)]
pub(crate) struct Named {
    pub(crate) target: Target,
    pub(crate) span: Span,
}

/// The name under `offset`. The compiler's answer wins, as it does for "go to definition".
pub(crate) fn at(ix: &Index, file: FileId, offset: u32) -> Option<Named> {
    if let Some(hit) = query::symbol_at(ix, file, offset) {
        return Some(Named {
            target: Target::Symbol(hit.symbol),
            span: hit.span,
        });
    }
    let covers = |s: Span| s.start <= offset && offset <= s.end;
    if let Some(found) = path_parameters(ix, file).find(|n| covers(n.span)) {
        return Some(found);
    }
    rfind::collect_in(ix, file, Some(offset))
        .into_iter()
        .filter(|f| covers(f.span))
        .min_by_key(|f| f.span.end.saturating_sub(f.span.start))
        .and_then(|f| {
            Some(Named {
                target: target_of(&f)?,
                span: f.span,
            })
        })
}

/// The definition of `target`, when the source has one.
pub(crate) fn definition(ix: &Index, target: &Target) -> Option<Span> {
    match target {
        Target::Symbol(s) => query::definition_span(ix, s),
        Target::Defined(s) => Some(*s),
    }
}

/// Every span that names `target`, its definition included, in source order.
pub(crate) fn of(ix: &Index, target: &Target) -> Vec<Span> {
    let mut out = match target {
        Target::Symbol(s) => query::occurrences(ix, s, true),
        Target::Defined(s) => vec![*s],
    };
    for f in &ix.files {
        out.extend(
            rfind::collect_in(ix, f.id, None)
                .iter()
                .filter(|w| target_of(w).as_ref() == Some(target))
                .map(|w| w.span),
        );
        if matches!(target, Target::Symbol(Symbol::Param { .. })) {
            let named = path_parameters(ix, f.id).filter(|n| n.target == *target);
            out.extend(named.map(|n| n.span));
        }
    }
    out.sort_unstable_by_key(|s| (s.file, s.start, s.end));
    out.dedup();
    out
}

/// The `{name}` segments of the endpoint paths of a file, as uses of their parameters. They are
/// inside a string, which neither table looks into.
fn path_parameters(ix: &Index, file: FileId) -> impl Iterator<Item = Named> {
    let services = ix.services.iter().enumerate();
    let mut out = Vec::new();
    for (service, _) in services.filter(|(_, s)| s.file == file) {
        let endpoints = query::service_ast(ix, service).map_or(&[][..], |s| &s.endpoints);
        for (endpoint, ep) in endpoints.iter().enumerate() {
            let (start, end) = (ep.path.span.start as usize, ep.path.span.end as usize);
            let Some(path) = ix.sources.text(file).and_then(|t| t.get(start..end)) else {
                continue;
            };
            for (param, p) in ep.params.iter().enumerate() {
                let segment = format!("{{{}}}", p.name.name);
                out.extend(path.match_indices(&segment).map(|(i, _)| {
                    let at = start + i + 1;
                    Named {
                        target: Target::Symbol(Symbol::Param {
                            service,
                            endpoint,
                            param,
                        }),
                        span: Span::new(file, at, at + p.name.name.len()),
                    }
                }));
            }
        }
    }
    out.into_iter()
}

/// What a word of the rules language names. `None` is a word that names nothing one could look
/// for: a keyword, a built-in, `now`, the text of an example.
pub(crate) fn target_of(found: &Found) -> Option<Target> {
    let symbol = match found.what {
        What::Decl(d) | What::Const(d) => Symbol::Decl(d),
        What::Service(s) => Symbol::Service(s),
        What::Endpoint { service, endpoint } => Symbol::Endpoint { service, endpoint },
        What::Variant { decl, variant } | What::State { decl, variant } => {
            Symbol::Variant { decl, variant }
        }
        What::Member { owner, index } => field(owner, index),
        What::Param {
            service,
            endpoint,
            index,
        } => param(service, endpoint, index),
        What::Local(ref l) => match l.kind {
            LocalKind::Field { owner, index } => field(owner, index),
            LocalKind::Param {
                service,
                endpoint,
                index,
            } => param(service, endpoint, index),
            LocalKind::Fact { .. }
            | LocalKind::Principal { .. }
            | LocalKind::PolicyParam { .. }
            | LocalKind::Step { .. } => return found.def.map(Target::Defined),
            LocalKind::Now | LocalKind::Result => return None,
        },
        What::Policy { .. }
        | What::Principal { .. }
        | What::Lambda(_)
        | What::Channel { .. }
        | What::Handler { .. } => return found.def.map(Target::Defined),
        What::Rule { .. }
        | What::Require { .. }
        | What::Ensure { .. }
        | What::PageMember(_)
        | What::Builtin(_)
        | What::Keyword(_)
        | What::Example { .. }
        | What::Flow { .. }
        | What::Flag(_) => return None,
    };
    Some(Target::Symbol(symbol))
}

fn field(decl: usize, field: usize) -> Symbol {
    Symbol::Field { decl, field }
}

fn param(service: usize, endpoint: usize, param: usize) -> Symbol {
    Symbol::Param {
        service,
        endpoint,
        param,
    }
}
