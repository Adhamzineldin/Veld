//! The names that a project may use while nothing says which contracts it reads.
//!
//! Its `veld.toml` has a mistake and had one since the window was opened. Its contracts may be
//! inside another project, and a rename there would leave the uses behind that the broken one has.
//! Refusing every rename while some config of a window is broken would be safe and useless.
//!
//! How one contract can need another is a long list: imports, steps of sagas, the fields of what a
//! step answers, examples, the principal, translations. Every one of them spells the name, though,
//! and so does everything that a new name can collide with. So this does not look for the lost
//! directory. It keeps the texts that the project may have: a rename from a word that is in none
//! of them to another one that is in none of them leaves nothing behind.

use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use veld_compiler::FileId;
use veld_compiler::messages::{is_language_tag, parse_catalog};
use veld_compiler::syntax::{ast, parser};

use crate::places::{Certainty, Place, is_config, is_within};
use crate::uri::{dir_key, path_key};
use crate::workspace::is_searched;

/// The snapshot that `veld generate` writes beside the root `veld.toml` (`spec/config.md`). When two
/// directories are lost, one contract may be in one healthy project and what it uses in another.
/// Only the snapshot tells that then.
const SNAPSHOT: &str = "veld.lock.ir.json";

/// Limit recovery work even when a directory contains build outputs or a large catalog.
const MAX_READ: usize = 20_000;
const MAX_SCAN_DEPTH: usize = 128;
const MAX_SPECULATIVE_ENTRIES: usize = 1_000;
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
const MAX_SCAN_BYTES: usize = 32 * 1024 * 1024;

/// A project of which it is not known what it needs.
#[derive(Debug)]
struct Unsure {
    /// The key of its directory.
    key: String,
    reads: Vec<String>,
    config: String,
    /// How many of its configs do not say what they read.
    lost: usize,
    /// Whether it may need something. One that its workspace does not list needs nothing while its
    /// contracts have no error.
    is_asking: bool,
}

impl Unsure {
    /// Whether it may read the loose contract `loose` and also `other`, which another project has.
    /// When one directory is lost, it has to be around both. One that is around the config as well
    /// does not count, because it would make every contract of a window its own.
    fn may_read_both(&self, loose: &str, other: &str) -> bool {
        let both = directory_of_both(loose, other);
        match self.lost {
            0 => false,
            1 => !both.is_empty() && !is_within(&self.key, both),
            _ => true,
        }
    }

    fn may_need_unread(&self, unread: &Unread, file: &str) -> bool {
        let overlaps =
            |dir| is_within(&unread.key, dir) || (unread.directory && is_within(dir, &unread.key));
        if overlaps(&self.key) || self.reads.iter().any(|dir| overlaps(dir)) {
            return true;
        }
        let nearest = if unread.directory && is_within(file, &unread.key) {
            file
        } else {
            &unread.key
        };
        self.may_read_both(nearest, file)
    }
}

/// The innermost directory around both files, by their keys. Empty when there is none.
fn directory_of_both<'a>(one: &'a str, other: &str) -> &'a str {
    let ends = one.match_indices('/').map(|(i, _)| i);
    let mut around = ends.filter_map(|i| one.get(..i));
    let mut found = "";
    while let Some(dir) = around.next().filter(|dir| is_within(other, dir)) {
        found = dir;
    }
    found
}

/// A contract, a message catalog or a snapshot.
#[derive(Debug)]
struct Text {
    /// The key of its path.
    key: String,
    readers: Readers,
    text: String,
}

#[derive(Debug)]
enum Readers {
    /// Every project that may own the path. Another project with a lost root may share it.
    Source(Vec<usize>),
    /// A generation snapshot can speak only for the project that wrote it.
    Snapshot(usize),
}

impl Text {
    fn has(&self, name: &str) -> bool {
        let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_';
        self.text.match_indices(name).any(|(at, _)| {
            let (before, rest) = self.text.split_at(at);
            let after = rest.strip_prefix(name).unwrap_or_default();
            !before.ends_with(is_part) && !after.starts_with(is_part)
        })
    }

    /// Whether it may import `name` from the contract with the key `file`. Anything but a contract
    /// without a mistake may.
    fn may_import(&self, name: &str, file: &str) -> bool {
        if !self.key.ends_with(".veld") {
            return true;
        }
        let parsed = parser::parse(&self.text, FileId(0));
        if !parsed.diagnostics.is_empty() {
            return true;
        }
        let is_from_there = |u: &ast::Use| {
            let module = format!("/{}.veld", u.module_path().replace('.', "/"));
            file.ends_with(&path_key(Path::new(&module)))
        };
        let mut uses = parsed.file.uses.iter().filter(|u| is_from_there(u));
        uses.any(|u| u.imports.iter().any(|i| i.name.name == name))
    }
}

