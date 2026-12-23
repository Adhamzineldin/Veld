//! `Messages.kt`: the message catalogs of a package and the message key of every rule
//! (`spec/platform.md` section 22).

use std::collections::{BTreeMap, BTreeSet};

use veld_codegen::CodeWriter;
use veld_ir::PackageId;

use crate::names::{kdoc, kt_str, segment, unique, writer};
use crate::tree::{FileCtx, Tree};

/// The name of the generated value.
pub const VALUE: &str = "messageCatalogs";
/// The entries one function holds: the JVM limits the size of a method.
const CHUNK: usize = 250;

/// The id of every rule a violation can name.
fn rule_ids<'a>(tree: &Tree<'a>) -> BTreeSet<&'a str> {
    let ir = tree.ir;
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for d in tree.decls.iter().map(|id| ir.decl(*id)) {
        ids.extend(d.rules().iter().map(|r| r.id.as_str()));
        for f in d.fields() {
            ids.extend(f.derived_id.as_deref());
            ids.extend(f.tenant_id.as_deref());
        }
    }
    for rules in tree.endpoints().map(|ep| &ep.rules) {
        ids.extend(rules.requires.iter().map(|r| r.id.as_str()));
        ids.extend(rules.ensures.iter().map(|r| r.id.as_str()));
        ids.extend(rules.transition.iter().map(|t| t.id.as_str()));
        ids.extend(rules.version.iter().map(|v| v.id.as_str()));
        let policies = rules
            .allows
            .iter()
            .filter_map(|a| ir.policies.get(a.policy.index()));
        ids.extend(policies.map(|p| p.id.as_str()));
    }
    ids
}

/// The body of `Messages.kt` of a package.
pub fn emit(fc: &mut FileCtx<'_, '_>, package: PackageId) -> String {
    let tree = fc.tree;
    let catalogs: &BTreeMap<String, BTreeMap<String, String>> = &tree.ir.package(package).messages;
    let keys: Vec<(String, String)> = rule_ids(tree)
        .into_iter()
        .filter_map(|id| Some((id.to_string(), tree.ir.violation_key(id, None)?)))
        .collect();
    let mut functions = vec!["ruleKeys".to_string()];
    functions.extend(
        catalogs
            .keys()
            .map(|tag| format!("texts{}", veld_codegen::naming::pascal(&segment(tag)))),
    );
    let functions = unique(functions);
    let class = fc.rt("MessageCatalogs");
    let mut w = writer();
    kdoc(
        &mut w,
        Some(
            "The texts of the rules in every language of the contract, for a violation found offline.",
        ),
    );
    w.open(format!("public val {VALUE}: {class} by lazy"));
    w.open_with(class, "(");
    w.open_with("messages = mapOf", "(");
    for (tag, function) in catalogs.keys().zip(functions.iter().skip(1)) {
        w.line(format!("{} to {function}(),", kt_str(tag)));
    }
    w.close_with("),");
    w.line("keys = ruleKeys(),");
    w.close_with(")");
    w.close();
    for (texts, function) in catalogs.values().zip(functions.iter().skip(1)) {
        let entries: Vec<(String, String)> = texts.clone().into_iter().collect();
        map(&mut w, fc, function, &entries);
    }
    map(&mut w, fc, "ruleKeys", &keys);
    w.finish()
}

fn map(w: &mut CodeWriter, fc: &mut FileCtx<'_, '_>, name: &str, entries: &[(String, String)]) {
    let ty = format!("{}<{}, {}>", fc.kt("Map"), fc.kt("String"), fc.kt("String"));
    let chunks: Vec<&[(String, String)]> = entries.chunks(CHUNK).collect();
    w.blank();
    if chunks.is_empty() {
        w.line(format!("private fun {name}(): {ty} = emptyMap()"));
        return;
    }
    let part = |i: usize| {
        if chunks.len() == 1 {
            name.to_string()
        } else {
            format!("{name}{i}")
        }
    };
    if chunks.len() > 1 {
        let parts: Vec<String> = (0..chunks.len())
            .map(|i| format!("{}()", part(i)))
            .collect();
        w.line(format!(
            "private fun {name}(): {ty} = {}",
            parts.join(" + ")
        ));
    }
    for (i, chunk) in chunks.iter().enumerate() {
        w.blank();
        w.open_with(format!("private fun {}(): {ty} = mapOf", part(i)), "(");
        for (key, text) in *chunk {
            w.line(format!("{} to {},", kt_str(key), kt_str(text)));
        }
        w.close_with(")");
    }
}
