//! The independent projects of an editor window. A window has any number of folders, a folder
//! any number of projects, and each project is analysed by itself: its packages, its config and
//! its problems never mix with the ones of another.
//!
//! A project is a `veld.toml` that is not a member of another one: above a folder, below it or
//! around an open file. The `.veld` files of a folder without one are one loose project, and open
//! files outside of all of these are another.
//!
//! A contract belongs to the project that reads its directory, which need not be inside the
//! project (`spec/workspace.md` section 8), else to the innermost project around it. Several
//! projects may read one directory. Each is told what changes there and each reports what it
//! finds, but such a file is not renamed in, because a rename sees one project.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use lsp_types::{Diagnostic, Uri};
use veld_compiler::FileId;
use veld_project::config::{self, CONFIG_FILE};

use crate::diag;
use crate::uri::{path_key, uri_to_path};
use crate::workspace::{Analysis, Workspace, is_searched};

/// How deep below a folder a `veld.toml` is looked for.
const MAX_DEPTH: usize = 6;

#[derive(Debug)]
struct Document {
    path: PathBuf,
    text: String,
    version: i32,
}

#[derive(Debug)]
struct Project {
    /// `None` for the open files outside of every folder and project.
    root: Option<PathBuf>,
    /// The directories it reads contracts and catalogs from. None for loose files.
    reads: Vec<PathBuf>,
    ws: Workspace,
    analysis: Option<Analysis>,
    dirty: bool,
}

/// Where a project was found.
#[derive(Debug)]
struct Place {
    root: PathBuf,
    reads: Vec<PathBuf>,
}

#[derive(Debug, Default)]
pub struct Projects {
    folders: Vec<PathBuf>,
    documents: BTreeMap<String, Document>,
    projects: Vec<Project>,
    /// Every `veld.toml` that was found, and those of them found only around an open file.
    configs: BTreeSet<String>,
    visited: BTreeSet<String>,
    /// A folder or a `veld.toml` came, went or changed: find the projects again.
    moved: bool,
}

impl Projects {
    #[must_use]
    pub fn new(folders: Vec<PathBuf>) -> Self {
        Self {
            folders,
            moved: true,
            ..Self::default()
        }
    }

    pub fn change_folders(&mut self, added: Vec<PathBuf>, removed: &[PathBuf]) {
        let gone: Vec<String> = removed.iter().map(|p| path_key(p)).collect();
        self.folders.retain(|f| !gone.contains(&path_key(f)));
        self.folders.extend(added);
        self.moved = true;
    }

    /// An editor opened a file or changed it.
    pub fn open(&mut self, path: &Path, version: i32, text: String) {
        let known = self.documents.contains_key(&path_key(path));
        let readers = self.readers(path);
        // The first file of a project that is too deep, or outside, brings the project with it.
        if is_config(path) || readers.is_empty() || (!known && self.is_undiscovered(path)) {
            self.moved = true;
        }
        for i in readers {
            if let Some(p) = self.projects.get_mut(i) {
                p.ws.open(path, text.clone());
                p.dirty = true;
            }
        }
        let document = Document {
            path: path.to_path_buf(),
            text,
            version,
        };
        self.documents.insert(path_key(path), document);
    }

    pub fn close(&mut self, path: &Path) {
        self.documents.remove(&path_key(path));
        let config = config::find_config(path).ok();
        let visited = config.is_some_and(|c| self.visited.contains(&path_key(&c)));
        // The project of its last open file leaves with it, and so does a file without one.
        self.moved |= visited || is_config(path);
        for i in self.readers(path) {
            if let Some(p) = self.projects.get_mut(i) {
                self.moved |= p.root.is_none();
                p.ws.close(path);
                p.dirty = true;
            }
        }
    }

    /// Whether the nearest `veld.toml` around a file was not found below or above a folder.
    fn is_undiscovered(&self, path: &Path) -> bool {
        let config = config::find_config(path).ok();
        config.is_some_and(|c| !self.configs.contains(&path_key(&c)))
    }

    /// Files changed on the disk.
    pub fn disk_changed(&mut self, paths: &[PathBuf]) {
        self.moved |= paths.iter().any(|p| is_config(p));
        for p in &mut self.projects {
            p.dirty = true;
        }
    }

    /// The version of an open file.
    #[must_use]
    pub fn version(&self, path: &Path) -> Option<i32> {
        self.documents.get(&path_key(path)).map(|d| d.version)
    }

