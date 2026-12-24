//! Where the contracts of a project are when its `veld.toml` has a mistake and no longer says it.
//!
//! They may be inside another project, and a rename there would leave the uses behind that the
//! broken one has. Refusing every rename while some config of a window is broken would be safe and
//! useless, so this looks for what the project needs and does not have:
//!
//! - its other contracts import from a module of another package that is not there;
//! - the snapshot of its last generation lists a package that is not there.
//!
//! A directory of another project that has such a module, with such a name in it, is taken for the
//! lost one. When there is none, no contract outside of that project names anything in it, so a
//! rename that edits all of its uses is complete.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use veld_compiler::syntax::ast;
use veld_ir::{Ir, PackageKind};

use crate::places::is_within;
use crate::uri::path_key;

/// The snapshot that `veld generate` writes beside the root `veld.toml` (`spec/config.md`). It is
/// committed, so it also tells about a project that nobody has opened in this window before.
const SNAPSHOT: &str = "veld.lock.ir.json";

/// Contracts by the keys of their paths.
pub(crate) type Contracts<'a> = BTreeMap<&'a str, &'a ast::File>;

/// A package of contracts that a project needs, as far as it is known.
#[derive(Debug, Clone, Default)]
pub(crate) struct Needed {
    /// Names that its modules declare, by the end of the key of the file: `/orders/money.veld`.
    modules: BTreeMap<String, BTreeSet<String>>,
    /// The key of the contract that imports from it, which is in another package.
    importer: Option<String>,
}

impl Needed {
    fn insert(&mut self, file: &str, name: &str) {
        let end = path_key(Path::new(&format!("/{file}")));
        self.modules.entry(end).or_default().insert(name.to_owned());
    }

    /// The directories where one of its modules is.
    fn directories<'a>(&self, contracts: &Contracts<'a>) -> BTreeSet<&'a str> {
        let mut found = BTreeSet::new();
        for (key, file) in contracts {
            let ends = self
                .modules
                .iter()
                .filter(|(_, names)| declares(file, names));
            found.extend(ends.filter_map(|(end, _)| key.strip_suffix(end.as_str())));
        }
        found
    }

    /// Whether all of it is in one directory of `contracts`.
    fn is_in(&self, contracts: &Contracts<'_>) -> bool {
        let has = |dir: &str, end: &str, names| {
            let file = contracts.get(format!("{dir}{end}").as_str());
            file.is_some_and(|f| declares(f, names))
        };
        self.directories(contracts).iter().any(|dir| {
            let importer = self.importer.as_deref();
            !importer.is_some_and(|key| is_within(key, dir))
                && self.modules.iter().all(|(end, names)| has(dir, end, names))
        })
    }
}

/// Whether one of `names` is declared in `file`.
fn declares(file: &ast::File, names: &BTreeSet<String>) -> bool {
    let decls = file.decls.iter().map(|d| &d.name().name);
    let mut all = decls.chain(file.policies.iter().map(|p| &p.name.name));
    all.any(|name| names.contains(name))
}

/// The packages in the snapshot beside the `veld.toml` in `root`. None when there is no snapshot
/// that can be read.
pub(crate) fn snapshot(root: &Path) -> Vec<Needed> {
    let text = fs::read_to_string(root.join(SNAPSHOT)).ok();
    let Some(ir) = text.and_then(|t| serde_json::from_str::<Ir>(&t).ok()) else {
        return Vec::new();
    };
    let is_member = |kind| matches!(kind, PackageKind::Service | PackageKind::Library);
    let members = ir.packages.iter().filter(|p| is_member(p.kind));
    let mut packages: BTreeMap<_, Needed> = members.map(|p| (p.id, Needed::default())).collect();
    let decls = ir.decls.iter().map(|d| (d.package, &d.origin, &d.name));
    let services = ir.services.iter().map(|s| (s.package, &s.origin, &s.name));
    for (package, origin, name) in decls.chain(services) {
        if let Some(needed) = packages.get_mut(&package) {
            needed.insert(&origin.file, name);
        }
    }
    packages.into_values().collect()
}

/// What the contract `key` imports from other packages of its workspace. A module of its own
/// package is below a directory around it, and a registry package is no directory at all.
fn imported(key: &str, file: &ast::File) -> Vec<Needed> {
    let is_member = |package: &ast::Ident| !package.name.starts_with('@');
    let uses = file.uses.iter();
    let uses = uses.filter(|u| u.package.as_ref().is_some_and(is_member));
    let needed = |u: &ast::Use| {
        let file = format!("{}.veld", u.module_path().replace('.', "/"));
        let mut needed = Needed {
            importer: Some(key.to_owned()),
            ..Needed::default()
        };
        for import in &u.imports {
            needed.insert(&file, &import.name.name);
        }
        needed
    };
    uses.map(needed).collect()
}