/// A candidate source path the search could not inspect or finish scanning.
#[derive(Debug)]
struct Unread {
    key: String,
    directory: bool,
}

/// The texts on the disk.
#[derive(Debug, Default)]
pub(crate) struct Saved {
    texts: Vec<Text>,
    unread: Vec<Unread>,
}

/// The texts that a project may have which does not know what it needs.
#[derive(Debug, Default)]
pub(crate) struct Mentions {
    projects: Vec<Unsure>,
    saved: Arc<Saved>,
    open: Vec<Text>,
}

impl Mentions {
    /// The projects of a window with a mistake. `has_errors` tells of a place whether there is an
    /// error in its contracts.
    pub fn new<'a>(
        places: impl Iterator<Item = &'a Place>,
        has_errors: impl Fn(&Place) -> bool,
    ) -> Self {
        let unsure = places.filter(|p| p.certainty >= Certainty::Unlisted);
        let projects = unsure.map(|p| Unsure {
            key: p.key.clone(),
            reads: p.reads.keys().cloned().collect(),
            config: p.config_name(),
            lost: p.lost,
            is_asking: p.certainty == Certainty::Guessed || has_errors(p),
        });
        Self {
            projects: projects.collect(),
            ..Self::default()
        }
    }

    /// Adds the texts on the disk, and the open ones, which count instead of the saved ones.
    pub fn with<'t>(
        self,
        saved: Arc<Saved>,
        open: impl Iterator<Item = (&'t Path, &'t str)>,
        mut search: Search<'_>,
    ) -> Self {
        if self.projects.is_empty() {
            return self;
        }
        for (path, text) in open {
            let dir = path.parent().map(dir_key).unwrap_or_default();
            if search.may_be_lost(&dir) && search.is_text(path, &dir) {
                search.add(path, text.to_owned());
            }
        }
        Self {
            saved,
            open: search.found.texts,
            ..self
        }
    }

    /// The config with a mistake whose project may use a name that is declared in the file with
    /// the key `file`. `is_imported` when a contract needs an import to use it.
    pub fn config_of(&self, name: &str, file: &str, is_imported: bool) -> Option<&str> {
        let asking = || self.projects.iter().filter(|p| p.is_asking);
        let is_open = |text: &&Text| self.open.iter().any(|open| open.key == text.key);
        let saved = self.saved.texts.iter().filter(|text| !is_open(text));
        let texts = saved.chain(&self.open).filter(|text| text.has(name));
        let mut texts = texts.filter(|text| !is_imported || text.may_import(name, file));
        let may_use = |text: &Text| match &text.readers {
            Readers::Source(readers) => {
                self.projects.iter().enumerate().find_map(|(i, project)| {
                    // The declaration's own file is already checked by the rename plan. Otherwise
                    // a lost project can read a second file even if another project already owns it.
                    let overlaps = text.key != file && project.may_read_both(&text.key, file);
                    (project.is_asking && (readers.contains(&i) || overlaps)).then_some(project)
                })
            }
            Readers::Snapshot(i) => self.projects.get(*i).filter(|p| p.is_asking),
        };
        let incomplete = || {
            asking().find(|project| {
                self.saved
                    .unread
                    .iter()
                    .any(|unread| project.may_need_unread(unread, file))
            })
        };
        let found = texts.find_map(may_use).or_else(incomplete);
        found.map(|p| p.config.as_str())
    }
}

/// The search for these texts.
pub(crate) struct Search<'a> {
    /// The projects, in the same order as in [`Mentions`].
    unsure: Vec<&'a Place>,
    /// The keys of the directories that were read.
    seen: BTreeSet<String>,
    read: usize,
    bytes: usize,
    found: Saved,
}

impl<'a> Search<'a> {
    pub fn new(places: impl Iterator<Item = &'a Place>) -> Self {
        let unsure = places
            .filter(|p| p.certainty >= Certainty::Unlisted)
            .collect();
        Self {
            unsure,
            seen: BTreeSet::new(),
            read: 0,
            bytes: 0,
            found: Saved::default(),
        }
    }