    /// Analyses again what changed, and says whether anything did. A panic inside the compiler
    /// must not take the editor session down: the previous analysis stays in place.
    pub fn refresh(&mut self) -> bool {
        if self.moved {
            self.moved = false;
            self.find_projects();
        }
        let mut changed = false;
        for p in &mut self.projects {
            if !p.dirty && p.analysis.is_some() {
                continue;
            }
            p.dirty = false;
            let prev = p.analysis.as_ref().map(|a| &a.sigs);
            if let Ok(a) = catch_unwind(AssertUnwindSafe(|| p.ws.analyze(prev))) {
                p.analysis = Some(a);
                changed = true;
            }
        }
        if changed {
            self.mark_shared();
        }
        changed
    }

    /// Tells each analysis which of its files another project has as well.
    fn mark_shared(&mut self) {
        let mut seen = BTreeSet::new();
        let mut shared = BTreeSet::new();
        for a in self.projects.iter().filter_map(|p| p.analysis.as_ref()) {
            for key in a.file_keys().filter(|k| !seen.insert((*k).clone())) {
                shared.insert(key.clone());
            }
        }
        for a in self.projects.iter_mut().filter_map(|p| p.analysis.as_mut()) {
            a.mark_shared(&shared);
        }
    }

    /// The analysis of the project a file belongs to, and the file in it.
    #[must_use]
    pub fn locate(&self, path: &Path) -> Option<(&Analysis, FileId)> {
        let a = self.projects.get(self.owner(path)?)?.analysis.as_ref()?;
        Some((a, a.file_for(path)?))
    }

    /// The analyses with a test for the files each one speaks for.
    pub fn analyses(&self) -> impl Iterator<Item = (&Analysis, impl Fn(&Uri) -> bool)> {
        let analysed = self.projects.iter().enumerate();
        analysed.filter_map(move |(i, p)| {
            let owns = move |uri: &Uri| {
                uri_to_path(uri).is_some_and(|path| self.owner(&path).is_none_or(|o| o == i))
            };
            Some((p.analysis.as_ref()?, owns))
        })
    }

    /// The problems of every file; files without one have an empty list. A file that several
    /// projects read has the problems of each, and those they agree on once.
    #[must_use]
    pub fn diagnostics(&self) -> BTreeMap<Uri, Vec<Diagnostic>> {
        let mut out: BTreeMap<Uri, Vec<Diagnostic>> = BTreeMap::new();
        for (i, p) in self.projects.iter().enumerate() {
            let speaks_for = |uri: &Uri| {
                uri_to_path(uri).is_some_and(|path| {
                    let readers = self.readers(&path);
                    readers.is_empty() || readers.contains(&i)
                })
            };
            let found = p.analysis.iter().flat_map(diag::all);
            for (uri, diagnostics) in found.filter(|(uri, _)| speaks_for(uri)) {
                let list = out.entry(uri).or_default();
                for d in diagnostics {
                    if !list.contains(&d) {
                        list.push(d);
                    }
                }
            }
        }
        out
    }

    /// The project that answers for a file.
    fn owner(&self, path: &Path) -> Option<usize> {
        self.readers(path).into_iter().next()
    }

    /// The projects a file is part of: every one that reads its directory, the closest first,
    /// else the innermost one around it, else the one that was given the open file.
    fn readers(&self, path: &Path) -> Vec<usize> {
        let mut reading = Vec::new();
        if !is_config(path) {
            reading = self.around(path, |p| p.reads.iter().collect());
        }
        if reading.is_empty() {
            reading = self.around(path, |p| p.root.iter().collect());
            reading.truncate(1);
        }
        if reading.is_empty() {
            let has = |p: &Project| p.root.is_none() && p.ws.buffer_text(path).is_some();
            reading.extend(self.projects.iter().position(has));
        }
        reading
    }

    /// The projects with a directory that holds `path`, the innermost directory first.
    fn around(&self, path: &Path, dirs: impl Fn(&Project) -> Vec<&PathBuf>) -> Vec<usize> {
        let depth = |p: &Project| {
            let around = dirs(p).into_iter().filter(|d| is_within(path, d));
            around.map(|d| path_key(d).len()).max()
        };
        let projects = self.projects.iter().enumerate();
        let mut found: Vec<_> = projects.filter_map(|(i, p)| Some((depth(p)?, i))).collect();
        found.sort_by_key(|(depth, i)| (Reverse(*depth), *i));
        found.into_iter().map(|(_, i)| i).collect()
    }

