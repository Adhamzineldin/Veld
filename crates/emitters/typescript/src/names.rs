//! Names that a declaration of the contract shares with something the generator emits itself.
//!
//! The barrel of a target re-exports every module with `export *`, and a module imports the
//! declarations it uses, so two exports of one name anywhere in a tree are an error in the
//! generated code: `export * ... has already exported a member named ...`, or an import that
//! conflicts with a local declaration. The check reads what the emitted modules export, so it
//! holds for every name the generator makes, now and later.

use std::collections::{BTreeMap, BTreeSet};

use veld_codegen::names::{Declared, clashes};
use veld_codegen::{FileSet, GenDiagnostic};
use veld_ir::DeclKind;

use crate::tree::Tree;
use crate::util::type_name;

/// The runtime modules are imported as a namespace (`veld.X`), so what they export never clashes.
const RUNTIME_DIR: &str = "runtime/";

/// `E0801` for each declaration of `tree` that a module of the tree other than its own also
/// exports. `skip` are directory prefixes of the output that belong to another tree (the
/// consumed clients of a server).
#[must_use]
pub fn check(tree: &Tree<'_>, files: &FileSet, skip: &[&str]) -> Vec<GenDiagnostic> {
    check_as("typescript", tree, files, skip)
}

/// [`check`] for a generator that reuses the TypeScript client tree: `generator` is the name the
/// message gives to the one that emits the clashing type.
#[must_use]
pub fn check_as(
    generator: &str,
    tree: &Tree<'_>,
    files: &FileSet,
    skip: &[&str],
) -> Vec<GenDiagnostic> {
    let declared: Vec<Declared<'_>> = tree
        .decls()
        .iter()
        .map(|id| tree.ir.decl(*id))
        // A constant is not a type: its name is its own business (`Constants`, `MAX`).
        .filter(|d| !matches!(d.kind, DeclKind::Const(_)))
        .map(|d| Declared {
            decl: d,
            name: type_name(d),
            file: format!("{}.ts", tree.decl_module(d)),
        })
        .collect();
    let mut emitted: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (path, bytes) in files.iter() {
        let in_scope = path.starts_with(&tree.root)
            && !path.starts_with(&format!("{}{RUNTIME_DIR}", tree.root))
            && !skip.iter().any(|s| path.starts_with(s));
        if !in_scope || !(path.ends_with(".ts") || path.ends_with(".tsx")) {
            continue;
        }
        for name in exported_names(&String::from_utf8_lossy(bytes)) {
            emitted.entry(name).or_default().insert(path.to_string());
        }
    }
    clashes(generator, &declared, &emitted)
}

/// The names a module declares at its top level with `export`: its interfaces, types, classes,
/// functions, constants and enums. The generator writes them at column 0.
#[must_use]
pub fn exported_names(text: &str) -> BTreeSet<String> {
    const KEYWORDS: [&str; 8] = [
        "interface",
        "type",
        "class",
        "function",
        "const",
        "let",
        "var",
        "enum",
    ];
    let mut out = BTreeSet::new();
    for line in text.lines() {
        let Some(mut rest) = line.strip_prefix("export ") else {
            continue;
        };
        for modifier in ["declare ", "abstract ", "async "] {
            rest = rest.strip_prefix(modifier).unwrap_or(rest);
        }
        let Some(after) = KEYWORDS
            .iter()
            .find_map(|k| rest.strip_prefix(k).and_then(|r| r.strip_prefix(' ')))
        else {
            continue;
        };
        let ident: String = after
            .chars()
            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
            .collect();
        if !ident.is_empty() {
            out.insert(ident);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_declarations_of_a_module() {
        let text = "import { A } from './a';\nexport interface HoldRequest {\n  id: string;\n}\nexport type Id = string;\nexport const Status = {} as const;\nexport async function run() {}\nexport abstract class Base {}\nexport type { Z } from './z';\nexport * from './b';\n  export const nested = 1;\n";
        let names: Vec<String> = exported_names(text).into_iter().collect();
        assert_eq!(names, ["Base", "HoldRequest", "Id", "Status", "run"]);
    }
}
