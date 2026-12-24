//! Where the contracts of a project are when its `veld.toml` has a mistake and no longer says it.
//!
//! They may be inside another project, and a rename there would leave the uses behind that the
//! broken one has. Refusing every rename while some config of a window is broken would be safe and
//! useless, so this looks for what the project needs and does not have:
//!
//! - its other contracts import from a module that is not there;
//! - a step of a saga calls a service that is not there, which needs no import;
//! - the snapshot of its last generation lists a package that is not there.
//!
//! What another project has of that kind is taken for the lost one. When there is none, no
//! contract outside of that project names anything in it, so a rename that edits all of its uses
//! is complete.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::iter;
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

/// Who needs a package, which says where it can be.
#[derive(Debug, Clone, Default)]
enum By {
    /// The project as a whole.
    #[default]
    Snapshot,
    /// The contract with this key, which is in another package.
    Other(String),
    /// The contract with this key, which is in the same package.
    Same(String),
}

/// A package of contracts that a project needs, as far as it is known.
#[derive(Debug, Clone, Default)]
pub(crate) struct Needed {
    /// Names that its modules declare, by the end of the key of the file: `/orders/money.veld`.
    modules: BTreeMap<String, BTreeSet<String>>,
    by: By,
}

impl Needed {
    fn insert(&mut self, file: &str, name: &str) {
        let end = path_key(Path::new(&format!("/{file}")));
        self.modules.entry(end).or_default().insert(name.to_owned());
    }