    /// Finds the projects and gives each open file to its own.
    fn find_projects(&mut self) {
        let places = self.places();
        let mut before = std::mem::take(&mut self.projects);
        for (i, place) in places.iter().enumerate() {
            let root = &place.root;
            let others = places.iter().enumerate().filter(|(j, _)| *j != i);
            let others: Vec<&Place> = others.map(|(_, p)| p).collect();
            let same = |p: &Project| p.root.as_deref().map(path_key) == Some(path_key(root));
            // Its last analysis supplies signatures while the contract has errors.
            let known = before.iter().position(same).map(|i| before.swap_remove(i));
            self.projects.push(Project {
                root: Some(root.clone()),
                reads: place.reads.clone(),
                ws: Workspace::new(Some(root.clone())).without(taken(root, &others)),
                analysis: known.and_then(|p| p.analysis),
                dirty: true,
            });
        }
        let mut outside = Workspace::new(None);
        let mut any_outside = false;
        for d in self.documents.values() {
            let readers = self.readers(&d.path);
            if readers.is_empty() {
                any_outside = true;
                outside.open(&d.path, d.text.clone());
            }
            for i in readers {
                if let Some(p) = self.projects.get_mut(i) {
                    p.ws.open(&d.path, d.text.clone());
                }
            }
        }
        if any_outside {
            self.projects.push(Project {
                root: None,
                reads: Vec::new(),
                ws: outside,
                analysis: None,
                dirty: true,
            });
        }
    }

    /// Every `veld.toml` above and below the folders and around the open files.
    fn find_configs(&mut self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for folder in &self.folders {
            found.extend(config::find_config(folder));
            configs_below(folder, 0, &mut found);
        }
        self.configs = found.iter().map(|c| path_key(c)).collect();
        self.visited.clear();
        for d in self.documents.values() {
            let Ok(config) = config::find_config(&d.path) else {
                continue;
            };
            if self.configs.insert(path_key(&config)) {
                self.visited.insert(path_key(&config));
                found.push(config);
            }
        }
        found.sort_by_key(|c| (c.components().count(), path_key(c)));
        found.dedup_by_key(|c| path_key(c));
        found
    }

    /// The place of every project, outer ones first, then the folders with loose files.
    fn places(&mut self) -> Vec<Place> {
        let configs = self.find_configs();
        let read = |p: &Path| self.documents.get(&path_key(p)).map(|d| d.text.clone());
        let mut places: Vec<Place> = Vec::new();
        for path in configs {
            let place = place_of(&path, &read);
            if !places
                .iter()
                .any(|p| path_key(&p.root) == path_key(&place.root))
            {
                places.push(place);
            }
        }
        let mut folders = self.folders.clone();
        folders.sort_by_key(|f| f.components().count());
        for folder in folders {
            if !places.iter().any(|p| is_within(&folder, &p.root)) {
                places.push(Place {
                    root: folder,
                    reads: Vec::new(),
                });
            }
        }
        places
    }
}

/// The project a `veld.toml` belongs to.
fn place_of(path: &Path, read: &impl Fn(&Path) -> Option<String>) -> Place {
    if let Ok(project) = config::load_with(path, read) {
        let messages = project.packages.iter().filter_map(|p| p.messages.as_ref());
        let messages: Vec<PathBuf> = messages.map(|m| m.dir.clone()).collect();
        let contracts = project.packages.iter().map(|p| p.root.clone());
        return Place {
            reads: contracts.chain(messages).collect(),
            root: project.root,
        };
    }
    let dir = path.parent().unwrap_or(path);
    let around = workspace_around(dir, read);
    // A mistake in a member is shown in its workspace, which it breaks as well. A workspace that
    // is fine does not know the member, and the error is about the file itself.
    let unlisted = config::load_with(&around.join(CONFIG_FILE), read).is_ok();
    Place {
        root: if unlisted { dir.to_path_buf() } else { around },
        reads: Vec::new(),
    }
}

/// The directories that a search for the loose files of `root` leaves to the other projects.
fn taken(root: &Path, others: &[&Place]) -> Vec<PathBuf> {
    let reads = || others.iter().flat_map(|p| &p.reads);
    if reads().any(|dir| is_within(root, dir)) {
        return vec![root.to_path_buf()];
    }
    let roots = others.iter().map(|p| &p.root);
    roots.chain(reads()).cloned().collect()
}

/// The workspace a config with a mistake is shown in: the nearest `[workspace]` around it, else
/// its own directory.
fn workspace_around(dir: &Path, read: &impl Fn(&Path) -> Option<String>) -> PathBuf {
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

fn is_config(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == CONFIG_FILE)
}

