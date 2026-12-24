//! Where the projects of a window are: which project a `veld.toml` belongs to, and the
//! directories that project reads. Paths are compared by their keys (`path_key`), which are made
//! once: a window can have thousands of files and each one is looked up on every change.

use std::fs;
use std::path::{Path, PathBuf};

use veld_project::config::{self, CONFIG_FILE};

use crate::uri::path_key;
use crate::workspace::is_searched;

/// How deep below a folder a `veld.toml` is looked for.
const MAX_DEPTH: usize = 6;

/// Reads a file that may be open and unsaved. `None` leaves it to the disk.
pub(crate) type Read<'a> = &'a dyn Fn(&Path) -> Option<String>;

/// The directory of a project or of loose files.
#[derive(Debug)]
pub(crate) struct Place {
    pub root: PathBuf,
    /// The key of `root`.
    pub key: String,
    /// The keys of the directories it reads contracts and catalogs from. None for loose files.
    pub reads: Vec<String>,
}

impl Place {
    pub fn new(root: PathBuf, reads: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            key: dir_key(&root),
            reads: reads.into_iter().map(|dir| dir_key(&dir)).collect(),
            root,
        }
    }

    /// The project a `veld.toml` belongs to.
    pub fn of_config(path: &Path, read: Read<'_>) -> Self {
        if let Ok(project) = config::load_with(path, read) {
            let messages = project.packages.iter().filter_map(|p| p.messages.as_ref());
            let messages: Vec<PathBuf> = messages.map(|m| m.dir.clone()).collect();
            let contracts = project.packages.iter().map(|p| p.root.clone());
            return Self::new(project.root, contracts.chain(messages));
        }
        let dir = path.parent().unwrap_or(path);
        let around = workspace_around(dir, read);
        // A mistake in a member is shown in its workspace, which it breaks as well. A workspace
        // that is fine does not know the member, and the error is about the file itself.
        let unlisted = config::load_with(&around.join(CONFIG_FILE), read).is_ok();
        let root = if unlisted { dir.to_path_buf() } else { around };
        Self::new(root, contracts_named(path, read))
    }

    /// Adds what another `veld.toml` of the same project reads. They differ only when the project
    /// has a mistake, because then each file speaks for itself.
    pub fn join(&mut self, other: Self) {
        if self.reads != other.reads {
            self.reads.extend(other.reads);
            self.reads.sort();
            self.reads.dedup();
        }
    }
}

/// The key of a directory, without a slash at its end.
fn dir_key(dir: &Path) -> String {
    path_key(dir).trim_end_matches('/').to_owned()
}

/// Whether the path with the key `path` is the directory with the key `dir`, or below it.
pub(crate) fn is_within(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The keys of the directories that a search for the loose files of `place` leaves to the others.
pub(crate) fn taken(place: &Place, others: &[&Place]) -> Vec<String> {
    let reads = || others.iter().flat_map(|p| &p.reads);
    if reads().any(|dir| is_within(&place.key, dir)) {
        return vec![place.key.clone()];
    }
    let roots = others.iter().map(|p| &p.key);
    roots.chain(reads()).cloned().collect()
}

/// The contracts directory that the text of a config with a mistake names. The text need not be
/// TOML, because this is also asked while somebody types in it: without an answer, contracts
/// beside the project would belong to nobody, or to another project alone, until it is mended.
/// The default directory needs no answer, it is inside of the project.
fn contracts_named(path: &Path, read: Read<'_>) -> Option<PathBuf> {
    let text = read(path).or_else(|| fs::read_to_string(path).ok())?;
    let value = text.lines().find_map(|line| {
        let rest = line.trim_start().strip_prefix("contracts")?;
        rest.trim_start().strip_prefix('=')
    })?;
    let value = value.split('#').next()?.trim().trim_matches(['"', '\'']);
    Some(config::normalize(&path.parent()?.join(value)))
}

/// The workspace a config with a mistake is shown in: the nearest `[workspace]` around it, else
/// its own directory.
fn workspace_around(dir: &Path, read: Read<'_>) -> PathBuf {
    let is_workspace = |dir: &&Path| {
        let config = dir.join(CONFIG_FILE);
        let text = read(&config).or_else(|| fs::read_to_string(&config).ok());
        text.is_some_and(|t| t.lines().any(|l| l.trim_start().starts_with("[workspace]")))
    };
    dir.ancestors()
        .find(is_workspace)
        .unwrap_or(dir)
        .to_path_buf()
}

pub(crate) fn is_config(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == CONFIG_FILE)
}

/// Every `veld.toml` in a folder and below it.
pub(crate) fn configs_below(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    search(folder, 0, &mut found);
    found
}

fn search(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let config = dir.join(CONFIG_FILE);
    if config.is_file() {
        out.push(config);
    }
    if depth == MAX_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        // Links are not followed.
        if e.file_type().is_ok_and(|t| t.is_dir()) && is_searched(&e.file_name()) {
            search(&e.path(), depth + 1, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The contracts directory of a config with this text, below its parent directory.
    fn named(text: &str) -> Option<String> {
        let read = |_: &Path| Some(text.to_owned());
        let dir = contracts_named(Path::new("/w/app/veld.toml"), &read)?;
        Some(path_key(&dir))
    }

    #[test]
    fn the_contracts_of_a_config_with_a_mistake_are_known() {
        let shared = Some("/w/shared".to_owned());
        assert_eq!(named("[servic]\ncontracts = \"../shared\"\n"), shared);
        assert_eq!(named("contracts='../shared' # ours\n"), shared);
        // While it is typed.
        assert_eq!(named("[service\n  contracts = \"../shared\n"), shared);
        assert_eq!(named("contracts = \n"), Some("/w/app".to_owned()));
        assert_eq!(named("[service]\ncontracts-dir = \"x\"\nname = 1\n"), None);
    }

    #[test]
    fn a_directory_is_not_within_one_that_its_name_starts_with() {
        assert!(is_within("/a/b", "/a/b"));
        assert!(is_within("/a/b/c.veld", "/a/b"));
        assert!(!is_within("/a/bc", "/a/b"));
    }
}
