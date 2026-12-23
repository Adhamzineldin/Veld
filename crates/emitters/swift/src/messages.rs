//! Message catalogs (`spec/platform.md` section 22): the texts by language, and the message key of
//! every rule the local check can report.

use std::collections::BTreeMap;

use veld_codegen::{CodeWriter, GenDiagnostic};
use veld_ir::PackageId;

use crate::tree::Tree;
use crate::util::swift_str;

/// The key of each invariant and derived field of the output, by rule id.
fn keys(tree: &Tree<'_>) -> BTreeMap<String, String> {
    let ids = tree.decls.iter().flat_map(|d| {
        let d = tree.ir.decl(*d);
        let rules = d.rules().iter().map(|r| r.id.clone());
        rules.chain(d.fields().iter().filter_map(|f| f.derived_id.clone()))
    });
    ids.filter_map(|id| tree.ir.violation_key(&id, None).map(|key| (id, key)))
        .collect()
}

/// Writes the catalogs of a package into its namespace. Nothing for a package without any.
pub fn write_catalogs(
    w: &mut CodeWriter,
    tree: &Tree<'_>,
    package: PackageId,
    diags: &mut Vec<GenDiagnostic>,
) {
    let catalogs = &tree.ir.package(package).messages;
    if catalogs.is_empty() {
        return;
    }
    for id in &tree.decls {
        let d = tree.ir.decl(*id);
        if d.package == package && matches!(tree.short_name(*id), "messages" | "messageKeys") {
            let mut diag = GenDiagnostic::new(
                "E0801",
                format!(
                    "the constant `{}` clashes with the message catalogs of its package",
                    d.name
                ),
            );
            diag.origin = Some(d.origin.clone());
            diags.push(diag);
        }
    }
    w.blank();
    w.line(
        "/// The message catalogs: language, then message key, then text. `Catalogs` reads them.",
    );
    w.line("public static let messages: [String: [String: String]] = [")
        .indent();
    for (tag, texts) in catalogs {
        w.line(format!("{}: [", swift_str(tag))).indent();
        for (key, text) in texts {
            w.line(format!("{}: {},", swift_str(key), swift_str(text)));
        }
        w.dedent().line("],");
    }
    w.dedent().line("]");
    w.blank();
    w.line("/// The message key of every rule, by rule id.");
    let keys = keys(tree);
    if keys.is_empty() {
        w.line("public static let messageKeys: [String: String] = [:]");
        return;
    }
    w.line("public static let messageKeys: [String: String] = [")
        .indent();
    for (id, key) in keys {
        w.line(format!("{}: {},", swift_str(&id), swift_str(&key)));
    }
    w.dedent().line("]");
}
