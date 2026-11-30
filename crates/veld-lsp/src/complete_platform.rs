//! Completion for the platform syntax: the arguments of annotations (`@retry(max:`,
//! `@limit(.., per:`, `@visible(when: ..)`), derived fields, the tails of flows and transitions
//! (`after`, `emits`, `since`), the `when flag("..")` suffix, sagas, and the example lines that
//! belong to them.
//!
//! Like the rest of completion it reads the text before the cursor (`scan::site`) and only the
//! enclosing declarations from the syntax tree, so a line that does not parse yet still gets
//! its answer. Every access to a token goes through `get`.

use lsp_types::{CompletionItem, CompletionItemKind};
use veld_compiler::index::Index;
use veld_compiler::syntax::ast::{DeclKind, HttpMethod};

use crate::annot::{self, Slot};
use crate::complete::{Cx, TypePos, item, snippet};
use crate::complete_rules::{ends_operand, path_before, resolve_segs, word_item, words_items};
use crate::query::service_ast;
use crate::scan::{Frame, K, Open, Site, Tk, site};
use crate::scope::{
    self, LocalKind, Scope, Ty, call_target, members, resolve_type, rule_scope, saga_scope,
    success_type, visible_scope,
};
use crate::words;
use crate::workspace::Analysis;

// ---- flags -----------------------------------------------------------------------------

/// The names of the flags of the workspace, when the cursor is inside the quotes of
/// `flag("..` or `given flag "..`. The scan of the rest of completion stops at an open string,
/// so this runs before it.
#[must_use]
pub(crate) fn flag_names_in_string(a: &Analysis, prefix: &str) -> Option<Vec<CompletionItem>> {
    let line = prefix.rsplit('\n').next().unwrap_or("");
    let typed = line.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || "_.-".contains(c));
    let given = typed.ends_with("flag \"") && line.trim_start().starts_with("given flag");
    if !(typed.ends_with("flag(\"") || given) {
        return None;
    }
    // The quote is open: an even number of quotes before it means this one opens a string.
    let quotes = typed.matches('"').count();
    (quotes % 2 == 1).then(|| flag_items(&a.index, false))
}

/// One item for each flag the workspace uses.
fn flag_items(ix: &Index, quoted: bool) -> Vec<CompletionItem> {
    crate::flags::uses(ix)
        .into_iter()
        .map(|(name, n)| {
            let detail = format!("flag, gates {n} statement{}", if n == 1 { "" } else { "s" });
            let label = if quoted { format!("\"{name}\"") } else { name };
            item(&label, CompletionItemKind::VALUE, Some(&detail))
        })
        .collect()
}

