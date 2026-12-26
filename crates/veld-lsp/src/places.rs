//! Where the projects of a window are: which project a `veld.toml` belongs to, and the
//! directories that project reads. Paths are compared by their keys (`path_key`), which are made
//! once: a window can have thousands of files and each one is looked up on every change.
//!
//! A `veld.toml` with a mistake does not say what its project reads. The files are still its files,
//! and a rename in them that does not see the project breaks it, so the rest is known in this
//! order: what it read before the mistake, in this window or by the file on the disk, what its
//! strings name, and else that it is not known. Then only the names that it may use are (`mentions`).

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use veld_project::config::{self, CONFIG_FILE, Project};

use crate::uri::dir_key;
use crate::workspace::{is_not_made_yet, is_searched};

/// How deep below a folder a `veld.toml` is looked for.
const MAX_DEPTH: usize = 6;

/// Reads a file that may be open and unsaved. `None` leaves it to the disk.
pub(crate) type Read<'a> = &'a dyn Fn(&Path) -> Option<String>;

/// Directories by their keys.
pub(crate) type Directories = BTreeMap<String, PathBuf>;

fn by_key(dirs: impl IntoIterator<Item = PathBuf>) -> Directories {
    dirs.into_iter().map(|dir| (dir_key(&dir), dir)).collect()
}

/// How sure it is that a project reads [`Place::reads`] and nothing else. Of several, the last one
/// counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Certainty {
    /// Its config says so.
    Stated,
    /// Its config has a mistake, but it is known what the project read before it.
    Remembered,
    /// The file is fine and only the workspace around it does not list it. So it is known what it
    /// reads, but not whose contracts these import from.
    Unlisted,
    /// Its config has a mistake and nothing says what it read before, so it may read more.
    Guessed,
}

/// The projects of many `veld.toml` files. Each one is loaded once: all members of a workspace lead
/// to the same project, and loading it reads the files of all of them.
pub(crate) struct Configs<'a> {
    read: Read<'a>,
    /// The directories that a project reads, by its root file. `None` for one with a mistake.
    loaded: BTreeMap<PathBuf, Option<Directories>>,
    members_read: RefCell<BTreeSet<PathBuf>>,
}

impl<'a> Configs<'a> {
    pub fn new(read: Read<'a>) -> Self {
        Self {
            read,
            loaded: BTreeMap::new(),
            members_read: RefCell::default(),
        }
    }

    /// The directory of the project of the `veld.toml` at `path` and the ones it reads. `None`
    /// when there is a mistake in it.
    pub fn project_of(&mut self, path: &Path) -> Option<(PathBuf, Directories)> {
        let file = config::root_config(path, self.read).ok()?;
        let root = file.parent()?.to_path_buf();
        let read = self.read;
        let members = &self.members_read;
        let reads = self.loaded.entry(file).or_insert_with_key(|file| {
            let project = config::load_with(file, &|path| {
                // These members are selected by the loader, including members whose text
                // later fails to parse. A window opened on one member still depends on them.
                if path != file && path.starts_with(&root) {
                    members.borrow_mut().insert(path.to_path_buf());
                }
                read(path)
            })
            .ok()?;
            // A directory that does not exist is a mistake as well: it is not known what it is.
            let mut contracts = project.packages.iter().map(|p| &p.root);
            if contracts.any(|dir| is_missing(dir)) {
                return None;
            }
            Some(by_key(directories_read(&project)))
        });
        Some((root, reads.clone()?))
    }

    pub fn take_members(&mut self) -> BTreeSet<PathBuf> {
        std::mem::take(self.members_read.get_mut())
    }

    /// The directories that the file at `path` reads, its contracts first. Only its own text is
    /// asked, for a member that the workspace around it does not list: it may leave out its name,
    /// as a member may, and name others of the workspace.
    fn read_alone(&self, path: &Path) -> Option<Vec<PathBuf>> {
        let text = (self.read)(path).or_else(|| fs::read_to_string(path).ok())?;
        let file = config::FileConfig::parse(&text).ok()?;
        let dir = path.parent()?;
        let or_default = |name: Option<String>, default: &str| {
            config::normalize(&dir.join(name.as_deref().unwrap_or(default)))
        };
        let service = file.service.map(|s| {
            let messages = or_default(s.messages, "messages");
            vec![or_default(s.contracts, "contracts"), messages]
        });
        let library = file
            .library
            .map(|l| vec![or_default(l.contracts, "contracts")]);
        // An app and a workspace have no contracts.
        let has_none = file.app.is_some() || file.workspace.is_some();
        service.or(library).or(has_none.then(Vec::new))
    }
}

/// Whether a config names a directory of contracts that is not there.
pub(crate) fn is_missing(contracts: &Path) -> bool {
    !contracts.exists() && !is_not_made_yet(contracts)
}

/// The directory of a project or of loose files.
#[derive(Debug, Clone)]
pub(crate) struct Place {
    pub root: PathBuf,
    /// The key of `root`.
    pub key: String,
    /// The directories it reads contracts and catalogs from. None for loose files.
    pub reads: Directories,
    pub certainty: Certainty,
    /// How many of its configs do not say what they read.
    pub lost: usize,
    /// Whether one names a directory of contracts that is not there. The mistake is in what it
    /// reads now then, and what it read before does not tell that.
    is_misnamed: bool,
}

