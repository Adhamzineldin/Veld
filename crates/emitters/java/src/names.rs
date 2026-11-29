//! Names that a declaration of the contract shares with a class the generator emits itself.
//!
//! The classes of a service (`<Endpoint>Request`, `<Service>Service`, `<Service>Hooks`,
//! `<Service>Handler`, `<Service>Client`, ...) live in the `client` and `server` packages next to
//! the files that import the declarations they use. An import of a declaration with the name of a
//! class of its own package shadows that class, so the generated code does not compile. The check
//! reads the classes the output holds in the packages of a tree, so it holds for every name the
//! generator makes.

use std::collections::{BTreeMap, BTreeSet};

use veld_codegen::names::{Declared, clashes};
use veld_codegen::{FileSet, GenDiagnostic};
use veld_ir::{DeclKind, PackageKind};

use crate::tree::{Tree, java_path};
use crate::util::type_name;

/// `E0801` for each declaration of `tree` whose name is also the name of a class of the tree's
/// own packages that is not the declaration's.
#[must_use]
pub fn check(tree: &Tree<'_>, files: &FileSet) -> Vec<GenDiagnostic> {
    let declared: Vec<Declared<'_>> = tree
        .decls()
        .iter()
        .map(|id| tree.ir.decl(*id))
        // The prelude is the generator's own, and `Constants` holds the constants of a package.
        .filter(|d| {
            tree.ir.package(d.package).kind != PackageKind::Prelude
                && !matches!(d.kind, DeclKind::Const(_))
        })
        .map(|d| {
            let name = type_name(d);
            Declared {
                decl: d,
                file: java_path(&tree.decl_package(d), &name),
                name,
            }
        })
        .collect();
    let dirs: Vec<String> = tree
        .packages()
        .into_iter()
        .map(|p| format!("{}/", tree.pkg_package(p).replace('.', "/")))
        .collect();
    let mut emitted: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for path in files.paths() {
        if !dirs.iter().any(|d| path.starts_with(d)) {
            continue;
        }
        let Some(class) = path
            .rsplit('/')
            .next()
            .and_then(|f| f.strip_suffix(".java"))
        else {
            continue;
        };
        emitted
            .entry(class.to_string())
            .or_default()
            .insert(path.to_string());
    }
    clashes("java", &declared, &emitted)
}