    /// The texts on the disk, in the folders of the window and wherever a project with a mistake
    /// may read.
    pub fn on_disk(mut self, folders: &[PathBuf]) -> Saved {
        for (i, place) in self.unsure.clone().into_iter().enumerate() {
            let path = place.root.join(SNAPSHOT);
            if place.lost > 1
                && path.is_file()
                && let Some(bytes) = self.read_text(&path)
                && let Ok(ir) = serde_json::from_slice(&bytes)
            {
                let mut text = String::new();
                add_values(&ir, &mut text);
                self.found.texts.push(Text {
                    key: path_key(&path),
                    readers: Readers::Snapshot(i),
                    text,
                });
            }
            for dir in place.reads.values() {
                self.directory(dir, 0, MAX_READ);
            }
        }
        // Visit explicit sources before surveying a project directory that may contain them.
        for place in self.unsure.clone() {
            self.directory(&place.root, 0, MAX_READ);
        }
        if self.unsure.iter().any(|p| p.lost > 0) {
            folders
                .iter()
                .for_each(|dir| self.directory(dir, 0, MAX_READ));
        }
        self.found
    }

    fn directory(&mut self, dir: &Path, depth: usize, entry_limit: usize) {
        if depth > MAX_SCAN_DEPTH || self.read >= entry_limit {
            self.unread(dir, true);
            return;
        }
        // A broken workspace can present member globs as candidate paths. On Windows the
        // wildcard cannot name a directory, and read_dir would report an invalid path.
        if cfg!(windows)
            && dir.components().any(|component| {
                matches!(component, std::path::Component::Normal(name)
                if name.to_string_lossy().contains(['*', '?']))
            })
        {
            return;
        }
        let key = dir_key(dir);
        if !self.may_be_lost(&key) || !self.seen.insert(key.clone()) {
            return;
        }
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) => {
                if !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) {
                    self.unread(dir, true);
                }
                return;
            }
        };
        self.read += 1;
        // A package has every contract below its directory. During recovery, a directory named
        // after a build output can also be a legitimate source module.
        let is_whole = self.unsure.iter().any(|p| p.may_read(&key));
        for entry in entries {
            if self.read >= entry_limit {
                self.unread(dir, true);
                return;
            }
            self.read += 1;
            let Ok(entry) = entry else {
                self.unread(dir, true);
                continue;
            };
            // Links are not followed.
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                self.unread(&path, true);
                continue;
            };
            let name = entry.file_name();
            let possible_source = matches!(
                name.to_str(),
                Some("build" | "target" | "dist" | "node_modules")
            );
            if kind.is_dir() && (is_whole || is_searched(&name) || possible_source) {
                let limit = if possible_source && !is_whole {
                    entry_limit.min(self.read + MAX_SPECULATIVE_ENTRIES)
                } else {
                    entry_limit
                };
                self.directory(&path, depth + 1, limit);
            } else if kind.is_file()
                && self.is_text(&path, &key)
                && let Some(bytes) = self.read_text(&path)
            {
                // Names are ASCII, so the lossy view also catches them in damaged source files.
                self.add(&path, String::from_utf8_lossy(&bytes).into_owned());
            }
        }
    }

    /// Read only as much evidence as the scan can retain. An inaccessible or oversized
    /// candidate is uncertainty, and must never be treated as evidence of an absent name.
    fn read_text(&mut self, path: &Path) -> Option<Vec<u8>> {
        let limit = MAX_TEXT_BYTES.min(MAX_SCAN_BYTES - self.bytes);
        if limit == 0 {
            self.unread(path, false);
            return None;
        }
        let mut bytes = Vec::new();
        let result = fs::File::open(path)
            .and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut bytes));
        // An oversized or interrupted read still spent the I/O budget.
        self.bytes = (self.bytes + bytes.len()).min(MAX_SCAN_BYTES);
        if result.is_err() || bytes.len() > limit {
            self.unread(path, false);
            return None;
        }
        Some(bytes)
    }

    fn unread(&mut self, path: &Path, directory: bool) {
        self.found.unread.push(Unread {
            key: dir_key(path),
            directory,
        });
    }

    fn add(&mut self, path: &Path, text: String) {
        let key = path_key(path);
        let readers = self
            .unsure
            .iter()
            .enumerate()
            .filter_map(|(i, place)| has(place, &key).then_some(i))
            .collect();
        let readers = Readers::Source(readers);
        // A valid TOML key can spell a name using escapes. Translated values do not bind names.
        let text = if key.ends_with(".toml")
            && let Ok(catalog) = parse_catalog(&text)
        {
            catalog.into_keys().collect::<Vec<_>>().join("\n")
        } else {
            text
        };
        self.found.texts.push(Text { key, readers, text });
    }

    /// Each stated directory is searched directly. When a root is lost, also search the window:
    /// finding a healthy owner of a file does not exclude another reader of the same directory.
    fn may_be_lost(&self, dir: &str) -> bool {
        self.unsure.iter().any(|p| p.lost > 0 || has(p, dir))
    }

    /// Whether a file in the directory `dir` is a contract or a message catalog.
    fn is_text(&self, path: &Path, dir: &str) -> bool {
        let is = |extension: &str| path.extension().is_some_and(|e| e == extension);
        let may_be_catalogs = || {
            let language = path
                .file_stem()
                .and_then(|name| name.to_str())
                .is_some_and(is_language_tag);
            dir.ends_with("/messages")
                || self.unsure.iter().any(|p| {
                    p.reads.contains_key(dir) || (p.lost > 0 && language && is_within(dir, &p.key))
                })
        };
        is("veld") || (is("toml") && !is_config(path) && may_be_catalogs())
    }
}

