//! Names that cannot be told apart in Kotlin: refused with `E0801` instead of generated.

use std::collections::BTreeMap;

use veld_codegen::GenDiagnostic;
use veld_codegen::names::kind_word;
use veld_ir::{Decl, DeclKind, PackageId};

use crate::client::{Requests, class_name};
use crate::names::{constant, quoted};
use crate::tree::Tree;

/// The file of the functions or constants of a package; `_` when a declaration has the name.
#[must_use]
pub fn file_name(tree: &Tree<'_>, package: PackageId, name: &str) -> String {
    let taken = tree.decls.iter().any(|id| {
        let d = tree.ir.decl(*id);
        d.package == package && d.name.eq_ignore_ascii_case(name)
    });
    if taken {
        format!("{name}_")
    } else {
        name.to_string()
    }
}

/// The name a declaration has in Kotlin.
fn kotlin_name(d: &Decl) -> String {
    match d.kind {
        DeclKind::Const(_) => constant(&d.name),
        DeclKind::Model(_)
        | DeclKind::Enum(_)
        | DeclKind::Error(_)
        | DeclKind::Union(_)
        | DeclKind::Event(_) => d.name.clone(),
    }
}

/// Whether the class of a declaration holds another class with its name.
fn inside_itself(d: &Decl) -> bool {
    match d.kind {
        DeclKind::Model(_) | DeclKind::Enum(_) | DeclKind::Union(_) => d.name == "Companion",
        DeclKind::Error(_) => d.name == "Companion" || d.name == "Data",
        DeclKind::Const(_) | DeclKind::Event(_) => false,
    }
}

/// The class whose source and class files a file system without case takes for those of `d`.
fn one_file<'a>(files: &'a BTreeMap<(PackageId, String), String>, d: &Decl) -> Option<&'a String> {
    if matches!(d.kind, DeclKind::Const(_)) {
        return None;
    }
    files.get(&(d.package, d.name.to_lowercase()))
}

fn refuse(d: &Decl, why: &str) -> GenDiagnostic {
    let kind = kind_word(d);
    let mut diag = GenDiagnostic::new(
        "E0801",
        format!(
            "{kind} `{}` {why}, so the generated Kotlin would not build; rename the {kind}",
            d.name
        ),
    );
    diag.origin = Some(d.origin.clone());
    diag
}

/// Every clash of the tree.
pub fn check(tree: &Tree<'_>, requests: &Requests) -> Result<(), Vec<GenDiagnostic>> {
    // The classes of the clients, by package.
    let mut emitted: BTreeMap<(PackageId, String), String> = BTreeMap::new();
    for svc in tree.services.iter().map(|s| tree.ir.service(*s)) {
        let class = class_name(svc);
        for name in requests.of(svc).into_iter().chain([class.clone()]) {
            emitted.insert((svc.package, name), class.clone());
        }
    }
    let mut problems = Vec::new();
    let mut declared: BTreeMap<(PackageId, String), &Decl> = BTreeMap::new();
    let mut files: BTreeMap<(PackageId, String), String> = emitted
        .iter()
        .map(|((package, name), _)| ((*package, name.to_lowercase()), name.clone()))
        .collect();
    for d in tree.decls.iter().map(|id| tree.ir.decl(*id)) {
        let key = (d.package, kotlin_name(d));
        if quoted(&key.1) != key.1 {
            problems.push(refuse(d, "is a keyword of Kotlin"));
        } else if inside_itself(d) {
            problems.push(refuse(d, "has the name of a class inside its own class"));
        } else if let Some(class) = emitted.get(&key) {
            let why = format!("has the name of a class of the generated `{class}`");
            problems.push(refuse(d, &why));
        } else if let Some(other) = declared.get(&key) {
            let why = format!(
                "has the same Kotlin name as `{}` in the same package",
                other.qualified
            );
            problems.push(refuse(d, &why));
        } else if let Some(other) = one_file(&files, d) {
            let why = format!(
                "differs from `{other}` only in case, and their files are one on Windows and macOS"
            );
            problems.push(refuse(d, &why));
        }
        if !matches!(d.kind, DeclKind::Const(_)) {
            files.insert((d.package, d.name.to_lowercase()), d.name.clone());
        }
        declared.insert(key, d);
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}
