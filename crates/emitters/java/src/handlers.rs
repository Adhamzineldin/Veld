//! What a Java application writes (`veld_codegen::handlers`): one class per generated interface,
//! with the signatures the interface has.

use veld_codegen::handlers::{
    Handlers, Member, Part, PartKind, STUB_HEADER, Stub, event_members, operation_notes,
    stub_message,
};
use veld_codegen::{CodeWriter, naming};
use veld_ir::Service;

use crate::endpoint::{self, loader_signatures};
use crate::events;
use crate::server::{is_operation, signature};
use crate::spec::{RequestNames, method_name};
use crate::tree::{FileCtx, Tree, java_path};
use crate::util::{HEADER, doc_comment, java_str};

/// One method of a stub: its declaration as in the interface, and its comment.
struct Method {
    declaration: String,
    notes: Vec<String>,
}

/// The parts of every service of the tree.
pub fn of(tree: &Tree<'_>) -> Handlers {
    let names = RequestNames::new(tree.ir, &tree.services);
    let mut parts = Vec::new();
    for sid in &tree.services {
        let svc = tree.ir.service(*sid);
        let base = naming::pascal(&svc.name);
        if events::serves_http(svc) {
            parts.push(operations(tree, &names, svc, &base));
        }
        if !svc.facts.is_empty() {
            parts.push(facts(tree, svc, &base));
        }
        if !svc.subscriptions.is_empty() {
            parts.push(subscriber(tree, svc, &base));
        }
    }
    Handlers { parts }
}

fn operations(tree: &Tree<'_>, names: &RequestNames, svc: &Service, base: &str) -> Part {
    let own = || svc.endpoints.iter().filter(|e| is_operation(e));
    let members = own()
        .map(|ep| Member {
            code: method_name(ep),
            contract: ep.name.clone(),
        })
        .collect();
    let class = format!("{base}Service");
    part(
        tree,
        svc,
        (PartKind::Operations, &class, base),
        members,
        |fc| {
            let ctx = fc.rt("RequestContext");
            own()
                .map(|ep| Method {
                    declaration: signature(fc, ep, &names.get(svc.id, &ep.name), &ctx),
                    notes: operation_notes(tree.ir, svc, ep),
                })
                .collect()
        },
    )
}

fn facts(tree: &Tree<'_>, svc: &Service, base: &str) -> Part {
    let members = svc
        .facts
        .iter()
        .zip(endpoint::loader_names(svc))
        .map(|(f, code)| Member {
            code,
            contract: f.name.clone(),
        })
        .collect();
    let class = endpoint::loaders_name(base);
    part(tree, svc, (PartKind::Facts, &class, base), members, |fc| {
        loader_signatures(fc, svc)
            .into_iter()
            .zip(&svc.facts)
            .map(|(declaration, f)| Method {
                declaration,
                notes: vec![format!(
                    "Loads the fact `{}`; an empty `Optional` when there is none.",
                    f.name
                )],
            })
            .collect()
    })
}

fn subscriber(tree: &Tree<'_>, svc: &Service, base: &str) -> Part {
    let codes = events::handler_names(svc);
    let mut members = event_members(svc, str::to_string);
    for (m, code) in members.iter_mut().zip(codes) {
        m.code = code;
    }
    let class = format!("{base}EventHandlers");
    part(tree, svc, (PartKind::Events, &class, base), members, |fc| {
        events::handler_signatures(fc, svc)
            .into_iter()
            .map(|declaration| Method {
                declaration,
                notes: Vec::new(),
            })
            .collect()
    })
}

/// The part and its stub: `<Interface>Impl` in the package `<base package>.app`.
fn part(
    tree: &Tree<'_>,
    svc: &Service,
    (kind, type_name, base): (PartKind, &str, &str),
    members: Vec<Member>,
    methods: impl FnOnce(&mut FileCtx<'_, '_>) -> Vec<Method>,
) -> Part {
    let package = format!("{}.app", tree.base);
    let class = format!("{type_name}Impl");
    let mut fc = FileCtx::new(tree, &package, &class);
    let mut w = CodeWriter::new();
    w.line(format!("/** {STUB_HEADER} */"));
    w.line("@SuppressWarnings(\"deprecation\")");
    w.open(format!("public final class {class} implements {type_name}"));
    for (i, (method, member)) in methods(&mut fc).iter().zip(&members).enumerate() {
        if i > 0 {
            w.blank();
        }
        let docs = method.notes.join("\n");
        doc_comment(
            &mut w,
            Some(docs.as_str()).filter(|d| !d.is_empty()),
            &[],
            None,
        );
        w.line("@Override");
        let head = method.declaration.trim_end_matches(';');
        w.open(format!(
            "public {}",
            head.trim_end_matches(" throws Exception")
        ));
        let message = java_str(&stub_message(&svc.name, &member.contract));
        w.line(format!(
            "throw new UnsupportedOperationException({message});"
        ));
        w.close();
    }
    w.close();
    // The generated types of the service's own package come by one import: requests, facts and
    // the interface. Everything else is imported by name.
    let server = tree.api_package(svc.package, "server");
    let text = fc.finish(&w.finish());
    let text = text.strip_prefix(HEADER).unwrap_or(&text).trim_start();
    let own = format!("package {package};\n");
    let text = text.replacen(&own, &format!("{own}\nimport {server}.*;"), 1);
    Part {
        kind,
        service: svc.name.clone(),
        type_name: type_name.to_string(),
        entry: match kind {
            PartKind::Operations | PartKind::Facts => format!("{base}Handler"),
            PartKind::Events => format!("{base}Subscriber"),
        },
        members,
        stub: Stub {
            path: java_path(&package, &class),
            text,
        },
    }
}