impl Place {
    pub fn new(root: PathBuf, reads: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            key: dir_key(&root),
            reads: by_key(reads),
            root,
            certainty: Certainty::Stated,
            lost: 0,
            is_misnamed: false,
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
        let stated = configs.read_alone(path);
        let is_stated = stated.is_some();
        // The strings of a config that can be read stand for what their keys say.
        let named = match stated {
            Some(dirs) => (0..).zip(dirs).map(|(i, dir)| (dir, i == 0)).collect(),
            None => directories_named(path, configs.read),
        };
        let mut contracts = named.iter().filter(|(_, is_about)| *is_about);
        let is_misnamed = contracts.any(|(dir, _)| is_missing(dir));
        let certainty = if unlisted && is_stated && !is_misnamed {
            Certainty::Unlisted
        } else {
            Certainty::Guessed
        };
        Self {
            certainty,
            lost: usize::from(!is_stated || is_misnamed),
            is_misnamed,
            ..Self::new(root, named.into_iter().map(|(dir, _)| dir))
        }
    }

    /// Adds what another `veld.toml` of the same project reads. They differ only when the project
    /// has a mistake, because then each file speaks for itself.
    pub fn join(&mut self, other: Self) {
        self.certainty = self.certainty.max(other.certainty);
        self.lost += other.lost;
        self.is_misnamed |= other.is_misnamed;
        self.reads.extend(other.reads);
    }

    /// Adds what its config said before the mistake.
    pub fn remember(&mut self, reads: Directories) {
        if !self.is_misnamed {
            self.certainty = Certainty::Remembered;
        }
        self.reads.extend(reads);
    }

