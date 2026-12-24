//! Where the projects of a window are: which project a `veld.toml` belongs to, and the
//! directories that project reads. Paths are compared by their keys (`path_key`), which are made
//! once: a window can have thousands of files and each one is looked up on every change.
//!
//! A `veld.toml` with a mistake does not say what its project reads. The files are still its files,
//! and a rename in them that does not see the project breaks it, so the rest is known in this
//! order: what it read before the mistake, in this window or by the file on the disk, what its
//! strings name, what it left behind elsewhere (`traces`), and else that it is not known.

use std::collections::BTreeMap;
use std::fs;
use std::iter;
use std::path::{Path, PathBuf};

use veld_project::config::{self, CONFIG_FILE, Project};

use crate::traces::Needed;
use crate::uri::dir_key;
use crate::workspace::is_searched;

/// How deep below a folder a `veld.toml` is looked for.
const MAX_DEPTH: usize = 6;

/// Reads a file that may be open and unsaved. `None` leaves it to the disk.
pub(crate) type Read<'a> = &'a dyn Fn(&Path) -> Option<String>;

/// How sure it is that a project reads [`Place::reads`] and nothing else. Of several, the last one
/// counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Certainty {
    /// Its config says so.
    Stated,
    /// Its config has a mistake. These are what it read before the mistake and what its text names.
    Remembered,
    /// Its config has a mistake and nothing says what it read before, so it may read more.
    Guessed,
}

/// The projects of many `veld.toml` files. Each one is loaded once: all members of a workspace lead
/// to the same project, and loading it reads the files of all of them.
pub(crate) struct Configs<'a> {
    read: Read<'a>,
    /// The keys of the directories that a project reads, by its root file. `None` for one with a
    /// mistake.
    loaded: BTreeMap<PathBuf, Option<Vec<String>>>,
}

impl<'a> Configs<'a> {
    pub fn new(read: Read<'a>) -> Self {
        Self {
            read,
            loaded: BTreeMap::new(),
        }
    }

    /// The directory of the project of the `veld.toml` at `path` and the keys of the ones it
    /// reads. `None` when there is a mistake in it.
    pub fn project_of(&mut self, path: &Path) -> Option<(PathBuf, Vec<String>)> {
        let file = config::root_config(path, self.read).ok()?;
        let root = file.parent()?.to_path_buf();
        let read = self.read;
        let reads = self.loaded.entry(file).or_insert_with_key(|file| {
            let project = config::load_with(file, read).ok()?;
            let reads = directories_read(&project);
            Some(reads.iter().map(|dir| dir_key(dir)).collect())
        });
        Some((root, reads.clone()?))
    }
}

/// The directory of a project or of loose files.
#[derive(Debug, Clone)]
pub(crate) struct Place {
    pub root: PathBuf,
    /// The key of `root`.
    pub key: String,
    /// The keys of the directories it reads contracts and catalogs from. None for loose files.
    pub reads: Vec<String>,
    pub certainty: Certainty,
    /// The packages it had when it was last generated. Only for a guess.
    pub snapshot: Vec<Needed>,
}

impl Place {
    pub fn new(root: PathBuf, reads: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            key: dir_key(&root),
            reads: reads.into_iter().map(|dir| dir_key(&dir)).collect(),
            root,
            certainty: Certainty::Stated,
            snapshot: Vec::new(),
        }
    }

    /// The project a `veld.toml` belongs to.
    pub fn of_config(path: &Path, configs: &mut Configs<'_>) -> Self {
        if let Some((root, reads)) = configs.project_of(path) {
            return Self {
                reads,
                ..Self::new(root, [])
            };
        }
        let dir = path.parent().unwrap_or(path);
        let around = workspace_around(dir, configs.read);
        // A mistake in a member is shown in its workspace, which it breaks as well. A workspace
        // that is fine does not know the member, and the error is about the file itself.
        let unlisted = configs.project_of(&around.join(CONFIG_FILE)).is_some();
        let root = if unlisted { dir.to_path_buf() } else { around };
        Self {
            certainty: Certainty::Guessed,
            ..Self::new(root, directories_named(path, configs.read))
        }
    }

    /// Adds what another `veld.toml` of the same project reads. They differ only when the project
    /// has a mistake, because then each file speaks for itself.
    pub fn join(&mut self, other: Self) {
        self.certainty = self.certainty.max(other.certainty);
        self.add(&other.reads);
    }

    /// Adds what its config said before the mistake.
    pub fn remember(&mut self, reads: &[String]) {
        self.certainty = Certainty::Remembered;
        self.add(reads);
    }

    /// Whether its config has a mistake.
    pub fn is_broken(&self) -> bool {
        self.certainty != Certainty::Stated
    }

    /// Its `veld.toml` for a message, with the directory it is in: a window may have several.
    pub fn config_name(&self) -> String {
        let dir = self.root.file_name().unwrap_or_default();
        format!("{}/{CONFIG_FILE}", dir.to_string_lossy())
    }

    /// Adds directories, by their keys.
    pub fn add(&mut self, reads: &[String]) {
        if self.reads != reads {
            self.reads.extend_from_slice(reads);
            self.reads.sort();
            self.reads.dedup();
        }
    }
}

