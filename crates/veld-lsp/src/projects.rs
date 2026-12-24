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

use lsp_types::{Diagnostic, Location, Position, Uri};
use veld_compiler::FileId;
use veld_project::config;

use crate::places::{self, Certainty, Configs, Directories, Place, is_config, is_within};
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
    /// What each folder has of contracts that no project is known to read, wherever they are. Only
    /// while there is a project that cannot say whether they are its own: they tell what it
    /// needs. For everything else each of them belongs to the project around it.
    strays: Vec<Project>,
    /// Every `veld.toml` that was found, and those of them found only around an open file.
    configs: BTreeSet<String>,
    visited: BTreeSet<String>,
    /// The directories that the project of each `veld.toml`, by its key, read when it was last
    /// without a mistake: in this window, or on the disk when the window was opened with an
    /// unsaved one. By the file and not by the project, because a mistake can move a config into
    /// another project or out of it.
    known_reads: BTreeMap<String, Directories>,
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
        // The mistake of a config may be a directory that is made or deleted now.
        let any_broken = self.projects.iter().any(Project::is_broken);
        self.moved |= any_broken || paths.iter().any(|p| is_config(p));
        for p in self.projects.iter_mut().chain(&mut self.strays) {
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
        for p in self.projects.iter_mut().chain(&mut self.strays) {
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
        // A broken project that never was healthy cannot say which files are its own.
        let known = self.projects.iter().filter_map(|p| {
            let a = p.analysis.as_ref()?;
            (!p.is_broken() || a.has_packages()).then_some(a)
        });
        for a in known {
            for key in a.file_keys() {
                if !seen.insert(key) {
                    shared.insert(key.clone());
                }
            }
        }
        // One that cannot read all of its contracts does not have the files that it shares.
        let unsure = |p: &&Project| {
            let a = p.analysis.as_ref();
            p.is_broken() || a.is_some_and(Analysis::has_broken_config)
        };
        let unsure = self.projects.iter().filter(unsure);
        let unsure = unsure.filter_map(|p| p.place.as_ref());
        // Each with what it lost, by keys.
        let broken: Vec<_> = unsure.map(|p| (p.clone(), self.traced(p))).collect();
        for p in &mut self.projects {
            let own = p.place.as_ref().filter(|p| !p.reads.is_empty());
            // What is in the directory of a project is its own: a broken config anywhere in a
            // large window must not stop every rename. One around the file is not anywhere: it is
            // the config of these contracts, or of a workspace that may list the project.
            let is_own = |file: &str, guess: &Place| {
                own.is_some_and(|p| is_within(file, &p.key)) && !is_within(file, &guess.key)
            };
            let may_read = |(p, lost): &&(Place, Vec<String>), file: &str| {
                p.may_read(file)
                    || lost.iter().any(|dir| is_within(file, dir))
                    || (p.certainty == Certainty::Guessed && !is_own(file, p))
            };
            if let Some(a) = &mut p.analysis {
                a.mark_shared(&shared);
                a.mark_unsure(|file| {
                    let config = broken.iter().find(|p| may_read(p, file));
                    config.map(|(place, _)| place.config_name())
                });
            }
        }
    }

    /// Where other projects have the contracts that a project needs and does not have, by keys.
    /// Everywhere, when some of its contracts were not read: what they need is not known.
    fn traced(&self, place: &Place) -> Vec<String> {
        let is_guess = place.certainty == Certainty::Guessed;
        let (mut all, mut sure) = (Contracts::new(), Contracts::new());
        let (mut mine, mut foreign) = (BTreeSet::new(), BTreeSet::new());
        let mut has_all = true;
        for p in self.projects.iter().chain(&self.strays) {
            let at = p.place.as_ref();
            let is_it = at.is_some_and(|p| p.key == place.key);
            // A mistake in a workspace makes its members projects of their own.
            let is_member = at.is_some_and(|p| is_within(&p.key, &place.key));
            if is_it || (is_guess && at.is_none_or(|p| p.reads.is_empty())) {
                has_all &= p.analysis.as_ref().is_some_and(|a| a.has_all);
            }
            for (key, file) in p.analysis.iter().flat_map(Analysis::contracts) {
                // Strays come last: the text of an open one is in the project around it.
                all.entry(key).or_insert(file);
                let is_read = at.is_some_and(|p| p.surely_reads(key));
                if place.surely_reads(key) || (is_member && is_read) {
                    sure.insert(key, file);
                }
                if is_it {
                    mine.insert(key);
                } else if is_read && !is_member {
                    foreign.insert(key);
                }
            }
        }
        if !has_all {
            return all.into_keys().map(str::to_owned).collect();
        }
        let is_own = |key: &str| mine.contains(key) || place.may_read(key);
        let part = |is_in: &dyn Fn(&str) -> bool| -> Contracts<'_> {
            let part = all.iter().filter(|(key, _)| is_in(key));
            part.map(|(key, file)| (*key, *file)).collect()
        };
        let (own, others) = (part(&is_own), part(&|key| !is_own(key)));
        let mut found = traces::lost(&place.snapshot, &own, &sure, &others);
        // The contracts that nobody else is known to read may be its own, and tell the same. What
        // they have is no proof that nothing is lost, so this is asked apart.
        if is_guess {
            let maybe = part(&|key| is_own(key) || !foreign.contains(key));
            found.extend(traces::lost(&[], &maybe, &sure, &others));
        }
        found.into_iter().collect()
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
    /// else the innermost one around it, else the one that was given the open file. What a config
    /// with a mistake says is not certain, however close it is, so the healthy ones go first.
    fn readers(&self, path: &Path) -> Vec<usize> {
        let key = path_key(path);
        let mut reading = Vec::new();
        if !is_config(path) {
            reading = self.around(|p| {
                let around = p.reads.keys().filter(|dir| is_within(&key, dir));
                around.map(String::len).max()
            });
            reading.sort_by_key(|i| self.projects.get(*i).is_some_and(Project::is_broken));
        }
        if reading.is_empty() {
            reading = self.around(|p| is_within(&key, &p.key).then_some(p.key.len()));
            reading.truncate(1);
        }
        if reading.is_empty() {
            let has = |p: &Project| p.place.is_none() && p.ws.buffer_text(path).is_some();
            reading.extend(self.projects.iter().position(has));
        }
        reading
    }

    /// The projects with a directory around a file, the innermost directory first: `depth` is the
    /// length of its key. Asked for every file on every change, so it makes no list of them.
    fn around(&self, depth: impl Fn(&Place) -> Option<usize>) -> Vec<usize> {
        let depth = |p: &Project| depth(p.place.as_ref()?);
        let projects = self.projects.iter().enumerate();
        let mut found: Vec<_> = projects
            .filter_map(|(i, p)| Some((Reverse(depth(p)?), i)))
            .collect();
        found.sort_unstable();
        found.into_iter().map(|(_, i)| i).collect()
    }

    /// Finds the projects and gives each open file to its own.
    fn find_projects(&mut self) {
        let places = self.places();
        let workspaces = places.iter().enumerate().map(|(i, place)| {
            let others = places.iter().enumerate().filter(|(j, _)| *j != i);
            let others: Vec<&Place> = others.map(|(_, p)| p).collect();
            Workspace::new(Some(place.root.clone()))
                .without(places::taken(place, &others))
                .with_likely(places::likely_packages(place, &others))
        });
        let workspaces: Vec<_> = workspaces.collect();
        let mut before = std::mem::take(&mut self.projects);
        for (place, ws) in places.into_iter().zip(workspaces) {
            let same = |p: &Project| p.place.as_ref().is_some_and(|p| p.key == place.key);
            // Its last analysis supplies what is not known while there are errors.
            let known = before.iter().position(same).map(|i| before.swap_remove(i));
            self.projects.push(Project {
                analysis: known.and_then(|p| p.analysis),
                ..Project::new(Some(place), ws)
            });
        }
        let mut outside = Workspace::new(None);
        let mut any_outside = false;
        for d in self.documents.values() {
            // Which project a `veld.toml` belongs to depends on the ones around it, so each
            // project has to see the same texts as the search for the projects did.
            if is_config(&d.path) {
                for p in &mut self.projects {
                    p.ws.open(&d.path, d.text.clone());
                }
                continue;
            }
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
            self.projects.push(Project::new(None, outside));
        }
        self.strays = self.find_strays();
    }

    fn find_strays(&self) -> Vec<Project> {
        let places = || self.projects.iter().filter_map(|p| p.place.as_ref());
        if !places().any(|p| p.certainty == Certainty::Guessed) {
            return Vec::new();
        }
        let known = places().filter(|p| p.certainty != Certainty::Guessed);
        let known: Vec<String> = known.flat_map(|p| p.reads.keys()).cloned().collect();
        let folders = self.folders.iter();
        let search = folders.map(|f| Workspace::new(Some(f.clone())).without(known.clone()));
        search.map(|ws| Project::new(None, ws)).collect()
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
        // Another project may be made where one was deleted.
        self.known_reads
            .retain(|config, _| self.configs.contains(config));
        let read = |p: &Path| self.documents.get(&path_key(p)).map(|d| d.text.clone());
        let mut open = Configs::new(&read);
        let mut saved = Configs::new(&|_| None);
        let mut places: Vec<Place> = Vec::new();
        for path in configs {
            let mut place = Place::of_config(&path, &mut open);
            let key = path_key(&path);
            if place.certainty == Certainty::Guessed {
                // Both: a value that was valid for a moment while it was typed is known as well,
                // and the file on the disk is what the project is without the edit.
                let known = self.known_reads.remove(&key);
                let on_disk = saved.project_of(&path).map(|(_, reads)| reads);
                if known.is_some() || on_disk.is_some() {
                    let all = known.into_iter().chain(on_disk).flatten();
                    let reads: Directories = all.collect();
                    place.remember(reads.clone());
                    // Saving the mistake does not make it unknown again.
                    self.known_reads.insert(key, reads);
                }
            } else {
                self.known_reads.insert(key, place.reads.clone());
            }
            match places.iter_mut().find(|p| p.key == place.key) {
                Some(known) => known.join(place),
                None => places.push(place),
            }
        }
        for place in &mut places {
            if place.certainty == Certainty::Guessed {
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
    fn new(place: Option<Place>, ws: Workspace) -> Self {
        Self {
            place,
            ws,
            analysis: None,
            dirty: true,
        }
    }

    fn is_broken(&self) -> bool {
        self.place.as_ref().is_some_and(Place::is_broken)
    }
}

#[cfg(test)]
mod tests;
