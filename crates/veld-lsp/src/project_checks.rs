//! The compiler's checks that need the whole project and not only its contracts: which
//! registry packages a file may import (`E0206`) and the message catalogs (`E1301`, `W1301`,
//! `W1302`). The index leaves them out, so a project that has either is compiled once more, the
//! way `veld check` does it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use veld_compiler::messages::{CatalogFile, Catalogs, MemberCatalogs, compile_with_catalogs};
use veld_compiler::{AccessRules, CompileInput, CompileOutput};
use veld_project::config::{self, Project};

/// What the checks found. The first sources are the ones of the index, with the same ids; the
/// catalogs follow them.
pub struct Checked {
    pub output: CompileOutput,
    /// The catalogs by their name in the sources (`shop/messages/ar.toml`).
    pub paths: BTreeMap<String, PathBuf>,
}

/// Runs the checks, or gives `None` when the project has nothing to check.
///
/// # Errors
/// Says why the lock file or a catalog cannot be read.
pub fn run(
    project: &Project,
    input: &CompileInput,
    prefixes: &BTreeMap<String, String>,
) -> Result<Option<Checked>, String> {
    let (catalogs, paths) = catalogs(project)?;
    if catalogs.is_empty() && project.dependencies.is_empty() {
        return Ok(None);
    }
    let rules = AccessRules {
        allowed: project.registry_access().map_err(|e| e.to_string())?,
    };
    let output = compile_with_catalogs(input, Some(&rules), prefixes, &catalogs);
    Ok(Some(Checked { output, paths }))
}

fn catalogs(project: &Project) -> Result<(Catalogs, BTreeMap<String, PathBuf>), String> {
    let mut catalogs = Catalogs::new();
    let mut paths = BTreeMap::new();
    for pkg in &project.packages {
        let set = config::collect_catalogs(pkg).map_err(|e| e.to_string())?;
        let (Some(set), Some(spec)) = (set, &pkg.messages) else {
            continue;
        };
        for (name, _) in &set.files {
            let source = format!("{}/{}/{name}", pkg.name, set.dir);
            paths.insert(source, spec.dir.join(name));
        }
        let files = set.files.into_iter();
        let files = files
            .map(|(name, text)| CatalogFile { name, text })
            .collect();
        let dir = set.dir;
        catalogs.insert(pkg.name.clone(), MemberCatalogs { dir, files });
    }
    Ok((catalogs, paths))
}
