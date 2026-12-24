//! The independent projects of an editor window. A window has any number of folders, a folder
//! any number of projects, and each project is analysed by itself: its packages, its config and
//! its problems never mix with the ones of another.
//!
//! A project is a `veld.toml` that is not a member of another one, above a folder or below it.
//! The `.veld` files of a folder without one are one loose project, and open files outside of
//! all of these are another. A file belongs to the innermost project around it.

use std::collections::BTreeMap;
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
    ws: Workspace,
    analysis: Option<Analysis>,
    dirty: bool,
}

#[derive(Debug, Default)]
pub struct Projects {
    folders: Vec<PathBuf>,
    documents: BTreeMap<String, Document>,
    projects: Vec<Project>,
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
        match self.owner(path).and_then(|i| self.projects.get_mut(i)) {
            Some(p) if p.root.is_some() && !is_config(path) => {
                p.ws.open(path, text.clone());
                p.dirty = true;
            }
            _ => self.moved = true,
        }
        let path = path.to_path_buf();
        let document = Document {
            path: path.clone(),
            text,
            version,
        };
        self.documents.insert(path_key(&path), document);
    }

    pub fn close(&mut self, path: &Path) {
        self.documents.remove(&path_key(path));
        match self.owner(path).and_then(|i| self.projects.get_mut(i)) {
            Some(p) if p.root.is_some() && !is_config(path) => {
                p.ws.close(path);
                p.dirty = true;
            }
            _ => self.moved = true,
        }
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
        changed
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

    /// The problems of every file of every project; files without one have an empty list.
    #[must_use]
    pub fn diagnostics(&self) -> BTreeMap<Uri, Vec<Diagnostic>> {
        let mut out = BTreeMap::new();
        for (a, owns) in self.analyses() {
            out.extend(diag::all(a).into_iter().filter(|(uri, _)| owns(uri)));
        }
        out
    }

    /// The innermost project around a file, or else one that reads it from elsewhere.
    fn owner(&self, path: &Path) -> Option<usize> {
        let around = self.projects.iter().enumerate().filter_map(|(i, p)| {
            let root = p.root.as_deref()?;
            is_within(path, root).then(|| (path_key(root).len(), i))
        });
        let reads = |p: &Project| {
            let a = p.analysis.as_ref();
            a.is_some_and(|a| a.file_for(path).is_some())
        };
        around
            .max()
            .map(|(_, i)| i)
            .or_else(|| self.projects.iter().position(reads))
    }

    /// Finds the projects and gives each open file to its own.
    fn find_projects(&mut self) {
        let roots = self.roots();
        let mut before = std::mem::take(&mut self.projects);
        for root in &roots {
            let nested: Vec<PathBuf> = roots.iter().filter(|r| *r != root).cloned().collect();
            let same = |p: &Project| p.root.as_deref().map(path_key) == Some(path_key(root));
            // Its last analysis supplies signatures while the contract has errors.
            let known = before.iter().position(same).map(|i| before.swap_remove(i));
            self.projects.push(Project {
                root: Some(root.clone()),
                ws: Workspace::new(Some(root.clone())).without(nested),
                analysis: known.and_then(|p| p.analysis),
                dirty: true,
            });
        }
        let mut outside = Workspace::new(None);
        let mut any_outside = false;
        for d in self.documents.values() {
            let owner = self.owner(&d.path).and_then(|i| self.projects.get_mut(i));
            any_outside |= owner.is_none();
            let ws = owner.map_or(&mut outside, |p| &mut p.ws);
            ws.open(&d.path, d.text.clone());
        }
        if any_outside {
            self.projects.push(Project {
                root: None,
                ws: outside,
                analysis: None,
                dirty: true,
            });
        }
    }

    /// The directory of every project, outer ones first.
    fn roots(&self) -> Vec<PathBuf> {
        let mut configs = BTreeMap::new();
        let mut add = |path: PathBuf| configs.insert(path_key(&path), path);
        for folder in &self.folders {
            config::find_config(folder).ok().and_then(&mut add);
            let mut below = Vec::new();
            find_configs(folder, 0, &mut below);
            below.into_iter().for_each(|c| drop(add(c)));
        }
        for d in self.documents.values() {
            if !self.folders.iter().any(|f| is_within(&d.path, f)) {
                config::find_config(&d.path).ok().and_then(&mut add);
            }
        }
        let mut configs: Vec<PathBuf> = configs.into_values().collect();
        configs.sort_by_key(|c| c.components().count());
        let read = |p: &Path| self.documents.get(&path_key(p)).map(|d| d.text.clone());
        let mut roots: Vec<PathBuf> = Vec::new();
        for path in configs {
            let Some(dir) = path.parent() else { continue };
            let root = match config::load_with(&path, &read) {
                Ok(project) => project.root,
                Err(_) => workspace_around(dir, &read),
            };
            if !roots.iter().any(|r| path_key(r) == path_key(&root)) {
                roots.push(root);
            }
        }
        let mut folders = self.folders.clone();
        folders.sort_by_key(|f| f.components().count());
        for folder in folders {
            if !roots.iter().any(|r| is_within(&folder, r)) {
                roots.push(folder);
            }
        }
        roots
    }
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

fn find_configs(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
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
            find_configs(&e.path(), depth + 1, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // A config in a workspace that does not list it is not a project for the command either.
        // Below the folder, with the folder itself for the loose files.
        assert_eq!(found(tmp.path(), &["repo"]), ["repo/shop", "repo"]);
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