/// Whether `path` is `dir` or below it.
fn is_within(path: &Path, dir: &Path) -> bool {
    let (path, dir) = (path_key(path), path_key(dir));
    let dir = dir.trim_end_matches('/');
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn configs_below(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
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
            configs_below(&e.path(), depth + 1, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::{self, RenameError};

    const LIBRARY: &str = "[service]\nname = \"s\"\ncontracts = \".\"\n";

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    /// The projects of `folders` as paths relative to `base`.
    fn found(base: &Path, folders: &[&str]) -> Vec<String> {
        let folders = folders.iter().map(|f| base.join(f)).collect();
        let mut p = Projects::new(folders);
        p.refresh();
        let base = path_key(base);
        let roots = p.projects.iter().map(|p| match &p.root {
            Some(r) => path_key(r)[base.len()..].trim_matches('/').to_owned(),
            None => "(outside)".to_owned(),
        });
        roots.collect()
    }

    #[test]
    fn a_project_is_a_config_that_is_not_a_member() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = "[workspace]\nname = \"w\"\nmembers = [\"app\", \"iam\"]\n";
        write(
            tmp.path(),
            &[
                ("repo/shop/veld.toml", workspace),
                ("repo/shop/app/veld.toml", LIBRARY),
                (
                    "repo/shop/iam/veld.toml",
                    &LIBRARY.replace("\"s\"", "\"i\""),
                ),
                ("repo/shop/tools/own/veld.toml", LIBRARY),
                ("repo/node_modules/x/veld.toml", LIBRARY),
                ("repo/notes/loose.veld", "model Loose {\n  id: uuid\n}\n"),
            ],
        );
        // A config in a workspace that does not list it is an error of its own (`E0710`). The
        // folder itself has the loose files.
        assert_eq!(
            found(tmp.path(), &["repo"]),
            ["repo/shop", "repo/shop/tools/own", "repo"]
        );
        // Two members of one workspace opened as folders are one project.
        assert_eq!(
            found(tmp.path(), &["repo/shop/app", "repo/shop/iam"]),
            ["repo/shop"]
        );
        // A folder inside another one adds nothing.
        assert_eq!(
            found(tmp.path(), &["repo/notes", "repo"]),
            found(tmp.path(), &["repo"])
        );
        // A member with a mistake stays with its workspace.
        write(tmp.path(), &[("repo/shop/app/veld.toml", "[servic]\n")]);
        assert_eq!(found(tmp.path(), &["repo/shop/app"]), ["repo/shop"]);
    }

    #[test]
    fn a_file_belongs_to_the_innermost_project() {
        let tmp = tempfile::tempdir().unwrap();
        let model = "model Loose {\n  id: uuid\n}\n";
        write(
            tmp.path(),
            &[
                ("outer/loose.veld", model),
                ("outer/inner/veld.toml", LIBRARY),
                ("outer/inner/a.veld", model),
                ("outer/inner_not/b.veld", "model Other {\n  id: uuid\n}\n"),
            ],
        );
        let mut p = Projects::new(vec![tmp.path().join("outer")]);
        p.refresh();
        let root_of = |path: &str| {
            let (a, file) = p.locate(&tmp.path().join(path)).unwrap();
            (
                a.config_path.is_some(),
                a.index.file(file).unwrap().package.clone(),
            )
        };
        assert_eq!(root_of("outer/inner/a.veld"), (true, "s".to_owned()));
        assert!(!root_of("outer/loose.veld").0);
        assert!(!root_of("outer/inner_not/b.veld").0);
        // One `Loose` in each project: no clash, and each file is reported once.
        let problems: Vec<Diagnostic> = p.diagnostics().into_values().flatten().collect();
        assert!(
            problems.iter().all(|d| d.message.contains("never used")),
            "{problems:?}"
        );
    }

    #[test]
    fn a_file_without_a_folder_finds_its_project() {
        let tmp = tempfile::tempdir().unwrap();
        let (used, user) = (
            "model A {\n  id: uuid\n}\n",
            "use a.{A}\nmodel B {\n  a: A\n}\n",
        );
        write(
            tmp.path(),
            &[
                ("p/veld.toml", LIBRARY),
                ("p/a.veld", used),
                ("p/b.veld", user),
            ],
        );
        let mut p = Projects::new(Vec::new());
        let path = tmp.path().join("p/b.veld");
        p.open(&path, 1, user.to_owned());
        p.refresh();
        let (a, _) = p.locate(&path).unwrap();
        assert!(
            !a.has_errors(),
            "the import is found: {:?}",
            a.index.diagnostics
        );
        // One that is in no project is still served, and forgotten when it is closed.
        let alone = tmp.path().join("alone.veld");
        p.open(&alone, 1, used.to_owned());
        p.refresh();
        assert!(p.locate(&alone).is_some());
        p.close(&alone);
        p.refresh();
        assert!(p.locate(&alone).is_none());
    }

    const QUIET: &str = "[lint]\nunused-model = \"off\"\nmissing-description = \"off\"\n";
    const MONEY: &str = "model Money {\n  n: int\n}\n";

    /// A workspace in `name` whose library is the directory `shared` beside it.
    fn with_shared_library(root: &Path, name: &str) {
        let workspace =
            format!("[workspace]\nname = \"{name}\"\nmembers = [\"app\", \"lib\"]\n{QUIET}");
        let library = "[library]\nname = \"common\"\ncontracts = \"../../shared\"\n";
        let user = "use common:money.{Money}\nmodel A {\n  m: Money\n}\n";
        write(
            &root.join(name),
            &[
                ("veld.toml", &workspace),
                ("lib/veld.toml", library),
                ("app/veld.toml", LIBRARY),
                ("app/a.veld", user),
            ],
        );
        write(root, &[("shared/money.veld", MONEY)]);
    }

    /// The problems of a window as `file: code`.
    fn problems(p: &Projects) -> Vec<String> {
        let code = |d: &Diagnostic| match &d.code {
            Some(lsp_types::NumberOrString::String(code)) => code.clone(),
            Some(lsp_types::NumberOrString::Number(_)) | None => String::new(),
        };
        let of_file = |(uri, found): (Uri, Vec<Diagnostic>)| -> Vec<String> {
            let path = uri_to_path(&uri).unwrap();
            let dir = path.parent().unwrap().file_name().unwrap();
            let place = Path::new(dir).join(path.file_name().unwrap());
            let place = place.to_string_lossy().replace('\\', "/");
            found
                .iter()
                .map(|d| format!("{place}: {}", code(d)))
                .collect()
        };
        p.diagnostics().into_iter().flat_map(of_file).collect()
    }

    /// The number of edits of a rename of `Money` at its declaration.
    fn rename_money(p: &Projects, shared: &Path) -> Result<usize, RenameError> {
        let (a, file) = p.locate(shared).unwrap();
        let edit = nav::rename(a, file, 6, "Cash")?;
        Ok(edit.changes.unwrap().values().map(Vec::len).sum())
    }

    #[test]
    fn contracts_beside_a_project_belong_to_it() {
        let tmp = tempfile::tempdir().unwrap();
        with_shared_library(tmp.path(), "backend");
        // The folder is the repository, whose loose files are not the ones of the library.
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        let shared = tmp.path().join("shared/money.veld");
        p.open(&shared, 1, MONEY.to_owned());
        p.refresh();
        assert_eq!(problems(&p), [""; 0]);
        let (a, file) = p.locate(&shared).unwrap();
        assert_eq!(a.index.file(file).unwrap().package, "common");
        // The declaration, the import and the field.
        assert_eq!(rename_money(&p, &shared), Ok(3));
        // A new file there is part of it before it is saved.
        let coins = tmp.path().join("shared/coins.veld");
        p.open(
            &coins,
            1,
            "use money.{Money}\nmodel Coin { m: Money }\n".into(),
        );
        p.refresh();
        assert_eq!(problems(&p), [""; 0]);
    }

    #[test]
    fn a_directory_of_two_projects_is_followed_by_both_and_not_renamed_in() {
        let tmp = tempfile::tempdir().unwrap();
        with_shared_library(tmp.path(), "one");
        with_shared_library(tmp.path(), "two");
        let folders = ["one", "two"].map(|f| tmp.path().join(f));
        let mut p = Projects::new(folders.to_vec());
        let shared = tmp.path().join("shared/money.veld");
        p.open(&shared, 1, MONEY.to_owned());
        p.refresh();
        assert_eq!(problems(&p), [""; 0]);
        let refused = RenameError::Shared {
            name: "Money".into(),
            file: "money.veld".into(),
        };
        assert_eq!(rename_money(&p, &shared), Err(refused));
        // Both see the unsaved text, and an error in it is reported once.
        p.open(&shared, 2, "model Cash {\n  n: Nope\n}\n".into());
        p.refresh();
        assert_eq!(
            problems(&p),
            [
                "app/a.veld: E0205",
                "shared/money.veld: E0205",
                "app/a.veld: E0205"
            ]
        );
    }

    #[test]
    fn an_outside_project_leaves_with_its_last_open_file() {
        let tmp = tempfile::tempdir().unwrap();
        let broken = "model X {\n  a: Nope\n}\n";
        write(
            tmp.path(),
            &[
                ("work/veld.toml", LIBRARY),
                ("other/veld.toml", LIBRARY),
                ("other/x.veld", broken),
                ("other/y.veld", &broken.replace('X', "Y")),
            ],
        );
        let mut p = Projects::new(vec![tmp.path().join("work")]);
        let files = ["other/x.veld", "other/y.veld"].map(|f| tmp.path().join(f));
        for f in &files {
            p.open(f, 1, fs::read_to_string(f).unwrap());
        }
        p.refresh();
        let both = ["other/x.veld: E0205", "other/y.veld: E0205"];
        assert_eq!(problems(&p), both);
        p.close(&files[0]);
        p.refresh();
        assert_eq!(problems(&p), both, "its project still has an open file");
        p.close(&files[1]);
        assert!(p.refresh());
        assert_eq!(problems(&p), [""; 0]);
    }

    #[test]
    fn an_open_file_brings_a_project_the_search_does_not_find() {
        let tmp = tempfile::tempdir().unwrap();
        let (deep, built) = ("a/b/c/d/e/f/g", "build");
        for dir in [deep, built] {
            write(
                &tmp.path().join(dir),
                &[
                    ("veld.toml", &format!("{LIBRARY}{QUIET}")),
                    ("t.veld", "use u.{U}\nmodel T {\n  u: U\n}\n"),
                    ("u.veld", "model U {\n  a: int\n}\n"),
                ],
            );
        }
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        for dir in [deep, built] {
            let file = tmp.path().join(dir).join("t.veld");
            p.open(&file, 1, fs::read_to_string(&file).unwrap());
            p.refresh();
            assert_eq!(problems(&p), [""; 0], "{dir}");
            assert!(p.locate(&file).unwrap().0.config_path.is_some(), "{dir}");
        }
    }

    #[test]
    fn a_member_that_its_workspace_does_not_list_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = "[workspace]\nname = \"w\"\nmembers = [\"app\"]\n";
        write(
            tmp.path(),
            &[
                ("veld.toml", workspace),
                ("app/veld.toml", LIBRARY),
                ("tools/veld.toml", LIBRARY),
                ("tools/t.veld", "use u.{U}\nmodel T {\n  u: U\n}\n"),
                ("tools/u.veld", "model U {\n  a: int\n}\n"),
            ],
        );
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        assert_eq!(problems(&p), ["tools/veld.toml: E0710"]);
        // Listing it is the fix, and it is seen before it is saved.
        let listed = workspace.replace("\"app\"", "\"app\", \"tools\"");
        write(
            tmp.path(),
            &[("tools/veld.toml", &LIBRARY.replace("\"s\"", "\"t\""))],
        );
        p.open(&tmp.path().join("veld.toml"), 1, format!("{listed}{QUIET}"));
        p.refresh();
        assert_eq!(problems(&p), [""; 0]);
    }

    #[test]
    fn typing_outside_of_every_folder_does_not_search_again() {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), &[("work/veld.toml", LIBRARY)]);
        let mut p = Projects::new(vec![tmp.path().join("work")]);
        let alone = tmp.path().join("alone.veld");
        p.open(&alone, 1, "model A { b: Nope }\n".into());
        p.refresh();
        let found = problems(&p);
        assert_eq!(found.len(), 1, "{found:?}");
        p.open(&alone, 2, "model A { b: int }\n".into());
        assert!(!p.moved, "the projects are the same");
        assert!(p.refresh());
        assert_eq!(problems(&p), [""; 0]);
    }

    #[test]
    fn a_new_config_makes_a_project_of_loose_files() {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), &[("a.veld", "model A {\n  id: uuid\n}\n")]);
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        let file = tmp.path().join("a.veld");
        assert!(p.locate(&file).unwrap().0.config_path.is_none());
        write(tmp.path(), &[("veld.toml", LIBRARY)]);
        p.disk_changed(&[tmp.path().join("veld.toml")]);
        assert!(p.refresh());
        assert!(p.locate(&file).unwrap().0.config_path.is_some());
        assert!(!p.refresh(), "nothing changed since");
    }
}
