//! What a Rust application writes (`veld_codegen::handlers`): one struct per generated trait, with
//! the signatures the trait has.

use veld_codegen::CodeWriter;
use veld_codegen::handlers::{
    Handlers, Member, Part, PartKind, STUB_HEADER, Stub, event_members, operation_notes,
    stub_message,
};
use veld_ir::Service;

use crate::block::{self, loader_method};
use crate::events::{self, handler_method};
use crate::server::{service_method, service_mod, service_type};
use crate::tree::Tree;
use crate::types::Ctx;
use crate::util::{doc, lit, method, snake, type_name};

/// The signature of a trait method: `fn name(&self, ..) -> impl Future<Output = output> + Send`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Method {
    pub name: String,
    /// The parameters after `&self`, each with its leading `, `.
    pub params: String,
    pub output: String,
}

impl Method {
    /// The line that declares it in a trait.
    #[must_use]
    pub fn declaration(&self) -> String {
        format!(
            "fn {}(&self{}) -> impl std::future::Future<Output = {}> + Send;",
            self.name, self.params, self.output
        )
    }
}

/// The parts of every service of the tree. `krate` is the name of the generated crate.
pub fn of(tree: &Tree<'_>, krate: &str) -> Handlers {
    let krate = krate.replace('-', "_");
    let mut parts = Vec::new();
    for sid in &tree.services {
        let svc = tree.ir.service(*sid);
        let home = format!("{}::{}", tree.root, tree.pkg_mod(svc.package));
        let handler = format!("{}Handler", service_type(svc));
        if events::serves_http(svc) {
            let here = format!("{home}::{}", service_mod(svc));
            let ctx = Ctx { tree, here: &here };
            parts.push(operations(&ctx, svc, (&krate, &handler)));
            if !svc.facts.is_empty() {
                parts.push(facts(&ctx, svc, (&krate, &handler)));
            }
        }
        if !svc.subscriptions.is_empty() {
            let here = format!("{home}::{}", events::events_mod(svc));
            let ctx = Ctx { tree, here: &here };
            let entry = format!("subscribe_{}_events", crate::util::module(&svc.name));
            parts.push(subscriber(&ctx, svc, (&krate, &entry)));
        }
    }
    Handlers { parts }
}

type Shown = (Method, Vec<String>);

fn operations(ctx: &Ctx<'_, '_>, svc: &Service, names: (&str, &str)) -> Part {
    let own = || svc.endpoints.iter().filter(|e| !crate::sagas::is_saga(e));
    let members = own()
        .map(|ep| Member {
            code: method(&ep.name),
            contract: ep.name.clone(),
        })
        .collect();
    let methods: Vec<Shown> = own()
        .map(|ep| {
            (
                service_method(ctx, svc, ep),
                operation_notes(ctx.tree.ir, svc, ep),
            )
        })
        .collect();
    let ty = format!("{}Service", service_type(svc));
    part(
        ctx,
        svc,
        (PartKind::Operations, ty),
        names,
        members,
        &methods,
    )
}

fn facts(ctx: &Ctx<'_, '_>, svc: &Service, names: (&str, &str)) -> Part {
    let members = svc
        .facts
        .iter()
        .map(|f| Member {
            code: method(&f.name),
            contract: f.name.clone(),
        })
        .collect();
    let methods: Vec<Shown> = svc
        .facts
        .iter()
        .map(|f| {
            let note = format!(
                "Loads the fact `{}`; `Ok(None)` when there is none.",
                f.name
            );
            (loader_method(ctx, f), vec![note])
        })
        .collect();
    let ty = block::loaders_name(svc);
    part(ctx, svc, (PartKind::Facts, ty), names, members, &methods)
}

fn subscriber(ctx: &Ctx<'_, '_>, svc: &Service, names: (&str, &str)) -> Part {
    let members = event_members(svc, snake);
    let methods: Vec<Shown> = svc
        .subscriptions
        .iter()
        .flat_map(|s| &s.handlers)
        .map(|h| (handler_method(ctx, h), Vec::new()))
        .collect();
    let ty = format!("{}EventHandlers", type_name(&svc.name));
    part(ctx, svc, (PartKind::Events, ty), names, members, &methods)
}

/// The part and its stub: the struct `<Trait>Impl` in a module of its own.
fn part(
    ctx: &Ctx<'_, '_>,
    svc: &Service,
    (kind, type_name): (PartKind, String),
    (krate, entry): (&str, &str),
    members: Vec<Member>,
    methods: &[Shown],
) -> Part {
    let mut w = CodeWriter::with_unit("    ");
    w.line(format!("//! {STUB_HEADER}")).blank();
    w.line(format!("use {}::*;", ctx.here));
    w.line("use crate::veld;").blank();
    w.line(format!("pub struct {type_name}Impl;")).blank();
    w.line("#[allow(unused_variables)]");
    w.open(format!("impl {type_name} for {type_name}Impl"));
    for (i, ((m, notes), member)) in methods.iter().zip(&members).enumerate() {
        if i > 0 {
            w.blank();
        }
        doc(
            &mut w,
            Some(notes.join("\n").as_str()).filter(|d| !d.is_empty()),
        );
        w.open(format!(
            "async fn {}(&self{}) -> {}",
            m.name, m.params, m.output
        ));
        let message = stub_message(&svc.name, &member.contract);
        w.line(format!("todo!({})", lit(&message)));
        w.close();
    }
    w.close();
    // Inside the generated crate a path starts with `crate`; the application names the crate.
    let text = w.finish().replace("crate::", &format!("{krate}::"));
    Part {
        kind,
        service: svc.name.clone(),
        entry: entry.to_string(),
        members,
        stub: Stub {
            path: format!("{}.rs", snake(&type_name)),
            text,
        },
        type_name,
    }
}
