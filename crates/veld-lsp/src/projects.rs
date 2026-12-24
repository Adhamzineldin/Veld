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
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::slice;

use lsp_types::{Diagnostic, Location, Position, Uri};
use veld_compiler::FileId;
use veld_project::config;

use crate::places::{self, Certainty, Place, is_config, is_within};
use crate::traces::{self, Contracts};
use crate::uri::{path_key, uri_to_path};
use crate::workspace::{Analysis, Workspace};
use crate::{diag, nav};

#[derive(Debug)]
struct Document {
    path: PathBuf,
    text: String,
    version: i32,
}

#[derive(Debug)]
struct Project {
    /// `None` for the open files outside of every folder and project.
    place: Option<Place>,
    ws: Workspace,
    analysis: Option<Analysis>,
    dirty: bool,
}

#[derive(Debug, Default)]
pub struct Projects {
    folders: Vec<PathBuf>,
    documents: BTreeMap<String, Document>,
    projects: Vec<Project>,
    /// Every `veld.toml` that was found, and those of them found only around an open file.
    configs: BTreeSet<String>,
    visited: BTreeSet<String>,
    /// The directories each project, by its key, read when its config was last without a mistake:
    /// in this window, or on the disk when the window was opened with an unsaved one.
    known_reads: BTreeMap<String, Vec<String>>,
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
                self.moved |= p.place.is_none();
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
        // Also when no project is left: the problems of the last one have to go.
        let mut changed = std::mem::take(&mut self.moved);
        if changed {
            self.find_projects();
        }
        for p in &mut self.projects {
            if !p.dirty && p.analysis.is_some() {
                continue;
            }
            p.dirty = false;
            let prev = p.analysis.as_ref();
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

    /// Tells each analysis which of its files another project has as well, or may have because its
    /// config has a mistake.
    fn mark_shared(&mut self) {
        let mut seen = BTreeSet::new();
        let mut shared = BTreeSet::new();
        // A broken project cannot say which of the open files are its own.
        let healthy = self.projects.iter().filter(|p| !p.is_broken());
        for a in healthy.filter_map(|p| p.analysis.as_ref()) {
            for key in a.file_keys() {
                if !seen.insert(key) {
                    shared.insert(key.clone());
                }
            }
        }
        let places = self.projects.iter().filter_map(|p| p.place.as_ref());
        let mut broken: Vec<Place> = places.filter(|p| p.is_broken()).cloned().collect();
        for place in &mut broken {
            if place.certainty == Certainty::Guessed {
                place.add(&self.traced(place));
            }
        }
        for p in &mut self.projects {
            let own = p.place.as_ref().filter(|p| !p.reads.is_empty());
            // What is in the directory of a project is its own: a broken config anywhere in a
            // large window must not stop every rename. One around the project is not anywhere,
            // it may be the workspace that lists it.
            let is_own = |file: &str, guess: &Place| {
                own.is_some_and(|p| is_within(file, &p.key) && !is_within(&p.key, &guess.key))
            };
            let may_read = |p: &&Place, file: &str| {
                p.reads.iter().any(|dir| is_within(file, dir))
                    || (p.certainty == Certainty::Guessed && !is_own(file, p))
            };
            if let Some(a) = &mut p.analysis {
                a.mark_shared(&shared);
                a.mark_unsure(|file| {
                    let config = broken.iter().find(|p| may_read(p, file));
                    config.map(Place::config_name)
                });
            }
        }
    }

    /// The directories of other projects that have the contracts a guess needs and does not have.
    fn traced(&self, guess: &Place) -> Vec<String> {
        let (mut own, mut others) = (Contracts::new(), Contracts::new());
        for p in &self.projects {
            let is_it = p.place.as_ref().is_some_and(|p| p.key == guess.key);
            for (key, file) in p.analysis.iter().flat_map(Analysis::contracts) {
                let is_own = is_it || guess.reads.iter().any(|dir| is_within(key, dir));
                let side = if is_own { &mut own } else { &mut others };
                side.insert(key, file);
            }
        }
        traces::lost_directories(&guess.snapshot, &own, &others)
    }

    /// The analysis of the project a file belongs to, and the file in it.
    #[must_use]
    pub fn locate(&self, path: &Path) -> Option<(&Analysis, FileId)> {
        let a = self.projects.get(self.owner(path)?)?.analysis.as_ref()?;
        Some((a, a.file_for(path)?))
    }

    /// Every use of the name at `at`, in all projects that know it: where the name is declared in
    /// a file of several projects or packages, each of them has uses of its own. `None` for a file
    /// that is not known.
    #[must_use]
    pub fn references(&self, path: &Path, at: Position, with_def: bool) -> Option<Vec<Location>> {
        let (a, file) = self.locate(path)?;
        let offset = |a: &Analysis, file, at| {
            let offset = a.lines(file).map_or(0, |l| l.offset(at));
            u32::try_from(offset).unwrap_or(u32::MAX)
        };
        let is_module = nav::is_module(a, file, offset(a, file, at));
        let mut found = nav::references(a, file, offset(a, file, at), with_def);
        let def = nav::definition(a, file, offset(a, file, at));
        let Some((def, declared_in)) =
            def.and_then(|d| Some((d.range.start, uri_to_path(&d.uri)?)))
        else {
            return Some(found);
        };
        let analyses = self.projects.iter().filter_map(|p| p.analysis.as_ref());
        for (a, file) in analyses.flat_map(|a| a.shared_copies(&declared_in).map(move |f| (a, f))) {
            let uses = if is_module {
                nav::references_to_module(a, file, with_def)
            } else {
                nav::references(a, file, offset(a, file, def), with_def)
            };
            for use_ in uses {
                if !found.contains(&use_) {
                    found.push(use_);
                }
            }
        }
        Some(found)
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
        let key = path_key(path);
        let mut reading = Vec::new();
        if !is_config(path) {
            reading = self.around(&key, |p| &p.reads);
        }
        if reading.is_empty() {
            reading = self.around(&key, |p| slice::from_ref(&p.key));
            reading.truncate(1);
        }
        if reading.is_empty() {
            let has = |p: &Project| p.place.is_none() && p.ws.buffer_text(path).is_some();
            reading.extend(self.projects.iter().position(has));
        }
        reading
    }

    /// The projects with a directory that holds the file `key`, the innermost directory first. Of
    /// two that read the same one, the one without a mistake can answer for it.
    fn around(&self, key: &str, dirs: impl Fn(&Place) -> &[String]) -> Vec<usize> {
        let depth = |p: &Project| {
            let around = dirs(p.place.as_ref()?).iter();
            around.filter(|d| is_within(key, d)).map(String::len).max()
        };
        let projects = self.projects.iter().enumerate();
        let mut found: Vec<_> = projects
            .filter_map(|(i, p)| Some((Reverse(depth(p)?), p.is_broken(), i)))
            .collect();
        found.sort_unstable();
        found.into_iter().map(|(_, _, i)| i).collect()
    }

    /// Finds the projects and gives each open file to its own.
    fn find_projects(&mut self) {
        let places = self.places();
        let taken: Vec<_> = (0..places.len())
            .map(|i| {
                let others = places.iter().enumerate().filter(|(j, _)| *j != i);
                let others: Vec<&Place> = others.map(|(_, p)| p).collect();
                places
                    .get(i)
                    .map_or(Vec::new(), |p| places::taken(p, &others))
            })
            .collect();
        let mut before = std::mem::take(&mut self.projects);
        for (place, taken) in places.into_iter().zip(taken) {
            let same = |p: &Project| p.place.as_ref().is_some_and(|p| p.key == place.key);
            // Its last analysis supplies what is not known while there are errors.
            let known = before.iter().position(same).map(|i| before.swap_remove(i));
            self.projects.push(Project {
                ws: Workspace::new(Some(place.root.clone())).without(taken),
                place: Some(place),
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
                place: None,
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
            found.extend(places::configs_below(folder));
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
            let place = Place::of_config(&path, &read);
            match places.iter_mut().find(|p| p.key == place.key) {
                Some(known) => known.join(place),
                None => places.push(place),
            }
        }
        for place in &mut places {
            if place.certainty != Certainty::Guessed {
                let reads = place.reads.clone();
                self.known_reads.insert(place.key.clone(), reads);
                continue;
            }
            let known = self.known_reads.get(&place.key).cloned();
            if let Some(reads) = known.or_else(|| places::saved_reads(&place.root)) {
                place.add(&reads);
                place.certainty = Certainty::Remembered;
                // Saving the mistake does not make it unknown again.
                self.known_reads.insert(place.key.clone(), reads);
            } else {
                place.snapshot = traces::snapshot(&place.root);
            }
        }
        let mut folders = self.folders.clone();
        folders.sort_by_key(|f| f.components().count());
        for folder in folders {
            let loose = Place::new(folder, []);
            if !places.iter().any(|p| is_within(&loose.key, &p.key)) {
                places.push(loose);
            }
        }
        places
    }
}

impl Project {
    fn is_broken(&self) -> bool {
        self.place.as_ref().is_some_and(Place::is_broken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::RenameError;
    use std::fs;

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
        let roots = p.projects.iter().map(|p| match &p.place {
            Some(place) => place.key[base.len()..].trim_matches('/').to_owned(),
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
    fn a_mistake_in_a_config_does_not_give_its_contracts_away() {
        let tmp = tempfile::tempdir().unwrap();
        with_shared_library(tmp.path(), "one");
        let coins = "use money.{Money}\nmodel Coin {\n  m: Money\n}\n";
        write(tmp.path(), &[("shared/coins.veld", coins)]);
        let shared = tmp.path().join("shared/money.veld");
        let member = tmp.path().join("one/app/veld.toml");
        let mistake = LIBRARY.replace("name", "nam");
        let unchecked = || Err(RenameError::Unchecked("the mistake in `veld.toml`".into()));
        // Known since the start, or made while the window is open.
        for folder in [tmp.path().to_path_buf(), tmp.path().join("one")] {
            let mut p = Projects::new(vec![folder]);
            p.open(&shared, 1, MONEY.to_owned());
            p.open(&tmp.path().join("shared/coins.veld"), 1, coins.to_owned());
            p.refresh();
            assert_eq!(rename_money(&p, &shared), Ok(5));
            p.open(&member, 1, mistake.clone());
            p.refresh();
            assert_eq!(problems(&p), ["one/veld.toml: E0701"]);
            assert_eq!(rename_money(&p, &shared), unchecked());
        }
        // The project without a mistake does not speak for the other one.
        with_shared_library(tmp.path(), "two");
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.open(&tmp.path().join("two/app/veld.toml"), 1, mistake);
        p.open(&shared, 1, MONEY.to_owned());
        p.refresh();
        let refused = RenameError::Unchecked("the mistake shown in `two/veld.toml`".into());
        assert_eq!(rename_money(&p, &shared), Err(refused));
        // Until then it answers for the shared files, also when it is found after the other one.
        with_shared_library(tmp.path(), "three");
        p.open(
            &tmp.path().join("one/app/veld.toml"),
            1,
            "[servic]\n".into(),
        );
        p.disk_changed(&[tmp.path().join("three/veld.toml")]);
        p.refresh();
        let at = Position::new(0, 7);
        let found = p.references(&shared, at, false).unwrap();
        assert_eq!(
            uses(&found),
            [
                "app/a.veld:1",
                "app/a.veld:3",
                "shared/coins.veld:1",
                "shared/coins.veld:3"
            ]
        );
    }

    #[test]
    fn a_project_that_a_broken_config_mentions_still_answers() {
        let tmp = tempfile::tempdir().unwrap();
        let root = "[workspace]\nname = \"w\"\nmembers = [\"app\"]\nexclude = [\"tools\"]\n";
        let server = "[server]\nemitter = \"node\"\nout = \"../gen\"\napp = \"../tools\"\n";
        let app = format!("{LIBRARY}{server}");
        let user = "use money.{Money}\nmodel U {\n  m: Money\n}\n";
        write(
            tmp.path(),
            &[
                ("repo/veld.toml", root),
                ("repo/app/veld.toml", &app),
                ("repo/tools/veld.toml", LIBRARY),
                ("repo/tools/money.veld", MONEY),
                ("repo/tools/u.veld", user),
            ],
        );
        let mut p = Projects::new(vec![tmp.path().join("repo")]);
        let config = tmp.path().join("repo/app/veld.toml");
        p.open(&config, 1, app.replace("name", "nam"));
        p.refresh();
        let money = tmp.path().join("repo/tools/money.veld");
        let found = p.references(&money, Position::new(0, 7), false);
        assert_eq!(uses(&found.unwrap()), ["tools/u.veld:1", "tools/u.veld:3"]);
        // Whether the text means it as contracts is not known.
        let refused = RenameError::Unchecked("the mistake shown in `repo/veld.toml`".into());
        assert_eq!(rename_money(&p, &money), Err(refused));
        p.open(&config, 2, app);
        p.refresh();
        assert_eq!(rename_money(&p, &money), Ok(3));
    }

    #[test]
    fn what_a_project_read_before_a_mistake_is_remembered() {
        let tmp = tempfile::tempdir().unwrap();
        with_shared_library(tmp.path(), "one");
        let shared = tmp.path().join("shared/money.veld");
        let library = tmp.path().join("one/lib/veld.toml");
        let text = fs::read_to_string(&library).unwrap();
        let unchecked = || Err(RenameError::Unchecked("the mistake in `veld.toml`".into()));
        // `None`: the file is deleted. The config of the library is not in the second folder.
        let elsewhere = text.replace("contracts = \"../../shared\"", "contract = 1");
        for change in [Some(elsewhere), None] {
            for folder in [tmp.path().to_path_buf(), tmp.path().join("one/app")] {
                fs::write(&library, &text).unwrap();
                let mut p = Projects::new(vec![folder]);
                p.open(&shared, 1, MONEY.to_owned());
                p.refresh();
                assert_eq!(rename_money(&p, &shared), Ok(3));
                match &change {
                    Some(text) => fs::write(&library, text).unwrap(),
                    None => fs::remove_file(&library).unwrap(),
                }
                p.disk_changed(slice::from_ref(&library));
                p.refresh();
                assert_eq!(problems(&p).len(), 1, "{:?}", problems(&p));
                assert_eq!(rename_money(&p, &shared), unchecked());
            }
        }
    }

    #[test]
    fn a_broken_workspace_may_list_the_projects_inside_it() {
        let tmp = tempfile::tempdir().unwrap();
        // With a mistake in the name of its table it is no workspace, and each member that has a
        // name is a project of its own. A pattern names no directory.
        let workspace = "[workspac]\nname = \"w\"\nmembers = [\"libs/*\", \"apps/*\"]\n";
        let library = "[library]\nname = \"lib\"\ncontracts = \".\"\n";
        let user = "use lib:money.{Money}\nmodel B {\n  m: Money\n}\n";
        write(
            tmp.path(),
            &[
                ("w/veld.toml", workspace),
                ("w/libs/lib/veld.toml", library),
                ("w/libs/lib/money.veld", MONEY),
                ("w/apps/app/veld.toml", LIBRARY),
                ("w/apps/app/b.veld", user),
                ("beside/veld.toml", LIBRARY),
                ("beside/money.veld", MONEY),
            ],
        );
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        let money = tmp.path().join("w/libs/lib/money.veld");
        let unchecked = Err(RenameError::Unchecked(
            "the mistake shown in `w/veld.toml`".into(),
        ));
        assert_eq!(rename_money(&p, &money), unchecked);
        // A project that is not inside it goes on.
        let beside = tmp.path().join("beside/money.veld");
        assert_eq!(rename_money(&p, &beside), Ok(1));
        let mended = workspace.replace("workspac", "workspace");
        p.open(&tmp.path().join("w/veld.toml"), 1, mended);
        p.refresh();
        assert_eq!(rename_money(&p, &money), Ok(3));
    }

    /// `one` with its contracts, and the workspace `two` whose library reads them as well. The
    /// app of `two` imports `Money` from there.
    fn with_library_inside_another(root: &Path) {
        let workspace =
            format!("[workspace]\nname = \"two\"\nmembers = [\"app\", \"lib\"]\n{QUIET}");
        let user = "use lib:money.{Money}\nmodel B {\n  m: Money\n}\n";
        write(
            root,
            &[
                ("one/veld.toml", &format!("{LIBRARY}{QUIET}")),
                ("one/a.veld", "model Alone {\n  n: int\n}\n"),
                ("one/money.veld", MONEY),
                ("two/veld.toml", &workspace),
                (
                    "two/lib/veld.toml",
                    "[library]\ncontracts = \"../../one\"\n",
                ),
                ("two/app/veld.toml", LIBRARY),
                ("two/app/b.veld", user),
            ],
        );
    }

    /// The answer to a rename while the config of `two` has a mistake.
    fn unchecked_for_two() -> Result<usize, RenameError> {
        let mistake = "the mistake shown in `two/veld.toml`";
        Err(RenameError::Unchecked(mistake.into()))
    }

    #[test]
    fn contracts_that_a_broken_config_lost_are_found_by_their_imports() {
        let tmp = tempfile::tempdir().unwrap();
        with_library_inside_another(tmp.path());
        write(
            tmp.path(),
            &[
                ("two/lib/veld.toml", "[library]\nname =\n"),
                // The same file name with something else in it.
                ("three/veld.toml", &format!("{LIBRARY}{QUIET}")),
                ("three/money.veld", "model Money2 {\n  n: int\n}\n"),
            ],
        );
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        let money = tmp.path().join("one/money.veld");
        assert_eq!(rename_money(&p, &money), unchecked_for_two());
        // The whole directory is read, also what nobody imports yet.
        let alone = tmp.path().join("one/a.veld");
        assert_eq!(rename_money(&p, &alone), unchecked_for_two());
        let three = tmp.path().join("three/money.veld");
        assert_eq!(rename_money(&p, &three), Ok(1), "it is not the one");
        // Without the import nothing in `two` needs it.
        let user = tmp.path().join("two/app/b.veld");
        p.open(&user, 1, "model B {\n  m: int\n}\n".into());
        p.refresh();
        assert_eq!(rename_money(&p, &money), Ok(1));
        // It has one of its own.
        p.open(&user, 2, fs::read_to_string(&user).unwrap());
        write(tmp.path(), &[("two/lib/contracts/money.veld", MONEY)]);
        p.disk_changed(&[tmp.path().join("two/lib/contracts/money.veld")]);
        p.refresh();
        assert_eq!(rename_money(&p, &money), Ok(1));
    }

    #[test]
    fn the_contracts_beside_a_broken_project_tell_as_well() {
        let tmp = tempfile::tempdir().unwrap();
        with_library_inside_another(tmp.path());
        let user = tmp.path().join("two/app/b.veld");
        let text = fs::read_to_string(&user).unwrap();
        fs::remove_file(&user).unwrap();
        write(
            tmp.path(),
            &[
                ("two/lib/veld.toml", "[library]\nname =\n"),
                (
                    "two/app/veld.toml",
                    "[service]\ncontracts = \"../../contracts/app\"\n",
                ),
                ("contracts/app/b.veld", &text),
            ],
        );
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        let money = tmp.path().join("one/money.veld");
        assert_eq!(rename_money(&p, &money), unchecked_for_two());
        assert_eq!(problems(&p), ["two/veld.toml: E0700"]);
    }

    #[test]
    fn contracts_that_a_broken_config_lost_are_found_by_its_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        with_library_inside_another(tmp.path());
        // The app does not import from it, so nothing but the snapshot tells.
        write(
            tmp.path(),
            &[("two/app/b.veld", "model B {\n  m: int\n}\n")],
        );
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        let snapshot = p.projects.iter().find_map(|p| {
            let is_two = p.place.as_ref().is_some_and(|p| p.key.ends_with("/two"));
            let ir = p.analysis.as_ref()?.index.ir.as_ref()?;
            is_two.then(|| serde_json::to_string(ir).unwrap())
        });
        write(
            tmp.path(),
            &[
                ("two/veld.lock.ir.json", &snapshot.unwrap()),
                ("two/lib/veld.toml", "[library]\nname =\n"),
            ],
        );
        let money = tmp.path().join("one/money.veld");
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        assert_eq!(rename_money(&p, &money), unchecked_for_two());
        fs::remove_file(tmp.path().join("two/veld.lock.ir.json")).unwrap();
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        assert_eq!(rename_money(&p, &money), Ok(1), "it was never generated");
    }

    #[test]
    fn an_unsaved_mistake_does_not_hide_what_the_saved_config_says() {
        let tmp = tempfile::tempdir().unwrap();
        with_library_inside_another(tmp.path());
        let money = tmp.path().join("one/money.veld");
        let library = tmp.path().join("two/lib/veld.toml");
        // The editor restores an unsaved text before the first look at the projects.
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        let mistake = "[library]\nname =\n";
        p.open(&library, 1, mistake.to_owned());
        p.refresh();
        assert_eq!(rename_money(&p, &money), unchecked_for_two());
        fs::write(&library, mistake).unwrap();
        p.disk_changed(slice::from_ref(&library));
        p.refresh();
        assert_eq!(rename_money(&p, &money), unchecked_for_two());
    }

    #[test]
    fn a_project_is_still_understood_while_its_config_has_a_mistake() {
        let user = "use money.{Money}\nmodel A {\n  m: Money\n}\n";
        for (dir, line) in [
            ("two/contracts", ""),
            ("notes", "contracts = \"../notes\"\n"),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let good = format!("[service]\nname = \"two\"\n{line}{QUIET}");
            let files = [("a.veld", user), ("money.veld", MONEY)];
            write(&tmp.path().join(dir), &files);
            write(tmp.path(), &[("two/veld.toml", &good)]);
            let config = tmp.path().join("two/veld.toml");
            let file = tmp.path().join(dir).join("a.veld");
            let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
            p.open(&file, 1, user.to_owned());
            p.refresh();
            let found =
                |p: &Projects| uses(&p.references(&file, Position::new(2, 6), true).unwrap());
            let before = found(&p);
            assert_eq!(before.len(), 3);
            // Twice: the second analysis with the mistake follows one that had it, too.
            for version in 1..3 {
                p.open(&config, version, format!("{good}[servic]\n"));
                p.refresh();
                assert_eq!(found(&p), before, "{dir}");
                assert_eq!(problems(&p), ["two/veld.toml: E0701"]);
                let money = tmp.path().join(dir).join("money.veld");
                let refused = RenameError::Unchecked("the mistake in `veld.toml`".into());
                assert_eq!(rename_money(&p, &money), Err(refused));
            }
        }
    }

    #[test]
    fn nothing_beside_a_project_is_renamed_while_another_may_read_it() {
        let tmp = tempfile::tempdir().unwrap();
        with_shared_library(tmp.path(), "one");
        let own = "model Own {\n  n: int\n}\n";
        // Since the start, and its text does not say what it reads.
        let files = [
            ("two/veld.toml", "[service]\nname =\n"),
            ("one/app/b.veld", own),
        ];
        write(tmp.path(), &files);
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        let two = tmp.path().join("two/veld.toml");
        p.refresh();
        let shared = tmp.path().join("shared/money.veld");
        let unchecked = Err(RenameError::Unchecked(
            "the mistake shown in `two/veld.toml`".into(),
        ));
        assert_eq!(rename_money(&p, &shared), unchecked);
        // What is in its own directory is.
        assert_eq!(rename_money(&p, &tmp.path().join("one/app/b.veld")), Ok(1));
        p.open(&two, 1, LIBRARY.to_owned());
        p.refresh();
        assert_eq!(rename_money(&p, &shared), Ok(3));
    }

    #[test]
    fn a_folder_with_a_slash_at_its_end_is_the_same_folder() {
        let tmp = tempfile::tempdir().unwrap();
        with_shared_library(tmp.path(), "one");
        let mut p = Projects::new(["one/", "shared/"].map(|f| tmp.path().join(f)).to_vec());
        p.refresh();
        assert_eq!(problems(&p), [""; 0]);
        assert_eq!(
            rename_money(&p, &tmp.path().join("shared/money.veld")),
            Ok(3)
        );
    }

    #[test]
    fn a_directory_of_two_packages_is_not_renamed_in_and_all_uses_are_found() {
        let tmp = tempfile::tempdir().unwrap();
        let library = "[library]\ncontracts = \"../shared\"\n";
        let user = |lib: &str, model: &str| {
            format!("use {lib}:money.{{Money}}\nmodel {model} {{\n  m: Money\n}}\n")
        };
        let workspace =
            format!("[workspace]\nname = \"w\"\nmembers = [\"app\", \"l1\", \"l2\"]\n{QUIET}");
        write(
            tmp.path(),
            &[
                ("veld.toml", &workspace),
                ("l1/veld.toml", library),
                ("l2/veld.toml", library),
                ("shared/money.veld", MONEY),
                ("app/veld.toml", LIBRARY),
                ("app/a.veld", &user("l1", "A")),
                ("app/b.veld", &user("l2", "B")),
            ],
        );
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        assert_eq!(problems(&p), [""; 0]);
        let shared = tmp.path().join("shared/money.veld");
        let refused = RenameError::Shared {
            name: "Money".into(),
            file: "money.veld".into(),
        };
        assert_eq!(rename_money(&p, &shared), Err(refused));
        let everywhere = [
            "app/a.veld:1",
            "app/a.veld:3",
            "app/b.veld:1",
            "app/b.veld:3",
        ];
        let from = |file: &str, line, character| {
            let at = Position::new(line, character);
            uses(&p.references(&tmp.path().join(file), at, false).unwrap())
        };
        assert_eq!(from("shared/money.veld", 0, 7), everywhere);
        assert_eq!(from("app/a.veld", 2, 6), everywhere);
        // The field of one file is nobody else's.
        assert_eq!(from("app/a.veld", 2, 2), [""; 0]);
    }

    #[test]
    fn the_uses_in_every_project_are_found() {
        let tmp = tempfile::tempdir().unwrap();
        with_shared_library(tmp.path(), "one");
        with_shared_library(tmp.path(), "two");
        write(
            tmp.path(),
            &[("two/app/more.veld", "use common:money.{Money}\n")],
        );
        let mut p = Projects::new(["one", "two"].map(|f| tmp.path().join(f)).to_vec());
        p.refresh();
        let at = Position::new(2, 6);
        let found = p.references(&tmp.path().join("one/app/a.veld"), at, true);
        // Both projects have an `app/a.veld`, and the declaration is there once.
        assert_eq!(
            uses(&found.unwrap()),
            [
                "app/a.veld:1",
                "app/a.veld:1",
                "app/a.veld:3",
                "app/a.veld:3",
                "app/more.veld:1",
                "shared/money.veld:1",
            ]
        );
        assert!(
            p.references(&tmp.path().join("no.veld"), at, true)
                .is_none()
        );
        // A module has no name in its file.
        let module = Position::new(0, 12);
        let found = p.references(&tmp.path().join("one/app/a.veld"), module, false);
        assert_eq!(
            uses(&found.unwrap()),
            ["app/a.veld:1", "app/a.veld:1", "app/more.veld:1"]
        );
    }

    /// Places as `dir/file:line`, sorted.
    fn uses(found: &[Location]) -> Vec<String> {
        let place = |l: &Location| {
            let path = path_key(&uri_to_path(&l.uri).unwrap());
            let parts: Vec<&str> = path.rsplitn(3, '/').collect();
            format!("{}/{}:{}", parts[1], parts[0], l.range.start.line + 1)
        };
        let mut all: Vec<String> = found.iter().map(place).collect();
        all.sort();
        all
    }

    #[test]
    fn the_problems_of_the_last_project_leave_with_it() {
        let tmp = tempfile::tempdir().unwrap();
        let broken = "model X {\n  a: Nope\n}\n";
        write(
            tmp.path(),
            &[("p/veld.toml", LIBRARY), ("p/x.veld", broken)],
        );
        let mut p = Projects::new(Vec::new());
        for file in ["p/x.veld", "loose.veld"].map(|f| tmp.path().join(f)) {
            p.open(&file, 1, broken.to_owned());
            assert!(p.refresh());
            assert_eq!(problems(&p).len(), 1);
            p.close(&file);
            assert!(p.refresh(), "there is something to publish");
            assert_eq!(problems(&p), [""; 0]);
            assert!(!p.refresh());
        }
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
