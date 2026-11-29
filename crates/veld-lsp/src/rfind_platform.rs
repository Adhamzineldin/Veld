//! The words of the platform syntax for `rfind`: `@visible(when: ..)`, derived fields, timed
//! flows and `emits`, `since`, the `when flag("..")` suffix, sagas, and the example lines that
//! belong to them (`given flag`, `expect emitted`, `given step`, `expect compensated`, `called
//! once`).
//!
//! The syntax tree keeps the spans of the parts but not of the contextual words between them
//! (`after`, `since`, `compensate`, `off`, `once`). Each is found by looking for it between two
//! spans that the tree does have, and is listed only when the text there is that word.

use veld_compiler::Span;
use veld_compiler::syntax::ast::{self, ArgValue, ExpectKind};

use crate::rfind::{Collector, What};
use crate::scope::{
    self, LocalKind, Scope, Ty, call_target, resolve_type, rule_scope, saga_scope, step_local,
    visible_scope,
};

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The byte where `word` stands as a whole word in `seg`.
fn whole_word(seg: &str, word: &str) -> Option<usize> {
    seg.match_indices(word).map(|(i, _)| i).find(|&i| {
        let before = seg.get(..i).and_then(|b| b.chars().next_back());
        let after = seg.get(i + word.len()..).and_then(|a| a.chars().next());
        !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
    })
}