/// The directories of the contracts and the catalogs of a project.
fn directories_read(project: &Project) -> Vec<PathBuf> {
    let messages = project.packages.iter().filter_map(|p| p.messages.as_ref());
    let messages = messages.map(|m| m.dir.clone());
    let contracts = project.packages.iter().map(|p| p.root.clone());
    contracts.chain(messages).collect()
}

/// Whether the path with the key `path` is the directory with the key `dir`, or below it.
pub(crate) fn is_within(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The keys of the directories that a search for the loose files of `place` leaves to the others.
/// What a guess may read is not left to it, because it does not read it: its contracts are found
/// with the loose ones (`traces`), and the problems of a file are still the ones of its readers.
pub(crate) fn taken(place: &Place, others: &[&Place]) -> Vec<String> {
    let known = |p: &&&Place| p.certainty != Certainty::Guessed;
    let reads = || others.iter().filter(known).flat_map(|p| &p.reads);
    if reads().any(|dir| is_within(&place.key, dir)) {
        return vec![place.key.clone()];
    }
    let roots = others.iter().map(|p| &p.key);
    roots.chain(reads()).cloned().collect()
}

/// The directories that a config with a mistake may read: the default one and those its text
/// names, which are its strings, whatever they stand for. The text need not be TOML, because this
/// is also asked while somebody types in it, and the mistake may be in the key `contracts` itself.
/// A string that is something else names a directory that does not exist. The directories around
/// the config are left out, because a `"/"` would claim everything.
fn directories_named(path: &Path, read: Read<'_>) -> Vec<PathBuf> {
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let text = read(path).or_else(|| fs::read_to_string(path).ok());
    let text = text.unwrap_or_default();
    let strings = text.lines().flat_map(|l| l.split(['"', '\'']).skip(1));
    iter::once("contracts")
        .chain(strings)
        .map(|s| config::normalize(&dir.join(s)))
        .filter(|named| !dir.starts_with(named))
        .collect()
}

/// The workspace a config with a mistake is shown in: the nearest `[workspace]` around it, else
/// its own directory. The header counts before it is finished, because the mistake may be in it.
fn workspace_around(dir: &Path, read: Read<'_>) -> PathBuf {
    let is_workspace = |dir: &&Path| {
        let config = dir.join(CONFIG_FILE);
        let text = read(&config).or_else(|| fs::read_to_string(&config).ok());
        text.is_some_and(|t| t.lines().any(|l| l.trim_start().starts_with("[workspace")))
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

    /// Whether a config in `/w/app` with this text may read `/w/shared`, and nothing around it.
    fn names_shared(text: &str) -> bool {
        let read = |_: &Path| Some(text.to_owned());
        let found = directories_named(Path::new("/w/app/veld.toml"), &read);
        assert!(!found.iter().any(|d| Path::new("/w/app").starts_with(d)));
        assert!(found.iter().any(|d| dir_key(d) == "/w/app/contracts"));
        found.iter().any(|d| dir_key(d) == "/w/shared")
    }

    #[test]
    fn the_directories_of_a_config_with_a_mistake_are_known() {
        for text in [
            "[servic]\ncontracts = \"../shared\"\n",
            "contracts='../shared' # ours\n",
            // The mistake is in the line itself.
            "[service]\ncontract = \"../shared\"\n",
            "[service]\ncontracts = [\"../shared\"]\n",
            "service = { nam = \"it's\", \"contracts\" = \"../shared\" }\n",
            // While it is typed.
            "[service\n  contracts = \"../shared\n",
        ] {
            assert!(names_shared(text), "{text}");
        }
        for text in [
            "contracts = \n",
            "[server]\nbase-url = \"/\"\nout = \"..\"\n",
        ] {
            assert!(!names_shared(text), "{text}");
        }
    }

    #[test]
    fn a_directory_is_not_within_one_that_its_name_starts_with() {
        assert!(is_within("/a/b", "/a/b"));
        assert!(is_within("/a/b/c.veld", "/a/b"));
        assert!(!is_within("/a/bc", "/a/b"));
    }
}
