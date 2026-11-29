//! Message catalogs (`spec/platform.md` section 22, `spec/targets/rust.md` section 19.3).
//!
//! A tree whose services belong to a member with catalogs gets `<package>/veld_messages.rs`: the
//! catalogs as data, sorted, the `messageKey` of every rule id of the tree (from `Ir::violation_key`),
//! and in a server the key of each `forbid` that has a message. No key is built from an id in
//! generated code.

use std::collections::{BTreeMap, BTreeSet};

use veld_codegen::{CodeWriter, FileSet, GenDiagnostic};
use veld_ir::message_keys::FIXED;
use veld_ir::{DeclId, Ir, PackageId, PolicyEffect, ServiceId};

use crate::tree::Tree;
use crate::util::{HEADER, add_file, lit};

/// The module of the data of a package.
pub const MODULE: &str = "veld_messages";

/// The packages of the tree's services that have catalogs.
#[must_use]
pub fn packages(tree: &Tree<'_>) -> Vec<PackageId> {
    tree.packages()
        .into_iter()
        .filter(|p| !tree.ir.package(*p).messages.is_empty())
        .collect()
}

/// Whether the main tree of a crate has a member with catalogs.
#[must_use]
pub fn uses(tree: &Tree<'_>) -> bool {
    !packages(tree).is_empty()
}

/// The path of the catalogs of a service's package, when it has any.
#[must_use]
pub fn catalogs_path(tree: &Tree<'_>, package: PackageId) -> Option<String> {
    (!tree.ir.package(package).messages.is_empty()).then(|| {
        format!(
            "{}::{}::{MODULE}::CATALOGS",
            tree.root,
            tree.pkg_mod(package)
        )
    })
}

/// Every rule id a violation of the tree can carry: the invariants of the declarations, the
/// computed fields, the tenant rules, and the statements, guards and policies of the endpoints.
fn rule_ids(tree: &Tree<'_>) -> BTreeSet<String> {
    let ir = tree.ir;
    let mut ids = BTreeSet::new();
    let decls: Vec<DeclId> = tree.decls().to_vec();
    for id in decls {
        let d = ir.decl(id);
        ids.extend(d.rules().iter().map(|r| r.id.clone()));
        for f in d.fields() {
            ids.extend(f.derived_id.clone());
            ids.extend(f.tenant_id.clone());
        }
    }
    for sid in &tree.services {
        for ep in &ir.service(*sid).endpoints {
            let rules = &ep.rules;
            ids.extend(rules.requires.iter().map(|r| r.id.clone()));
            ids.extend(rules.ensures.iter().map(|r| r.id.clone()));
            ids.extend(rules.transition.iter().map(|t| t.id.clone()));
            ids.extend(rules.version.iter().map(|v| v.id.clone()));
            ids.extend(
                rules
                    .allows
                    .iter()
                    .filter_map(|a| ir.policies.get(a.policy.index()))
                    .map(|p| p.id.clone()),
            );
        }
    }
    ids
}

/// The `messageKey` of each rule id of the tree, sorted by id.
fn keys(ir: &Ir, tree: &Tree<'_>) -> Vec<(String, String)> {
    rule_ids(tree)
        .into_iter()
        .filter_map(|id| ir.violation_key(&id, None).map(|key| (id, key)))
        .collect()
}

/// The key of every `forbid` that has a message, by policy id and message: a denial has the text of
/// the first `forbid` that was true.
fn denials(ir: &Ir, tree: &Tree<'_>) -> Vec<(String, String, String)> {
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    for sid in &tree.services {
        for ep in &ir.service(*sid).endpoints {
            seen.extend(ep.rules.allows.iter().map(|a| a.policy.index()));
        }
    }
    let mut out = Vec::new();
    for i in seen {
        let Some(p) = ir.policies.get(i) else {
            continue;
        };
        let forbids = p
            .clauses
            .iter()
            .filter(|c| c.effect == PolicyEffect::Forbid);
        for (n, c) in forbids.enumerate() {
            let Some(message) = &c.message else {
                continue;
            };
            if let Some(key) = ir.violation_key(&p.id, Some(n + 1))
                && !out
                    .iter()
                    .any(|(id, m, _): &(String, String, String)| *id == p.id && m == message)
            {
                out.push((p.id.clone(), message.clone(), key));
            }
        }
    }
    out.sort();
    out
}

fn write_package(w: &mut CodeWriter, ir: &Ir, tree: &Tree<'_>, package: PackageId, server: bool) {
    w.line(format!(
        "//! The message catalogs of the package `{}` (`spec/platform.md` section 22) and the `messageKey` of its rules.",
        ir.package(package).name
    ));
    w.blank();
    w.line("use crate::veld;");
    w.blank();
    w.line("/// The catalogs (language tag as the file is named, then key and text), the key of every rule by");
    w.line("/// rule id, the key of each `forbid` with a message and the four fixed keys.");
    w.open("pub static CATALOGS: veld::messages::Catalogs = veld::messages::Catalogs");
    w.line("languages: &[");
    for (tag, entries) in &ir.package(package).messages {
        w.line(format!("    ({}, &[", lit(tag)));
        for (key, text) in entries {
            w.line(format!("        ({}, {}),", lit(key), lit(text)));
        }
        w.line("    ]),");
    }
    w.line("],");
    w.line("keys: &[");
    for (id, key) in keys(ir, tree) {
        w.line(format!("    ({}, {}),", lit(&id), lit(&key)));
    }
    w.line("],");
    w.line("denials: &[");
    if server {
        for (id, message, key) in denials(ir, tree) {
            w.line(format!(
                "    ({}, {}, {}),",
                lit(&id),
                lit(&message),
                lit(&key)
            ));
        }
    }
    w.line("],");
    let fixed: Vec<String> = FIXED.iter().map(|k| lit(k)).collect();
    w.line(format!("fixed: [{}],", fixed.join(", ")));
    w.close_with("};");
}

/// Emits `<dir>/<package>/veld_messages.rs` for every package with catalogs and registers the module
/// with the first service of the package.
///
/// # Errors
/// A generator diagnostic when a file cannot be added.
pub fn emit(
    files: &mut FileSet,
    tree: &Tree<'_>,
    server: bool,
    mods: &mut BTreeMap<ServiceId, Vec<String>>,
) -> Result<(), Vec<GenDiagnostic>> {
    for package in packages(tree) {
        let mut w = CodeWriter::with_unit("    ");
        write_package(&mut w, tree.ir, tree, package, server);
        add_file(
            files,
            &format!("{}/{}/{MODULE}.rs", tree.dir, tree.pkg_mod(package)),
            format!("{HEADER}\n\n{}", w.finish()),
        )?;
        if let Some(first) = tree
            .services
            .iter()
            .find(|s| tree.ir.service(**s).package == package)
        {
            mods.entry(*first).or_default().push(MODULE.to_string());
        }
    }
    Ok(())
}