impl Collector<'_> {
    fn text(&self) -> &str {
        self.ix.sources.text(self.file).unwrap_or("")
    }

    /// The word that starts at `start`, listed only when the source has it there.
    pub(crate) fn kw_at(&mut self, start: u32, word: &str) {
        let at = start as usize;
        if self.text().get(at..at + word.len()) == Some(word) {
            self.kw(start, word);
        }
    }

    /// The first whole `word` between two offsets, as a keyword.
    pub(crate) fn kw_between(&mut self, from: u32, to: u32, word: &str) {
        let found = self
            .text()
            .get(from as usize..to as usize)
            .and_then(|seg| whole_word(seg, word));
        if let Some(at) = found
            && let Ok(at) = u32::try_from(at)
        {
            self.kw(from + at, word);
        }
    }

    /// The name inside the quotes of a string whose span is `s`.
    fn unquoted(&self, s: Span) -> Span {
        let inner = self.text().get(s.start as usize..s.end as usize);
        match inner {
            Some(t) if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') => {
                Span::new(self.file, s.start as usize + 1, s.end as usize - 1)
            }
            Some(_) | None => s,
        }
    }

    // ---- flags ----------------------------------------------------------------------------

    /// `when flag("name")` after a statement.
    pub(crate) fn flag_suffix(&mut self, f: Option<&ast::FlagSuffix>) {
        let Some(f) = f.filter(|f| self.live(f.span)) else {
            return;
        };
        self.kw_at(f.span.start, "when");
        self.kw_between(f.span.start, f.span.end, "flag");
        let seg = self.text().get(f.span.start as usize..f.span.end as usize);
        let quotes = seg.and_then(|t| Some((t.find('"')?, t.rfind('"')?)));
        if let Some((open, close)) = quotes.filter(|(o, c)| c > o) {
            let (start, end) = (
                f.span.start as usize + open + 1,
                f.span.start as usize + close,
            );
            let span = Span::new(self.file, start, end);
            self.push(What::Flag(f.name.clone()), span, None);
        }
    }

    /// `given flag "name" [off]`.
    pub(crate) fn given_flag(&mut self, g: &ast::Given, on: bool) {
        self.kw_between(g.span.start, g.name.span.start, "flag");
        let span = self.unquoted(g.name.span);
        self.push(What::Flag(g.name.name.clone()), span, None);
        if !on {
            self.kw_between(g.name.span.end, g.span.end, "off");
        }
    }

    // ---- fields ---------------------------------------------------------------------------

    /// The expressions of the fields of a record: `@visible(when: ..)` and derived fields.
    pub(crate) fn fields(&mut self, decl: usize, fields: &[ast::Field]) {
        for f in fields {
            if !self.live(f.span) {
                continue;
            }
            for an in &f.annotations {
                if let Some(w) = &an.when {
                    self.kw_between(an.name.span.end, w.span.start, "when");
                    let scope = visible_scope(self.ix, decl);
                    self.expr(&scope, w, None);
                }
            }
            if let Some(d) = &f.derived {
                let scope = rule_scope(self.ix, decl);
                let hint = resolve_type(self.ix, self.file, &f.ty);
                self.expr(&scope, d, Some(&hint));
            }
        }
    }

    /// `since: field` of `@retain` on a model.
    pub(crate) fn decl_annotations(&mut self, decl: usize, anns: &[ast::Annotation]) {
        for an in anns.iter().filter(|a| a.name.name == "retain") {
            for arg in an.args.iter().flatten() {
                let Some(name) = arg.name.as_ref().filter(|n| n.name == "since") else {
                    continue;
                };
                self.kw_at(name.span.start, "since");
                let ArgValue::Ident(id) = &arg.value else {
                    continue;
                };
                if let Some(m) = scope::member(self.ix, &Ty::Decl(decl), &id.name)
                    && let Some((owner, index)) = m.origin
                {
                    self.push(What::Member { owner, index }, id.span, m.span);
                }
            }
        }
    }

    // ---- state machines -------------------------------------------------------------------

    /// One `flow` line: the word, its states, `after d`, `emits E` and the flag.
    pub(crate) fn flow(
        &mut self,
        decl: usize,
        e: &ast::EnumDecl,
        index: usize,
        fl: &ast::FlowStmt,
    ) {
        let end = fl.span.start as usize + "flow".len();
        let is_flow = self.text().get(fl.span.start as usize..end) == Some("flow");
        if is_flow {
            let span = Span::new(self.file, fl.span.start as usize, end);
            self.push(What::Flow { decl, flow: index }, span, None);
        }
        self.states(decl, e, &fl.states);
        let mut from = fl.states.last().map_or(fl.span.start, |s| s.span.end);
        if let Some(a) = &fl.after {
            self.kw_between(from, a.span.start, "after");
            self.expr(&Scope::default(), a, None);
            from = a.span.end;
        }
        if let Some(em) = &fl.emits {
            self.kw_between(from, em.span.start, "emits");
            if let Some(&d) = self.vis.get(&em.name) {
                let def = self.ix.decls.get(d).map(|x| x.name_span);
                self.push(What::Decl(d), em.span, def);
            }
        }
        self.flag_suffix(fl.flag.as_ref());
    }

    // ---- sagas ----------------------------------------------------------------------------

    /// The steps of a saga endpoint.
    pub(crate) fn saga(&mut self, si: usize, ei: usize, sg: &ast::SagaDecl) {
        self.kw_at(sg.word.start, "saga");
        for (n, st) in sg.steps.iter().enumerate() {
            if !self.live(st.span) {
                continue;
            }
            self.kw_at(st.span.start, "step");
            let local = step_local(self.ix, self.file, (si, ei, n), st);
            self.push(What::Local(local), st.name.span, Some(st.name.span));
            let before = saga_scope(self.ix, si, ei, Some((n, false)));
            self.saga_call(&st.call, &before);
            if let Some(c) = &st.compensate {
                self.kw_between(st.call.span.end, c.span.start, "compensate");
                let own = saga_scope(self.ix, si, ei, Some((n, true)));
                self.saga_call(c, &own);
            }
        }
        if let Some(t) = sg.timeout.as_ref().filter(|t| self.live(t.span)) {
            self.kw_at(t.span.start, "timeout");
            self.expr(&Scope::default(), &t.expr, None);
        }
    }

    fn saga_call(&mut self, call: &ast::SagaCallDecl, scope: &Scope) {
        let Some((ts, te)) =
            call_target(self.ix, self.file, &call.service.name, &call.endpoint.name)
        else {
            self.saga_values_unresolved(call, scope);
            return;
        };
        let Some(entry) = self.ix.services.get(ts) else {
            return;
        };
        let target_file = entry.file;
        let Some(sd) = crate::query::service_ast(self.ix, ts) else {
            return;
        };
        self.push(What::Service(ts), call.service.span, Some(sd.name.span));
        let Some(ep) = sd.endpoints.get(te) else {
            return;
        };
        self.push(
            What::Endpoint {
                service: ts,
                endpoint: te,
            },
            call.endpoint.span,
            Some(ep.name.span),
        );
        for arg in &call.args {
            let param = ep.params.iter().position(|p| p.name.name == arg.name.name);
            let mut ty = Ty::Unknown;
            if let Some(i) = param
                && let Some(p) = ep.params.get(i)
            {
                ty = resolve_type(self.ix, target_file, &p.ty);
                self.push(
                    What::Param {
                        service: ts,
                        endpoint: te,
                        index: i,
                    },
                    arg.name.span,
                    Some(p.name.span),
                );
            }
            self.saga_value(&arg.value, &ty, scope);
        }
    }

    /// A call whose target is not known: the arguments are still read.
    fn saga_values_unresolved(&mut self, call: &ast::SagaCallDecl, scope: &Scope) {
        for arg in &call.args {
            self.saga_value(&arg.value, &Ty::Unknown, scope);
        }
    }

    fn saga_value(&mut self, v: &ast::SagaValueDecl, expected: &Ty, scope: &Scope) {
        match v {
            ast::SagaValueDecl::Expr(e) => self.expr(scope, e, Some(expected)),
            ast::SagaValueDecl::Object { fields, .. } => {
                for f in fields {
                    let m = scope::member(self.ix, expected, &f.name.name);
                    let ty = m.as_ref().map_or(Ty::Unknown, |m| m.val.ty.clone());
                    if let Some(m) = m
                        && let Some((owner, index)) = m.origin
                    {
                        self.push(What::Member { owner, index }, f.name.span, m.span);
                    }
                    self.saga_value(&f.value, &ty, scope);
                }
            }
        }
    }

    // ---- examples -------------------------------------------------------------------------

    /// `expect emitted Event` and `expect not emitted`.
    pub(crate) fn emitted_lines(&mut self, lines: &[ast::ExpectEmitted]) {
        for l in lines {
            self.kw_at(l.span.start, "expect");
            if l.event.is_none() {
                self.kw_between(l.span.start, l.span.end, "not");
            }
            self.kw_between(l.span.start, l.span.end, "emitted");
            if let Some(ev) = &l.event {
                self.type_expr(ev);
            }
        }
    }

    /// `given step`, `given undo`, `expect compensated` and `expect stuck` of a saga example.
    pub(crate) fn saga_lines(
        &mut self,
        lines: &ast::SagaExampleLines,
        target: Option<(usize, usize)>,
        scope: &Scope,
    ) {
        let steps = target.map_or_else(Scope::default, |(s, e)| saga_scope(self.ix, s, e, None));
        for g in &lines.givens {
            self.kw_at(g.span.start, "given");
            let word = if g.undo { "undo" } else { "step" };
            self.kw_between(g.span.start, g.step.span.start, word);
            let step = steps.get(&g.step.name).cloned();
            let ty = step.as_ref().map_or(Ty::Unknown, |l| l.val.ty.clone());
            if let Some(l) = step.filter(|l| matches!(l.kind, LocalKind::Step { .. })) {
                let def = l.def;
                self.push(What::Local(l), g.step.span, def);
            }
            match &g.answer {
                ast::SagaAnswerLine::Unavailable(s) => self.kw_at(s.start, "unavailable"),
                ast::SagaAnswerLine::Outcome(o) => {
                    if let Some(e) = &o.error {
                        self.type_expr(e);
                    }
                    if let Some(v) = &o.value {
                        self.value(v, &Ty::Unknown, scope);
                    }
                }
                ast::SagaAnswerLine::Value(v) => self.value(v, &ty, scope),
            }
        }
        let Some(ex) = &lines.expect else { return };
        self.kw_at(ex.span.start, "expect");
        match &ex.kind {
            ast::SagaExpectKind::Stuck => self.kw_between(ex.span.start, ex.span.end, "stuck"),
            ast::SagaExpectKind::Compensated(ids) => {
                self.kw_between(ex.span.start, ex.span.end, "compensated");
                for id in ids {
                    if let Some(l) = steps.get(&id.name).cloned() {
                        let def = l.def;
                        self.push(What::Local(l), id.span, def);
                    }
                }
            }
        }
    }

    /// An example of one delivery of an event: the record and what is expected of the handlers.
    pub(crate) fn event_example(&mut self, ev: &ast::EventExample) {
        self.kw_at(ev.span.start, "given");
        self.type_expr(&ev.event);
        let ty = match &ev.event.kind {
            ast::TypeExprKind::Named { name, .. } => self
                .vis
                .get(&name.name)
                .map_or(Ty::Unknown, |&d| Ty::Decl(d)),
            ast::TypeExprKind::List(_) => Ty::Unknown,
        };
        self.value(&ev.value, &ty, &Scope::default());
        for ex in &ev.expects {
            if self.live(ex.span) {
                self.expectation(ex);
            }
        }
    }

    fn expectation(&mut self, ex: &ast::Expectation) {
        self.kw_at(ex.span.start, "expect");
        match &ex.kind {
            ExpectKind::Rejected => self.kw_between(ex.span.start, ex.span.end, "rejected"),
            ExpectKind::Called {
                service, handler, ..
            } => {
                let own = self.ix.file(self.file).map(|f| f.package.clone());
                let found = (0..self.ix.services.len()).find(|&i| {
                    self.ix
                        .services
                        .get(i)
                        .is_some_and(|s| s.name == service.name && Some(&s.package) == own.as_ref())
                });
                if let Some(si) = found
                    && let Some(sd) = crate::query::service_ast(self.ix, si)
                {
                    self.push(What::Service(si), service.span, Some(sd.name.span));
                }
                self.kw_between(handler.span.end, ex.span.end, "called");
            }
        }
        if let Some(o) = ex.once {
            self.kw_at(o.start, "once");
        }
    }
}