impl Cx<'_> {
    /// The completion after `when` at the end of a statement, inside `flag(`, and after a
    /// finished suffix. `policy` is true in a policy, where the first `when` is the condition.
    pub(crate) fn flag_tail(&self, st: &[Tk], policy: bool) -> Option<Vec<CompletionItem>> {
        let n = st.len();
        let at = |back: usize| n.checked_sub(back).and_then(|i| st.get(i));
        let is = |back: usize, text: &str| at(back).is_some_and(|t| t.is(text));
        if is(1, ")") && is(3, "(") && is(4, "flag") && is(5, "when") {
            return Some(Vec::new());
        }
        if is(1, "(") && is(2, "flag") && is(3, "when") {
            return Some(flag_items(self.ix(), true));
        }
        if is(1, "flag") && is(2, "when") {
            return Some(Vec::new());
        }
        let whens = st.iter().filter(|t| t.is("when")).count();
        let after_condition = !policy || whens >= 2;
        if is(1, "when") && after_condition {
            let mut out = words_items(&["flag"]);
            out.extend(flag_items(self.ix(), false).into_iter().map(|mut i| {
                i.insert_text = Some(format!("flag(\"{}\")", i.label));
                i.label = format!("flag(\"{}\")", i.label);
                i
            }));
            return Some(out);
        }
        // After `message "text"` the suffix is the only thing that may follow.
        let ends_message = at(1).is_some_and(|t| t.k == K::Str) && is(2, "message");
        ends_message.then(|| words_items(&["when"]))
    }

    // ---- annotations --------------------------------------------------------------------

    /// The completion inside the parentheses of an annotation of the platform: its argument
    /// names, their words, a duration, a field, or a rule expression.
    pub(crate) fn annotation_position(&self) -> Option<Vec<CompletionItem>> {
        let s = site(self.prefix);
        if s.inert {
            return None;
        }
        let (ai, ann) = annotation_open(&s)?;
        let open = s.opens.get(ai)?;
        let args = s.toks.get(open.at + 1..)?;
        let start = current_arg_start(args);
        let cur = args.get(start..)?;
        let first = start == 0;
        let base = open.at + 1 + start;
        let slot = arg_slot(ann, cur, first);
        let nested = s.opens.len() > ai + 1;
        match slot {
            Slot::Expression => self.visible_expression(&s, cur, base),
            _ if nested => None,
            Slot::Names(names) => Some(
                names
                    .iter()
                    .map(|n| snippet(n, CompletionItemKind::PROPERTY, ann, &format!("{n}: $0")))
                    .collect(),
            ),
            Slot::Words(ws) => Some(
                ws.iter()
                    .map(|w| item(w, CompletionItemKind::ENUM_MEMBER, Some(ann)))
                    .collect(),
            ),
            Slot::Duration => Some(duration_items()),
            Slot::DateField => Some(self.date_fields()),
            Slot::Nothing => None,
        }
    }

    /// The expression of `@visible(when: ..)`: the fields of the declaration, the caller and
    /// `now`.
    fn visible_expression(&self, s: &Site, cur: &[Tk], base: usize) -> Option<Vec<CompletionItem>> {
        let ix = self.ix();
        let decl = s.frames.iter().rev().find_map(|f| {
            let Frame::Decl { name, .. } = f else {
                return None;
            };
            ix.decls
                .iter()
                .position(|d| d.file == self.file && d.name == *name)
        });
        let scope = decl.map_or_else(
            || Scope {
                file: Some(self.file),
                locals: Vec::new(),
            },
            |d| visible_scope(ix, d),
        );
        // `when` and the colon come first; the expression starts after them.
        let named =
            cur.first().is_some_and(|t| t.is("when")) && cur.get(1).is_some_and(|t| t.is(":"));
        if !named {
            return Some(words_items(&["when"]));
        }
        Some(self.expr_items(s, &scope, base + 2, &[]))
    }

    /// The `datetime` and `date` fields of the model that the annotation stands on, which is
    /// the declaration at or after the cursor.
    fn date_fields(&self) -> Vec<CompletionItem> {
        let ix = self.ix();
        let Some(f) = ix.file(self.file) else {
            return Vec::new();
        };
        let at = u32::try_from(self.prefix.len()).unwrap_or(u32::MAX);
        let model = f
            .ast
            .decls
            .iter()
            .enumerate()
            .find(|(_, d)| d.span.end > at && matches!(d.kind, DeclKind::Model(_)));
        let Some((ai, d)) = model else {
            return Vec::new();
        };
        let entry = ix
            .decls
            .iter()
            .position(|e| e.file == self.file && e.ast_index == ai && e.name == d.name().name);
        entry.map(|e| date_members(ix, e)).unwrap_or_default()
    }

    // ---- derived fields -------------------------------------------------------------------

    /// After the `=` of a field line whose value is an expression: the fields of the record, the
    /// functions, and, right after the `=`, the words of a default as well.
    pub(crate) fn derived_items(&self, s: &Site, name: &str) -> Option<Vec<CompletionItem>> {
        let line = line_toks(s);
        let is_field = line.first().is_some_and(Tk::is_word)
            && (line.get(1).is_some_and(|t| t.is(":"))
                || (line.get(1).is_some_and(|t| t.is("?"))
                    && line.get(2).is_some_and(|t| t.is(":"))));
        let eq = line.iter().position(|t| t.is("="))?;
        if !is_field {
            return None;
        }
        let rest = line.get(eq + 1..)?;
        // `= .` is the start of an enum literal: the default's own completion answers it.
        if rest.len() == 1 && rest.first().is_some_and(|t| t.is(".")) {
            return None;
        }
        let ix = self.ix();
        let decl = ix
            .decls
            .iter()
            .position(|d| d.file == self.file && d.name == name)?;
        let scope = rule_scope(ix, decl);
        let from = s.toks.len().checked_sub(line.len())? + eq + 1;
        let mut out = self.expr_items(s, &scope, from, &[]);
        if rest.is_empty() {
            for i in self.field_position() {
                if !out.iter().any(|o| o.label == i.label) {
                    out.push(i);
                }
            }
        }
        Some(out)
    }

    // ---- flows and transitions ------------------------------------------------------------

    /// The tail of a `flow` line: `after d`, `emits Event`, and the flag.
    pub(crate) fn flow_tail(&self, s: &Site, st: &[Tk]) -> Option<Vec<CompletionItem>> {
        if let Some(found) = self.flag_tail(st, false) {
            return Some(found);
        }
        let last = st.last()?;
        if let Some(e) = st.iter().position(|t| t.is("emits")) {
            return Some(match st.len().saturating_sub(e) {
                1 => self.types(TypePos::Event),
                2 if last.is_word() => words_items(&["when"]),
                _ => Vec::new(),
            });
        }
        if let Some(a) = st.iter().position(|t| t.is("after")) {
            let scope = Scope {
                file: Some(self.file),
                locals: Vec::new(),
            };
            return Some(self.expr_items(s, &scope, s.stmt + a + 1, &["emits", "when"]));
        }
        let after_state = last.is_word() && st.iter().any(|t| t.is("->")) && !last.is("flow");
        after_state.then(|| words_items(&["after", "emits", "when"]))
    }

    /// The tail of a `transition` line after its target state: `since fact.field` and the flag.
    pub(crate) fn transition_tail(
        &self,
        s: &Site,
        st: &[Tk],
        scope: &Scope,
    ) -> Option<Vec<CompletionItem>> {
        let at = st.iter().position(|t| t.is("since"))?;
        let path = st.get(at + 1..)?;
        let base = s.stmt + at + 1;
        Some(match path.last() {
            None => self.operands_of(scope, |l| matches!(l.kind, LocalKind::Fact { .. })),
            Some(t) if t.is(".") => self.date_members_after(s, scope, base),
            Some(_) => Vec::new(),
        })
    }

    /// The `datetime` fields of the value that the path before the last `.` denotes.
    fn date_members_after(&self, s: &Site, scope: &Scope, _base: usize) -> Vec<CompletionItem> {
        let ix = self.ix();
        let dot = s.toks.len().saturating_sub(1);
        let Some(segs) = path_before(&s.toks, dot) else {
            return Vec::new();
        };
        let val = resolve_segs(ix, scope, &[], &segs);
        members(ix, &val.ty)
            .into_iter()
            .filter(|m| is_date(&m.val.ty))
            .map(|m| item(&m.name, CompletionItemKind::FIELD, Some(&m.val.show(ix))))
            .collect()
    }

    // ---- sagas ----------------------------------------------------------------------------

    /// Inside the block of a `saga post` endpoint.
    pub(crate) fn in_saga(
        &self,
        s: &Site,
        service: &str,
        endpoint: &str,
    ) -> Option<Vec<CompletionItem>> {
        let st = s.stmt_toks();
        let Some(first) = s.first() else {
            return Some(words_items(&["step", "timeout"]));
        };
        let complete =
            st.last().is_some_and(|t| ends_operand(t) || t.is("}")) && s.opens.is_empty();
        if s.line_start && complete {
            let mut out = words_items(&["step", "timeout"]);
            if first == "step" && !st.iter().any(|t| t.is("compensate")) {
                out.extend(words_items(&["compensate"]));
            }
            return Some(out);
        }
        Some(match first {
            "timeout" => {
                let scope = Scope {
                    file: Some(self.file),
                    locals: Vec::new(),
                };
                self.expr_items(s, &scope, s.stmt + 1, &[])
            }
            "step" => self.step_items(s, st, service, endpoint),
            _ => words_items(&["step", "timeout"]),
        })
    }

    fn step_items(
        &self,
        s: &Site,
        st: &[Tk],
        service: &str,
        endpoint: &str,
    ) -> Vec<CompletionItem> {
        let comp = st.iter().rposition(|t| t.is("compensate"));
        let eq = st.iter().position(|t| t.is("="));
        let Some(call_at) = comp.map(|c| c + 1).or_else(|| eq.map(|e| e + 1)) else {
            return Vec::new();
        };
        let ct = st.get(call_at..).unwrap_or(&[]);
        let global = s.stmt + call_at;
        match ct {
            [] => self.service_items(),
            [svc, dot] if dot.is(".") && svc.is_word() => self.endpoint_call_items(&svc.text),
            _ => self.call_arguments(s, ct, global, (service, endpoint), comp.is_some()),
        }
    }

    /// Inside `Service.endpoint(`: parameter names, and expressions after `name:`.
    fn call_arguments(
        &self,
        s: &Site,
        ct: &[Tk],
        global: usize,
        saga: (&str, &str),
        own: bool,
    ) -> Vec<CompletionItem> {
        let (Some(svc), Some(ep)) = (ct.first(), ct.get(2)) else {
            return Vec::new();
        };
        let Some(open) = s.opens.iter().find(|o| o.paren && o.at >= global) else {
            return if ct.last().is_some_and(|t| t.is(")")) && !own {
                words_items(&["compensate"])
            } else {
                Vec::new()
            };
        };
        let args = s.toks.get(open.at + 1..).unwrap_or(&[]);
        let start = current_arg_start(args);
        let cur = args.get(start..).unwrap_or(&[]);
        if let Some(colon) = cur.iter().position(|t| t.is(":")) {
            let scope = self.saga_scope_from_tokens(s, saga, own);
            return self.expr_items(s, &scope, open.at + 1 + start + colon + 1, &[]);
        }
        if !cur.is_empty() {
            return Vec::new();
        }
        let given: Vec<&str> = args
            .iter()
            .enumerate()
            .filter(|(i, t)| t.is_word() && args.get(i + 1).is_some_and(|c| c.is(":")))
            .map(|(_, t)| t.text.as_str())
            .collect();
        self.param_snippets(&svc.text, &ep.text, &given)
    }

    /// The parameters of `service.endpoint` as `name: ` snippets, without those already given.
    fn param_snippets(&self, service: &str, endpoint: &str, given: &[&str]) -> Vec<CompletionItem> {
        let ix = self.ix();
        let Some((si, ei)) = call_target(ix, self.file, service, endpoint) else {
            return Vec::new();
        };
        let Some(entry) = ix.services.get(si) else {
            return Vec::new();
        };
        let params = service_ast(ix, si)
            .and_then(|sd| sd.endpoints.get(ei))
            .map(|e| e.params.as_slice())
            .unwrap_or_default();
        params
            .iter()
            .filter(|p| !p.stream && !given.contains(&p.name.name.as_str()))
            .map(|p| {
                let ty = resolve_type(ix, entry.file, &p.ty).show(ix);
                let opt = if p.optional { "?" } else { "" };
                snippet(
                    &p.name.name,
                    CompletionItemKind::PROPERTY,
                    &format!("{opt}{ty}"),
                    &format!("{}: $0", p.name.name),
                )
            })
            .collect()
    }

    /// The parameters of the saga and the steps before the cursor, read from the tokens: the
    /// block that is being typed is not in the syntax tree yet.
    fn saga_scope_from_tokens(&self, s: &Site, saga: (&str, &str), own: bool) -> Scope {
        let ix = self.ix();
        let mut scope = match self.endpoint_ref(saga.0, saga.1) {
            Some((si, ei)) => saga_scope(ix, si, ei, Some((0, false))),
            None => Scope {
                file: Some(self.file),
                locals: Vec::new(),
            },
        };
        let head = s.toks.iter().rposition(|t| t.is("saga")).unwrap_or(0);
        let toks = s.toks.get(head..).unwrap_or(&[]);
        let mut steps: Vec<(String, Ty)> = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            if !(t.is("step") && toks.get(i + 2).is_some_and(|e| e.is("="))) {
                continue;
            }
            let (Some(name), Some(svc), Some(ep)) =
                (toks.get(i + 1), toks.get(i + 3), toks.get(i + 5))
            else {
                continue;
            };
            steps.push((name.text.clone(), self.call_type(&svc.text, &ep.text)));
        }
        // The step being typed is not finished: only a `compensate` may read it.
        if !own {
            steps.pop();
        }
        for (name, ty) in steps {
            scope.locals.push(scope::Local {
                name,
                kind: LocalKind::Step {
                    service: 0,
                    endpoint: 0,
                    step: 0,
                },
                val: scope::Val::new(ty),
                def: None,
            });
        }
        scope
    }

    /// The success type of the endpoint `service.endpoint`.
    fn call_type(&self, service: &str, endpoint: &str) -> Ty {
        let ix = self.ix();
        call_target(ix, self.file, service, endpoint)
            .and_then(|(si, ei)| {
                let entry = ix.services.get(si)?;
                let ep = service_ast(ix, si)?.endpoints.get(ei)?;
                success_type(ix, entry.file, ep)
            })
            .unwrap_or(Ty::Unknown)
    }

    /// The services a saga may call: those of its own package and of the packages it consumes.
    fn callable_services(&self) -> Vec<usize> {
        let ix = self.ix();
        let own = ix.file(self.file).map(|f| f.package.clone());
        let consumed: Vec<&String> = own
            .as_ref()
            .and_then(|p| self.a.consumes.get(p))
            .map(|v| v.iter().collect())
            .unwrap_or_default();
        (0..ix.services.len())
            .filter(|&i| {
                ix.services.get(i).is_some_and(|s| {
                    Some(&s.package) == own.as_ref() || consumed.contains(&&s.package)
                })
            })
            .collect()
    }

    fn service_items(&self) -> Vec<CompletionItem> {
        let ix = self.ix();
        let own = ix.file(self.file).map(|f| f.package.clone());
        let mut out: Vec<CompletionItem> = self
            .callable_services()
            .into_iter()
            .filter_map(|i| ix.services.get(i))
            .map(|svc| {
                let mut i = snippet(
                    &svc.name,
                    CompletionItemKind::CLASS,
                    &format!("service in {}", svc.package),
                    &format!("{}.", svc.name),
                );
                let rank = if Some(&svc.package) == own.as_ref() {
                    '0'
                } else {
                    '1'
                };
                i.sort_text = Some(format!("{rank}{}", svc.name));
                i
            })
            .collect();
        out.dedup_by(|a, b| a.label == b.label);
        out
    }

    /// The endpoints a step may call on `service`: not a stream, not a `ws`, and `@idempotent`.
    fn endpoint_call_items(&self, service: &str) -> Vec<CompletionItem> {
        let ix = self.ix();
        let mut out = Vec::new();
        for si in self.callable_services() {
            let Some(svc) = ix.services.get(si).filter(|s| s.name == service) else {
                continue;
            };
            let Some(sd) = service_ast(ix, si) else {
                continue;
            };
            for e in &sd.endpoints {
                let streams = e
                    .responses
                    .iter()
                    .flat_map(|r| r.items.iter())
                    .any(|i| i.stream);
                if e.method == HttpMethod::Ws || streams || e.saga.is_some() {
                    continue;
                }
                let idem = e.annotations.iter().any(|a| a.name.name == "idempotent");
                let params: Vec<String> = e
                    .params
                    .iter()
                    .filter(|p| !p.optional && !p.stream)
                    .enumerate()
                    .map(|(n, p)| format!("{}: ${{{}}}", p.name.name, n + 1))
                    .collect();
                let detail = if idem {
                    format!("in {}", svc.name)
                } else {
                    format!("in {}, not @idempotent (E1202)", svc.name)
                };
                let mut i = snippet(
                    &e.name.name,
                    CompletionItemKind::METHOD,
                    &detail,
                    &format!("{}({})", e.name.name, params.join(", ")),
                );
                i.sort_text = Some(format!("{}{}", if idem { '0' } else { '1' }, e.name.name));
                out.push(i);
            }
        }
        out
    }

    /// The names of the steps of the sagas of this package, once each.
    fn saga_step_names(&self) -> Vec<String> {
        let ix = self.ix();
        let own = ix.file(self.file).map(|f| f.package.clone());
        let mut names: Vec<String> = Vec::new();
        for (si, svc) in ix.services.iter().enumerate() {
            if Some(&svc.package) != own.as_ref() {
                continue;
            }
            let steps = service_ast(ix, si)
                .into_iter()
                .flat_map(|sd| sd.endpoints.iter())
                .filter_map(|e| e.saga.as_ref())
                .flat_map(|g| g.steps.iter());
            for st in steps {
                if !names.contains(&st.name.name) {
                    names.push(st.name.name.clone());
                }
            }
        }
        names
    }

    // ---- examples -------------------------------------------------------------------------

    /// `flag` after `given` when the workspace uses a flag, `step` and `undo` when a saga of the
    /// package has steps: the words are not offered where nothing could follow them.
    pub(crate) fn given_platform_words(&self) -> Vec<CompletionItem> {
        let mut names: Vec<&str> = Vec::new();
        if !crate::flags::uses(self.ix()).is_empty() {
            names.push("flag");
        }
        if !self.saga_step_names().is_empty() {
            names.extend(["step", "undo"]);
        }
        words_items(&names)
    }

    /// The lines `given flag`, `given step` and `given undo`, after `given`.
    pub(crate) fn given_platform(&self, st: &[Tk]) -> Option<Vec<CompletionItem>> {
        let kind = st.get(1)?;
        let step_names = |me: &Self| -> Vec<CompletionItem> {
            me.saga_step_names()
                .iter()
                .map(|n| item(n, CompletionItemKind::VARIABLE, Some("step of a saga")))
                .collect()
        };
        match (kind.text.as_str(), st.len()) {
            ("flag", 2) => Some(flag_items(self.ix(), true)),
            ("flag", 3) if st.get(2).is_some_and(|t| t.k == K::Str) => Some(words_items(&["off"])),
            ("step" | "undo", 2) => Some(step_names(self)),
            ("step" | "undo", 3) => Some(vec![snippet(
                "=",
                CompletionItemKind::OPERATOR,
                "= answer",
                "= $0",
            )]),
            ("step" | "undo", _) if st.last().is_some_and(|t| t.is("=")) => {
                let mut out = words_items(&["unavailable"]);
                if kind.is("undo") {
                    out.extend(words_items(&["ok"]));
                }
                out.extend(self.types(TypePos::Error));
                Some(out)
            }
            _ => None,
        }
    }

    /// The words of an `expect` line, which the example's kind decides.
    pub(crate) fn expect_items(&self, st: &[Tk]) -> Vec<CompletionItem> {
        let ix = self.ix();
        let second = st.get(1);
        match (st.len(), second) {
            (1, _) => {
                let mut out = words_items(&["emitted", "not", "compensated", "stuck", "rejected"]);
                out.extend(self.service_name_items());
                out
            }
            (2, Some(t)) if t.is("not") => words_items(&["emitted"]),
            (2, Some(t)) if t.is("emitted") => self.types(TypePos::Event),
            (3, Some(t)) if t.is("not") && st.get(2).is_some_and(|x| x.is("emitted")) => Vec::new(),
            (2, Some(t)) if t.is("compensated") => self.step_name_items(),
            (_, Some(t)) if t.is("compensated") && st.last().is_some_and(|x| x.is(",")) => {
                self.step_name_items()
            }
            (3, Some(svc)) if svc.is_word() && st.get(2).is_some_and(|d| d.is(".")) => {
                self.handler_items(ix, &svc.text)
            }
            (4, Some(svc)) if svc.is_word() && st.get(3).is_some_and(Tk::is_word) => {
                words_items(&["called", "not"])
            }
            (5, Some(_)) if st.get(4).is_some_and(|t| t.is("not")) => words_items(&["called"]),
            (5, Some(_)) if st.get(4).is_some_and(|t| t.is("called")) => words_items(&["once"]),
            (6, Some(_)) if st.get(5).is_some_and(|t| t.is("called")) => words_items(&["once"]),
            _ => Vec::new(),
        }
    }

    fn step_name_items(&self) -> Vec<CompletionItem> {
        self.saga_step_names()
            .iter()
            .map(|n| item(n, CompletionItemKind::VARIABLE, Some("step of a saga")))
            .collect()
    }

    /// The services of this package, as the start of `Service.handler`.
    fn service_name_items(&self) -> Vec<CompletionItem> {
        let ix = self.ix();
        let own = ix.file(self.file).map(|f| f.package.clone());
        ix.services
            .iter()
            .filter(|s| Some(&s.package) == own.as_ref())
            .map(|s| {
                snippet(
                    &s.name,
                    CompletionItemKind::CLASS,
                    "service",
                    &format!("{}.", s.name),
                )
            })
            .collect()
    }

    /// The handlers that `service` names on its `subscribes` lines.
    fn handler_items(&self, ix: &Index, service: &str) -> Vec<CompletionItem> {
        let mut out: Vec<CompletionItem> = Vec::new();
        for (si, svc) in ix
            .services
            .iter()
            .enumerate()
            .filter(|(_, s)| s.name == service)
        {
            let handlers = service_ast(ix, si)
                .into_iter()
                .flat_map(|sd| sd.subscribes.iter())
                .flat_map(|sub| sub.handlers.iter());
            for h in handlers {
                if !out.iter().any(|o| o.label == h.handler.name) {
                    out.push(item(
                        &h.handler.name,
                        CompletionItemKind::METHOD,
                        Some(&format!("handler in {}", svc.name)),
                    ));
                }
            }
        }
        out
    }
}

