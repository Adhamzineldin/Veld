//! Names that a declaration of the contract shares with a class the generator emits itself.
//!
//! The classes of a service (`<Endpoint>Request`, `<Service>Service`, `<Service>Hooks`,
//! `<Service>Handler`, `<Service>Client`, ...) live in the `client` and `server` packages next to
//! the files that import the declarations they use. A file that sees two classes of one simple
//! name (its own package's and an import, or two imports) does not compile. The check reads the
//! `package` and `import` lines of the output and refuses a declaration only when some generated
//! file sees it together with another class of its name, so it holds for every name the generator
//! makes and refuses nothing that compiles.

use std::collections::{BTreeMap, BTreeSet};

use veld_codegen::names::{Declared, clashes};
use veld_codegen::{FileSet, GenDiagnostic};
use veld_ir::{DeclKind, PackageKind};

use crate::tree::{Tree, java_path};
use crate::util::type_name;

/// `E0801` for each declaration of `tree` that a generated file sees together with another class
/// of the same simple name.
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
    let seen = Seen::read(files);
    let mut out = Vec::new();
    for d in declared {
        let emitted = seen.clashing(&d);
        out.extend(clashes("java", std::slice::from_ref(&d), &emitted));
    }
    out
}

/// What each generated Java file can name: its package's classes and its imports.
struct Seen {
    /// Per file: the classes it can name, by simple name, with the file that declares each.
    scopes: Vec<BTreeMap<String, BTreeSet<String>>>,
}

impl Seen {
    fn read(files: &FileSet) -> Self {
        let mut classes: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        let mut parsed = Vec::new();
        for (path, bytes) in files.iter() {
            let Some(class) = path
                .rsplit('/')
                .next()
                .and_then(|f| f.strip_suffix(".java"))
            else {
                continue;
            };
            let text = String::from_utf8_lossy(bytes);
            let package = text
                .lines()
                .find_map(|l| l.strip_prefix("package ")?.strip_suffix(';'))
                .unwrap_or("")
                .to_string();
            let imports: Vec<String> = text
                .lines()
                .filter_map(|l| l.strip_prefix("import ")?.strip_suffix(';'))
                .filter(|i| !i.starts_with("static "))
                .map(str::to_string)
                .collect();
            classes
                .entry(package.clone())
                .or_default()
                .insert(class.to_string(), path.to_string());
            parsed.push((package, imports));
        }
        // The file of a fully qualified name, for the classes this output holds.
        let by_fqn: BTreeMap<String, &String> = classes
            .iter()
            .flat_map(|(p, m)| m.iter().map(move |(c, f)| (format!("{p}.{c}"), f)))
            .collect();
        let scopes = parsed
            .iter()
            .map(|(package, imports)| {
                let mut scope: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
                for (class, file) in classes.get(package).into_iter().flatten() {
                    scope.entry(class.clone()).or_default().insert(file.clone());
                }
                for i in imports {
                    if let Some(p) = i.strip_suffix(".*") {
                        for (class, file) in classes.get(p).into_iter().flatten() {
                            scope.entry(class.clone()).or_default().insert(file.clone());
                        }
                    } else if let (Some(file), Some(simple)) = (by_fqn.get(i), i.rsplit('.').next())
                    {
                        scope
                            .entry(simple.to_string())
                            .or_default()
                            .insert((*file).clone());
                    }
                }
                scope
            })
            .collect();
        Self { scopes }
    }

    /// The classes with the name of `d` that some file sees together with `d` itself, by name.
    fn clashing(&self, d: &Declared<'_>) -> BTreeMap<String, BTreeSet<String>> {
        let mut emitted: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for scope in &self.scopes {
            let Some(files) = scope.get(&d.name) else {
                continue;
            };
            if files.contains(&d.file) {
                emitted
                    .entry(d.name.clone())
                    .or_default()
                    .extend(files.iter().filter(|f| **f != d.file).cloned());
            }
        }
        emitted
    }
}