    /// The directories that can be the one of the package: one of its modules is there.
    fn directories<'a>(&self, contracts: &Contracts<'a>) -> BTreeSet<&'a str> {
        let mut found = BTreeSet::new();
        for (end, names) in &self.modules {
            let ends = contracts
                .iter()
                .filter_map(|(key, file)| Some((key.strip_suffix(end.as_str())?, file)));
            let ends = ends.filter(|(dir, file)| self.can_be_in(dir) && declares(file, names));
            found.extend(ends.map(|(dir, _)| dir));
        }
        found
    }

    fn can_be_in(&self, dir: &str) -> bool {
        match &self.by {
            By::Snapshot => true,
            By::Other(key) => !is_within(key, dir),
            By::Same(key) => is_within(key, dir),
        }
    }

    /// Whether the project has all of it. A module of another package counts only where a config
    /// says that a package is: an old copy in a directory that is no longer read is no proof. One
    /// of the same package is found beside its importer.
    fn is_found(&self, own: &Contracts<'_>, sure: &Contracts<'_>) -> bool {
        match self.by {
            By::Same(_) => self.is_in(own),
            By::Snapshot | By::Other(_) => self.is_in(sure),
        }
    }

    /// Whether all of it is in one directory of `contracts`.
    fn is_in(&self, contracts: &Contracts<'_>) -> bool {
        let has = |dir: &str, end: &str, names| {
            let file = contracts.get(format!("{dir}{end}").as_str());
            file.is_some_and(|f| declares(f, names))
        };
        let mut found = self.directories(contracts).into_iter();
        found.any(|dir| self.modules.iter().all(|(end, names)| has(dir, end, names)))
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

/// What the contract `key` imports. A registry package is no directory of the window.
fn imported(key: &str, file: &ast::File) -> Vec<Needed> {
    let is_registry = |u: &&ast::Use| {
        let package = u.package.as_ref();
        package.is_some_and(|p| p.name.starts_with('@'))
    };
    let needed = |u: &ast::Use| {
        let file = format!("{}.veld", u.module_path().replace('.', "/"));
        let by = if u.package.is_some() {
            By::Other(key.to_owned())
        } else {
            By::Same(key.to_owned())
        };
        let mut needed = Needed {
            by,
            ..Needed::default()
        };
        for import in &u.imports {
            needed.insert(&file, &import.name.name);
        }
        needed
    };
    let uses = file.uses.iter().filter(|u| !is_registry(u));
    uses.map(needed).collect()
}

/// The services that the steps of the sagas in a contract call.
fn called(file: &ast::File) -> impl Iterator<Item = &String> {
    let services = file.decls.iter().filter_map(|d| {
        if let ast::DeclKind::Service(service) = &d.kind {
            Some(service)
        } else {
            None
        }
    });
    let sagas = services.flat_map(|s| s.endpoints.iter().filter_map(|e| e.saga.as_ref()));
    let steps = sagas.flat_map(|saga| &saga.steps);
    let calls = steps.flat_map(|step| iter::once(&step.call).chain(&step.compensate));
    calls.map(|call| &call.service.name)
}

/// What a project needs and has not itself, found in the contracts `others`: the keys of the
/// directories that have what its contracts `own` import and the packages of its `snapshot`, and
/// the keys of the files that have a service its sagas call. `sure` are those of its contracts
/// that it is known to read.
pub(crate) fn lost(
    snapshot: &[Needed],
    own: &Contracts<'_>,
    sure: &Contracts<'_>,
    others: &Contracts<'_>,
) -> BTreeSet<String> {
    let imported = own.iter().flat_map(|(key, file)| imported(key, file));
    let needed = imported.chain(snapshot.iter().cloned());
    let needed = needed.filter(|n| !n.is_found(own, sure));
    let mut found: BTreeSet<&str> = needed.flat_map(|n| n.directories(others)).collect();

    let mut services: BTreeSet<String> = own.values().flat_map(|f| called(f)).cloned().collect();
    services.retain(|name| {
        let name = BTreeSet::from([name.clone()]);
        !sure.values().any(|f| declares(f, &name))
    });
    let has_service = others.iter().filter(|(_, f)| declares(f, &services));
    found.extend(has_service.map(|(key, _)| *key));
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
    /// It is known to read all but those in a directory `old`.
    fn found(snapshot: &[Needed], own: &[(&str, &str)], others: &[(&str, &str)]) -> Vec<String> {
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
        let sure = by_key(&own)
            .into_iter()
            .filter(|(key, _)| !key.contains("/old/"));
        let lost = lost(snapshot, &by_key(&own), &sure.collect(), &by_key(&others));
        lost.into_iter().collect()
    }

    #[test]
    fn the_module_of_an_import_tells_the_directory() {
        let one = [("/w/one/pay/money.veld", MONEY)];
        assert_eq!(found(&[], &[("/w/app/b.veld", USER)], &one), ["/w/one"]);
        for (file, text) in [
            ("/w/one/pay/money.veld", "model Coin {\n  n: int\n}\n"),
            ("/w/one/money.veld", MONEY),
            ("/w/one/repay/money.veld", MONEY),
        ] {
            let all = found(&[], &[("/w/app/b.veld", USER)], &[(file, text)]);
            assert_eq!(all, [""; 0], "{file} {text}");
        }
    }

    #[test]
    fn an_import_from_the_registry_tells_nothing() {
        let one = [("/w/one/pay/money.veld", MONEY)];
        let text = USER.replace("lib:", "@acme/lib:");
        assert_eq!(found(&[], &[("/w/app/b.veld", &text)], &one), [""; 0]);
    }

    #[test]
    fn an_import_from_the_same_package_tells_the_directory_around_both() {
        let user = USER.replace("lib:", "");
        let user = [("/w/orders/b.veld", user.as_str())];
        let money = |key| [(key, MONEY)];
        assert_eq!(found(&[], &user, &money("/w/pay/money.veld")), ["/w"]);
        // It is not in the same package, whatever that is.
        assert_eq!(found(&[], &user, &money("/w/x/pay/money.veld")), [""; 0]);
        let own = [user[0], ("/w/orders/pay/money.veld", MONEY)];
        assert_eq!(found(&[], &own, &money("/w/pay/money.veld")), [""; 0]);
    }

    #[test]
    fn a_saga_tells_the_file_of_a_service() {
        let iam = "service Iam at \"/iam\" {\n  post \"/\" mk()\n  post \"/x\" undo()\n}\n";
        let step = "step x = Pay.take(id: id) compensate Iam.undo(id: id)";
        let app =
            format!("service App at \"/app\" {{\n  saga post \"/\" s() {{\n    {step}\n  }}\n}}\n");
        let app = ("/w/app/b.veld", app.as_str());
        let others = [("/w/one/iam.veld", iam), ("/w/one/money.veld", MONEY)];
        assert_eq!(found(&[], &[app], &others), ["/w/one/iam.veld"]);
        assert_eq!(found(&[], &[app, ("/w/iam/i.veld", iam)], &others), [""; 0]);
    }

    #[test]
    fn a_module_that_the_project_has_is_not_lost() {
        let one = [("/w/one/pay/money.veld", MONEY)];
        let user = ("/w/two/app/b.veld", USER);
        let library = [user, ("/w/two/lib/pay/money.veld", MONEY)];
        assert_eq!(found(&[], &library, &one), [""; 0]);
        // An old copy where no config says that a package is.
        let old = [user, ("/w/two/old/pay/money.veld", MONEY)];
        assert_eq!(found(&[], &old, &one), ["/w/one"]);
        // The one beside the import is in the same package, and the import names another.
        let same = [user, ("/w/two/app/pay/money.veld", MONEY)];
        assert_eq!(found(&[], &same, &one), ["/w/one"]);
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
        assert_eq!(found(&snapshot, &here, &one), [""; 0]);
        assert_eq!(found(&snapshot, &apart, &one), ["/w/one"]);
        assert_eq!(found(&snapshot, &[], &[("/w/x.veld", coins)]), [""; 0]);
    }
}