// ---- helpers -------------------------------------------------------------------------------

/// The index (in `s.opens`) and the name of the first open parenthesis that belongs to an
/// annotation: a `(` right after `@name`.
fn annotation_open(s: &Site) -> Option<(usize, &str)> {
    s.opens
        .iter()
        .enumerate()
        .find_map(|(i, o): (usize, &Open)| {
            let name = o.call.as_deref().filter(|_| o.paren)?;
            let at = s.toks.get(o.at.checked_sub(2)?)?;
            at.is("@").then_some((i, name))
        })
}

/// Where the argument being typed starts in `args`: after the last comma that is not inside a
/// nested group.
fn current_arg_start(args: &[Tk]) -> usize {
    let mut depth = 0usize;
    let mut start = 0;
    for (i, t) in args.iter().enumerate() {
        if t.is("(") || t.is("[") || t.is("{") {
            depth += 1;
        } else if t.is(")") || t.is("]") || t.is("}") {
            depth = depth.saturating_sub(1);
        } else if t.is(",") && depth == 0 {
            start = i + 1;
        }
    }
    start
}

/// What the argument `cur` of annotation `ann` takes.
fn arg_slot(ann: &str, cur: &[Tk], first: bool) -> Slot {
    match cur {
        [n, c, ..] if n.is_word() && c.is(":") => annot::value_slot(ann, &n.text),
        [] if first && ann == "limit" => Slot::Nothing,
        [] => annot::name_slot(ann),
        _ => Slot::Nothing,
    }
}

/// The functions that make a duration, from the table of words.
fn duration_items() -> Vec<CompletionItem> {
    words::duration_functions()
        .into_iter()
        .map(word_item)
        .collect()
}

/// True for a `datetime` or a `date`.
fn is_date(t: &Ty) -> bool {
    matches!(t, Ty::Scalar(s) if s == "datetime" || s == "date")
}

/// The `datetime` and `date` fields of declaration `decl`, inherited ones included.
fn date_members(ix: &Index, decl: usize) -> Vec<CompletionItem> {
    members(ix, &Ty::Decl(decl))
        .into_iter()
        .filter(|m| is_date(&m.val.ty))
        .map(|m| item(&m.name, CompletionItemKind::FIELD, Some(&m.val.show(ix))))
        .collect()
}

/// The tokens on the cursor's line.
fn line_toks(s: &Site) -> &[Tk] {
    if s.line_start {
        return &[];
    }
    let Some(last) = s.toks.last() else {
        return &[];
    };
    let n = s
        .toks
        .iter()
        .rev()
        .take_while(|t| t.line == last.line)
        .count();
    s.toks.get(s.toks.len().saturating_sub(n)..).unwrap_or(&[])
}