    /// Whether the file with this key is in one of the directories it reads.
    pub fn may_read(&self, file: &str) -> bool {
        self.reads.keys().any(|dir| is_within(file, dir))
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
/// with the loose ones, and the problems of a file are still the ones of its readers.
pub(crate) fn taken(place: &Place, others: &[&Place]) -> Vec<String> {
    let known = |p: &&&Place| p.certainty != Certainty::Guessed;
    let reads = || others.iter().filter(known).flat_map(|p| p.reads.keys());
    if reads().any(|dir| is_within(&place.key, dir)) {
        return vec![place.key.clone()];
    }
    let roots = others.iter().map(|p| &p.key);
    // It is a project of its own, and like any other it reads what it shares.
    let is_own = |dir: &&String| place.certainty == Certainty::Unlisted && place.may_read(dir);
    roots
        .chain(reads())
        .filter(|dir| !is_own(dir))
        .cloned()
        .collect()
}

/// The directories that are taken for the packages of a project with a mistake, the innermost
/// first: those it is known, or may be meant, to read. One that is around the project says nothing
/// about its packages, and what another project reads stays with that one.
pub(crate) fn likely_packages(place: &Place, others: &[&Place]) -> Vec<PathBuf> {
    if !place.is_broken() {
        return Vec::new();
    }
    let known = others.iter().filter(|p| !p.is_broken());
    let known: Vec<&String> = known.flat_map(|p| p.reads.keys()).collect();
    let is_likely =
        |key: &str| !is_within(&place.key, key) && !known.iter().any(|other| is_within(key, other));
    let mut likely: Vec<_> = place.reads.iter().filter(|(k, _)| is_likely(k)).collect();
    likely.sort_by_key(|(key, _)| Reverse(key.len()));
    likely.into_iter().map(|(_, dir)| dir.clone()).collect()
}

/// The keys of a `veld.toml` with a string that is known to be something else than contracts. A
/// member that is excluded is a project of its own.
const OTHER_KEYS: [&str; 7] = [
    "app",
    "base-url",
    "emitter",
    "exclude",
    "framework",
    "name",
    "out",
];

/// The directories that a config with a mistake may read: the default one and those its text
/// names, which are its strings, whatever they stand for. The text need not be TOML, because this
/// is also asked while somebody types in it, and the mistake may be in the key `contracts` itself.
/// A string that is something else names a directory that does not exist. The directory of the
/// config and the ones around it count only where the line is about contracts, because a `"/"`
/// would claim everything. Says of each whether it is about contracts.
fn directories_named(path: &Path, read: Read<'_>) -> Vec<(PathBuf, bool)> {
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let text = read(path).or_else(|| fs::read_to_string(path).ok());
    let mut named = vec![(dir.join("contracts"), false)];
    // Whether the line is in a list that belongs to another key.
    let mut in_other_list = false;
    for line in text.unwrap_or_default().lines() {
        if line.trim_start().starts_with('#') {
            continue;
        }
        let is_about = line.contains("contract");
        let key = line.split_once('=').map(|(key, _)| key.trim());
        let is_other = in_other_list || key.is_some_and(|k| OTHER_KEYS.contains(&k));
        in_other_list = is_other && !line.contains(']') && (in_other_list || line.contains('['));
        // A lost line break puts two keys on one line.
        if is_other && !is_about {
            continue;
        }
        let found = strings(line).into_iter();
        let found = found.map(|s| config::normalize(&dir.join(s)));
        let found = found.filter(|d| is_about || !dir.starts_with(d));
        named.extend(found.map(|d| (d, is_about)));
    }
    named
}

/// What is between quotes in a line. A string ends with the kind of quote it starts with, or with
/// the line. Empty ones are left out.
fn strings(line: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = line;
    while let Some((_, after)) = rest.split_once(['"', '\'']) {
        let quote = if rest[..rest.len() - after.len()].ends_with('"') {
            '"'
        } else {
            '\''
        };
        let (string, next) = after.split_once(quote).unwrap_or((after, ""));
        found.extend(Some(string).filter(|s| !s.trim().is_empty()));
        rest = next;
    }
    found
}

/// The workspace a config with a mistake is shown in: the nearest `[workspace]` around it, else
/// its own directory. The header counts before it is finished, because the mistake may be in it.
fn workspace_around(dir: &Path, read: Read<'_>) -> PathBuf {
    let is_header = |line: &str| {
        let line = line.trim_start();
        let key = line.strip_prefix('[').unwrap_or(line);
        key.starts_with("workspace")
    };
    let is_workspace = |dir: &&Path| {
        let config = dir.join(CONFIG_FILE);
        // One that was deleted may still be open.
        if !config.is_file() {
            return false;
        }
        let text = read(&config).or_else(|| fs::read_to_string(&config).ok());
        text.is_some_and(|t| t.lines().any(is_header))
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

    /// Whether a config in `/w/app` with this text may read a directory.
    fn may_read(text: &str, dir: &str) -> bool {
        let read = |_: &Path| Some(text.to_owned());
        let found = directories_named(Path::new("/w/app/veld.toml"), &read);
        let found: Vec<_> = found.iter().map(|(d, _)| dir_key(d)).collect();
        assert!(found.iter().any(|d| d == "/w/app/contracts"), "{found:?}");
        found.iter().any(|d| d == dir)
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
            "[service]\npath = \"../shared\"\n",
            "name = \"a\" contracts = \"../shared\"\n",
            "app = \"it's\", contracts = '../shared'\n",
            "exclude = [\n  \"tools\"\n[service]\npath = \"../shared\"\n",
            // While it is typed.
            "[service\n  contracts = \"../shared\n",
        ] {
            assert!(may_read(text, "/w/shared"), "{text}");
            assert!(!may_read(text, "/w/app") && !may_read(text, "/w"), "{text}");
        }
        for text in [
            "contracts = \n",
            "app = \"../shared\"\n",
            "out = \"../shared\"\n",
            "exclude = [\"../shared\"]\n",
            "exclude = [\n  \"tools\",\n  \"../shared\",\n]\n",
            "  # contracts = \"../shared\"\n",
        ] {
            assert!(!may_read(text, "/w/shared"), "{text}");
        }
    }

    #[test]
    fn the_likely_packages_of_a_guess_are_not_around_it_nor_known_elsewhere() {
        let place =
            |root: &str, reads: &[&str]| Place::new(root.into(), reads.iter().map(PathBuf::from));
        let reads = ["/w/two", "/w", "/w/two/api", "/w/one/api/v1", "/w/one/x"];
        let mut guess = place("/w/two", &reads);
        let one = place("/w/one", &["/w/one/api"]);
        assert!(likely_packages(&guess, &[&one]).is_empty());
        guess.certainty = Certainty::Guessed;
        let likely = ["/w/two/api", "/w/one/x"].map(PathBuf::from);
        assert_eq!(likely_packages(&guess, &[&one]), likely);
        // What another guess may read is not known to be its own.
        let unsure = Place {
            certainty: Certainty::Guessed,
            ..one
        };
        assert_eq!(likely_packages(&guess, &[&unsure]).len(), 3);
    }

    #[test]
    fn a_string_ends_with_its_own_kind_of_quote() {
        assert_eq!(strings("a = \"../bob's/api\" # 'x'"), ["../bob's/api", "x"]);
        assert_eq!(strings("a = '../x', \"\", \"../open"), ["../x", "../open"]);
        assert_eq!(strings("a = "), [""; 0]);
    }

    #[test]
    fn a_directory_around_a_config_is_read_only_as_contracts() {
        assert!(may_read("contracts = \".\"\n", "/w/app"));
        assert!(may_read("contracts = \"./\"\n", "/w/app"));
        assert!(may_read("[servic]\ncontracts = '..'\n", "/w"));
        for text in ["url = \"..\"\n", "url = \"/\"\n", "url = \".\"\n"] {
            let around = ["/", "/w", "/w/app"];
            assert!(!around.iter().any(|dir| may_read(text, dir)), "{text}");
        }
    }

    #[test]
    fn a_directory_is_not_within_one_that_its_name_starts_with() {
        assert!(is_within("/a/b", "/a/b"));
        assert!(is_within("/a/b/c.veld", "/a/b"));
        assert!(!is_within("/a/bc", "/a/b"));
    }
}