/// Whether a file or a directory is in a project, or where it may read.
fn has(place: &Place, key: &str) -> bool {
    is_within(key, &place.key) || place.may_read(key)
}

/// Adds the texts in an IR. Its keys are words of the format and not of a contract.
fn add_values(ir: &Value, out: &mut String) {
    match ir {
        Value::String(text) => {
            out.push_str(text);
            out.push('\n');
        }
        Value::Array(all) => all.iter().for_each(|v| add_values(v, out)),
        Value::Object(all) => all.values().for_each(|v| add_values(v, out)),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_has_a_name_only_as_a_whole_word() {
        let has = |text: &str, name| {
            let text = Text {
                key: String::new(),
                readers: Readers::Source(Vec::new()),
                text: text.to_owned(),
            };
            text.has(name)
        };
        for text in ["mk", "x.mk(id)", "\"/{mk}\"", "mkdir mk", "caf\u{e9}mk"] {
            assert!(has(text, "mk"), "{text}");
        }
        for text in ["", "mkdir", "_mk", "mk2 remk"] {
            assert!(!has(text, "mk"), "{text}");
        }
    }

    #[test]
    fn every_name_may_be_in_the_texts_that_were_not_read() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..3 {
            fs::write(tmp.path().join(format!("{i}.veld")), "").unwrap();
        }
        let mut guess = Place::new(tmp.path().to_owned(), []);
        guess.certainty = Certainty::Guessed;
        // The directory and its three contracts.
        for (left, is_known) in [(3, true), (4, false)] {
            let search = Search {
                read: MAX_READ - left,
                ..Search::new([&guess].into_iter())
            };
            let mentions = Mentions {
                saved: search.on_disk(&[]).into(),
                ..Mentions::new([&guess].into_iter(), |_| false)
            };
            let config = mentions.config_of("Money", "/w/one/money.veld", false);
            assert_eq!(config.is_some(), is_known, "{left}");
        }
    }

    #[test]
    fn the_directory_of_two_files_is_the_innermost_one() {
        let of = directory_of_both;
        assert_eq!(of("c:/w/a/x.veld", "c:/w/a/b/y.veld"), "c:/w/a");
        assert_eq!(of("c:/w/ab/x.veld", "c:/w/a/x.veld"), "c:/w");
        assert_eq!(of("c:/w/x.veld", "d:/w/x.veld"), "");
    }
    #[test]
    fn an_incomplete_cache_only_blocks_renames_that_may_share_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let cache = root.join("cache/node_modules");
        fs::create_dir_all(&cache).unwrap();
        for i in 0..=MAX_SPECULATIVE_ENTRIES {
            fs::write(cache.join(format!("{i}.txt")), "").unwrap();
        }
        fs::create_dir(root.join("tools")).unwrap();
        let mut guess = Place::new(root.join("tools"), []);
        guess.certainty = Certainty::Guessed;
        guess.lost = 1;
        let search = Search::new([&guess].into_iter());
        let mentions = Mentions {
            saved: search.on_disk(&[root.to_owned()]).into(),
            ..Mentions::new([&guess].into_iter(), |_| false)
        };
        assert_eq!(mentions.saved.unread.len(), 1);
        let possible_reader = path_key(&root.join("cache/contract.veld"));
        let unrelated_reader = path_key(&root.join("app/contract.veld"));
        assert!(
            mentions
                .config_of("Test", &possible_reader, false)
                .is_some()
        );
        assert!(
            mentions
                .config_of("Test", &unrelated_reader, false)
                .is_none()
        );
    }
    #[test]
    fn oversized_reads_still_spend_the_aggregate_byte_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let too_large = tmp.path().join("oversized.veld");
        let small = tmp.path().join("small.veld");
        fs::write(&too_large, b"ninebytes").unwrap();
        fs::write(&small, b"x").unwrap();
        let mut search = Search {
            bytes: MAX_SCAN_BYTES - 8,
            ..Search::new(std::iter::empty())
        };
        assert!(search.read_text(&too_large).is_none());
        assert_eq!(search.bytes, MAX_SCAN_BYTES);
        assert!(search.read_text(&small).is_none());
        assert_eq!(search.found.unread.len(), 2);
    }
}