/// The keys of the directories in `others` that have what a project needs and has not itself:
/// what its contracts `own` import, and the packages of its `snapshot`.
pub(crate) fn lost_directories(
    snapshot: &[Needed],
    own: &Contracts<'_>,
    others: &Contracts<'_>,
) -> Vec<String> {
    let imported = own.iter().flat_map(|(key, file)| imported(key, file));
    let needed = imported.chain(snapshot.iter().cloned());
    let lost = needed.filter(|n| !n.is_in(own));
    let found: BTreeSet<&str> = lost.flat_map(|n| n.directories(others)).collect();
    found.into_iter().map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use veld_compiler::FileId;
    use veld_compiler::syntax::parser;

    const MONEY: &str = "model Money {\n  n: int\n}\n";
    const USER: &str = "use lib:pay.money.{Money}\nmodel B {\n  m: Money\n}\n";

    /// The lost directories of a project with the contracts `own`, beside the contracts `others`.
    fn lost(snapshot: &[Needed], own: &[(&str, &str)], others: &[(&str, &str)]) -> Vec<String> {
        let parsed = |files: &[(&str, &str)]| -> Vec<(String, ast::File)> {
            let parse = |text: &str| parser::parse(text, FileId(0)).file;
            files
                .iter()
                .map(|(k, t)| ((*k).to_owned(), parse(t)))
                .collect()
        };
        let (own, others) = (parsed(own), parsed(others));
        let by_key = |files| -> Contracts<'_> {
            let files: &[(String, ast::File)] = files;
            files.iter().map(|(k, f)| (k.as_str(), f)).collect()
        };
        lost_directories(snapshot, &by_key(&own), &by_key(&others))
    }

    #[test]
    fn the_module_of_an_import_tells_the_directory() {
        let one = [("/w/one/pay/money.veld", MONEY)];
        assert_eq!(lost(&[], &[("/w/app/b.veld", USER)], &one), ["/w/one"]);
        for (file, text) in [
            ("/w/one/pay/money.veld", "model Coin {\n  n: int\n}\n"),
            ("/w/one/money.veld", MONEY),
            ("/w/one/repay/money.veld", MONEY),
        ] {
            let found = lost(&[], &[("/w/app/b.veld", USER)], &[(file, text)]);
            assert_eq!(found, [""; 0], "{file} {text}");
        }
    }

    #[test]
    fn an_import_that_names_no_other_member_tells_nothing() {
        let one = [("/w/one/pay/money.veld", MONEY)];
        for package in ["", "@acme/lib:"] {
            let text = USER.replace("lib:", package);
            assert_eq!(lost(&[], &[("/w/app/b.veld", &text)], &one), [""; 0]);
        }
    }

    #[test]
    fn a_module_that_the_project_has_is_not_lost() {
        let one = [("/w/one/pay/money.veld", MONEY)];
        let user = ("/w/two/app/b.veld", USER);
        let library = [user, ("/w/two/lib/pay/money.veld", MONEY)];
        assert_eq!(lost(&[], &library, &one), [""; 0]);
        // The one beside the import is in the same package, and the import names another.
        let same = [user, ("/w/two/app/pay/money.veld", MONEY)];
        assert_eq!(lost(&[], &same, &one), ["/w/one"]);
    }

    #[test]
    fn a_package_of_the_snapshot_is_there_when_all_its_modules_are_in_one_directory() {
        let mut library = Needed::default();
        library.insert("pay/money.veld", "Money");
        library.insert("coins.veld", "Coin");
        let coins = "model Coin {\n  n: int\n}\n";
        let one = [
            ("/w/one/pay/money.veld", MONEY),
            ("/w/one/coins.veld", coins),
        ];
        let here = [
            ("/w/lib/pay/money.veld", MONEY),
            ("/w/lib/coins.veld", coins),
        ];
        let apart = [
            ("/w/lib/pay/money.veld", MONEY),
            ("/w/app/coins.veld", coins),
        ];
        let snapshot = [library];
        assert_eq!(lost(&snapshot, &here, &one), [""; 0]);
        assert_eq!(lost(&snapshot, &apart, &one), ["/w/one"]);
        assert_eq!(lost(&snapshot, &[], &[("/w/x.veld", coins)]), [""; 0]);
    }
}
