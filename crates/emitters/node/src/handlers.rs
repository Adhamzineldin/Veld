//! What a Node application writes (`veld_codegen::handlers`): one object per generated interface.
//! TypeScript types the members from the interface, so a stub needs no signature.

use veld_codegen::handlers::{
    Handlers, Member, Part, PartKind, STUB_HEADER, Stub, event_members, operation_notes,
    stub_message,
};
use veld_codegen::{CodeWriter, naming};
use veld_emit_typescript::tree::Tree;
use veld_emit_typescript::util::{doc_comment, method_key, ts_str};
use veld_ir::{AuthKind, Service};

use crate::{events, rules, sagas};

/// The parts of every service of the tree. `package` is the npm name of the generated package.
pub fn of(tree: &Tree<'_>, package: &str) -> Handlers {
    let mut parts = Vec::new();
    for sid in &tree.services {
        let svc = tree.ir.service(*sid);
        let name = naming::pascal(&svc.name);
        if events::serves_http(svc) {
            parts.push(operations(tree, svc, &name, package));
        }
        if !svc.facts.is_empty() {
            parts.push(facts(svc, &name, package));
        }
        if !svc.subscriptions.is_empty() {
            let members = event_members(svc, method_key);
            let type_name = format!("{name}EventHandlers");
            let entry = format!("subscribe{name}Events");
            let notes = |_: &str| Vec::new();
            parts.push(part(
                PartKind::Events,
                svc,
                (type_name, entry),
                members,
                package,
                &notes,
            ));
        }
    }
    Handlers { parts }
}

fn operations(tree: &Tree<'_>, svc: &Service, name: &str, package: &str) -> Part {
    // A saga endpoint has no method: the orchestrator answers it.
    let own = || svc.endpoints.iter().filter(|ep| !sagas::is_saga(ep));
    let members = own()
        .map(|ep| Member {
            code: method_key(&ep.name),
            contract: ep.name.clone(),
        })
        .collect();
    let notes = |contract: &str| {
        own()
            .find(|ep| ep.name == contract)
            .map(|ep| {
                let mut notes = operation_notes(tree.ir, svc, ep);
                if let Some(p) = svc
                    .principal
                    .as_ref()
                    .filter(|_| ep.auth.kind != AuthKind::None)
                {
                    let ty = &tree.ir.decl(p.decl).name;
                    notes.push(format!("The caller is `ctx.principal as {ty}`."));
                }
                notes
            })
            .unwrap_or_default()
    };
    let names = (format!("{name}Service"), format!("create{name}Handler"));
    part(PartKind::Operations, svc, names, members, package, &notes)
}

fn facts(svc: &Service, name: &str, package: &str) -> Part {
    let members = svc
        .facts
        .iter()
        .map(|f| Member {
            code: method_key(&f.name),
            contract: f.name.clone(),
        })
        .collect();
    let names = (rules::loaders_name(name), format!("create{name}Handler"));
    let notes = |fact: &str| {
        vec![format!(
            "Loads the fact `{fact}` by its key, the first argument; `undefined` when there is none."
        )]
    };
    part(PartKind::Facts, svc, names, members, package, &notes)
}

/// The part and its stub: an exported constant of the interface's type.
fn part(
    kind: PartKind,
    svc: &Service,
    (type_name, entry): (String, String),
    members: Vec<Member>,
    package: &str,
    notes: &dyn Fn(&str) -> Vec<String>,
) -> Part {
    let mut w = CodeWriter::new();
    w.line(format!("// {STUB_HEADER}"));
    w.line(format!(
        "import type {{ {type_name} }} from {};",
        ts_str(package)
    ));
    w.blank();
    w.open(format!(
        "export const {}: {type_name} =",
        naming::camel(&type_name)
    ));
    for m in &members {
        let docs = notes(&m.contract).join("\n");
        doc_comment(&mut w, Some(docs.as_str()).filter(|d| !d.is_empty()), None);
        w.open(format!("async {}()", m.code));
        let message = stub_message(&svc.name, &m.contract);
        w.line(format!("throw new Error({});", ts_str(&message)));
        w.close_with("},");
    }
    w.close_with("};");
    Part {
        kind,
        service: svc.name.clone(),
        stub: Stub {
            path: format!("{}.ts", naming::kebab(&type_name)),
            text: w.finish(),
        },
        type_name,
        entry,
        members,
    }
}
