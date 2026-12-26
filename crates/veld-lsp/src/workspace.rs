//! The workspace model: `veld.toml`, open buffers over disk contents, and the analysis of
//! the whole project, which is recomputed from scratch on every change.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lsp_types::Uri;
use veld_compiler::index::{self, Index};
use veld_compiler::{CompileInput, FileId, PackageInput, SourceFile};
use veld_ir::PackageKind;
use veld_project::config::{self, CONFIG_FILE, Project};
use veld_project::packages::PackagesError;
use veld_tools::lint::{LintConfig, UnknownRule};

use crate::mentions::Mentions;
use crate::places::is_missing;
use crate::project_checks;
use crate::text::LineIndex;
use crate::uri::{dir_key, path_key, path_to_uri};

/// Name of the package that holds `.veld` files that belong to no configured package.
pub const AD_HOC_PACKAGE: &str = "_adhoc";

const MAX_AD_HOC_FILES: usize = 500;
const MAX_AD_HOC_DEPTH: usize = 6;
const SKIP_DIRS: [&str; 5] = ["node_modules", "target", ".git", "dist", "build"];

/// An open editor buffer.
#[derive(Debug, Clone)]
struct Buffer {
    path: PathBuf,
    text: String,
}

/// Open buffers and the workspace root.
#[derive(Debug, Default)]
pub struct Workspace {
    pub root: Option<PathBuf>,
    /// Directories whose contracts are part of other projects, by their keys.
    taken: Vec<String>,
    /// Directories that are taken for packages while the `veld.toml` does not tell them.
    likely: Vec<PathBuf>,
    buffers: BTreeMap<String, Buffer>,
}

/// Where a file of the analysis lives.
#[derive(Debug)]
pub struct FileMeta {
    pub path: Option<PathBuf>,
    pub uri: Option<Uri>,
    pub lines: LineIndex,
}

/// Signatures from the last compilation that had no errors.
#[derive(Debug, Clone, Default)]
pub struct Sigs {
    /// Qualified declaration name to `sig`.
    pub decls: BTreeMap<String, String>,
    /// (service, endpoint) to the operation `sig`.
    pub ops: BTreeMap<(String, String), String>,
    /// Rule identities, by the keys `rule_key`, `statement_key` and `policy_key` build.
    pub rule_ids: BTreeMap<String, String>,
}

/// The key of an invariant: its declaration (qualified) and its name.
#[must_use]
pub fn rule_key(qualified: &str, rule: &str) -> String {
    format!("rule {qualified}.{rule}")
}

/// The key of a `require`, an `ensure` or a `transition` of an endpoint: `kind` is the word and
/// `index` the position among the statements of that kind (0 for a `transition`).
#[must_use]
pub fn statement_key(service: &str, endpoint: &str, kind: &str, index: usize) -> String {
    format!("{service}.{endpoint} {kind} {index}")
}

/// The key of a policy: its package and its name.
#[must_use]
pub fn policy_key(package: &str, name: &str) -> String {
    format!("policy {package}:{name}")
}

impl Sigs {
    fn from_ir(ir: &veld_ir::Ir) -> Self {
        let decls = ir
            .decls
            .iter()
            .map(|d| (d.qualified.clone(), d.sig.clone()))
            .collect();
        let ops = ir
            .services
            .iter()
            .flat_map(|s| {
                s.endpoints
                    .iter()
                    .map(|e| ((s.name.clone(), e.name.clone()), e.sig.clone()))
            })
            .collect();
        Self {
            decls,
            ops,
            rule_ids: rule_ids(ir),
        }
    }
}

fn rule_ids(ir: &veld_ir::Ir) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for d in &ir.decls {
        for r in d.rules().iter().filter(|r| r.inherited_from.is_none()) {
            out.insert(rule_key(&d.qualified, &r.name), r.id.clone());
        }
    }
    for s in &ir.services {
        for e in &s.endpoints {
            let rules = &e.rules;
            for (i, r) in rules.requires.iter().enumerate() {
                out.insert(statement_key(&s.name, &e.name, "require", i), r.id.clone());
            }
            for (i, r) in rules.ensures.iter().enumerate() {
                out.insert(statement_key(&s.name, &e.name, "ensure", i), r.id.clone());
            }
            if let Some(t) = &rules.transition {
                out.insert(
                    statement_key(&s.name, &e.name, "transition", 0),
                    t.id.clone(),
                );
            }
        }
    }
    for p in &ir.policies {
        out.insert(
            policy_key(&ir.package(p.package).name, &p.name),
            p.id.clone(),
        );
    }
    out
}

/// One analysis of the whole workspace.
#[derive(Debug)]
pub struct Analysis {
    pub index: Index,
    /// Indexed by `FileId.0`.
    pub files: Vec<FileMeta>,
    /// The files by the key of their path. Packages that read one directory have a copy each.
    by_key: BTreeMap<String, Vec<FileId>>,
    /// The files that another package, or another project of the window, has as well.
    shared: BTreeSet<FileId>,
    /// The files that a project of the window may have as well, whose config has a mistake, and
    /// that config.
    unsure: BTreeMap<FileId, String>,
    /// What a project of the window may use of which it is not known what it needs.
    mentions: Arc<Mentions>,
    pub sigs: Sigs,
    /// True when `sigs` come from an earlier, successful compilation.
    pub sigs_stale: bool,
    /// The `veld.toml` that was used, if any, and why it could not be loaded.
    pub config_path: Option<PathBuf>,
    pub config_error: Option<String>,
    /// The packages each service package consumes (`consumes` of `veld.toml`): the services a
    /// saga may call.
    pub consumes: BTreeMap<String, Vec<String>>,
    /// The directory of message catalogs of each service package. Their keys spell the names of
    /// declarations, services, endpoints and policies (`spec/platform.md` section 22).
    pub catalogs: BTreeMap<String, PathBuf>,
    /// The `[lint]` levels, or the rule in them that does not exist. `None` without a project:
    /// loose files are not linted, as `veld check` needs a `veld.toml`.
    pub lint: Option<Result<LintConfig, UnknownRule>>,
    /// The packages, from an earlier analysis while the `veld.toml` has a mistake.
    project: Option<Project>,
    /// What was compiled, kept so that a rename can be tried before it is offered.
    input: CompileInput,
    prefixes: BTreeMap<String, String>,
}

impl Analysis {
    /// The index of this project with some files replaced: `texts` holds the new text by file.
    /// Nothing is written and nothing else of the analysis changes.
    #[must_use]
    pub fn index_with(&self, texts: &BTreeMap<FileId, String>) -> Index {
        let mut input = self.input.clone();
        for (id, text) in texts {
            let Some(f) = self.index.file(*id) else {
                continue;
            };
            let packages = input.packages.iter_mut().filter(|p| p.name == f.package);
            let mut files = packages.flat_map(|p| &mut p.files);
            if let Some(source) = files.find(|s| s.path == f.rel_path) {
                source.text.clone_from(text);
            }
        }
        index::index_prefixed(&input, &self.prefixes)
    }

    /// True when there is a `veld.toml` that could not be loaded, or whose contracts could not all
    /// be read: files of the project are missing here.
    #[must_use]
    pub fn has_broken_config(&self) -> bool {
        self.config_path.is_some() && self.lint.is_none()
    }

    /// True when the packages are known: from the `veld.toml`, or from before its mistake.
    #[must_use]
    pub fn has_packages(&self) -> bool {
        self.project.is_some()
    }

    /// True when `veld check` would stop with an error of the compiler.
    #[must_use]
    pub fn has_errors(&self) -> bool {
        let mut found = self.index.diagnostics.iter();
        found.any(veld_compiler::Diagnostic::is_error)
    }

    /// Adds what [`project_checks`] finds. Catalogs become files with a place, so that their
    /// problems are shown in them, but they are not contracts: no request finds one by its path.
    fn check_project(&mut self, project: &Project) {
        let checked = match project_checks::run(project, &self.input, &self.prefixes) {
            Ok(Some(checked)) => checked,
            Ok(None) => return,
            Err(message) => {
                self.config_error.get_or_insert(message);
                return;
            }
        };
        let sources = checked.output.sources;
        let catalogs = (self.files.len()..).map_while(|i| {
            let id = FileId(u32::try_from(i).ok()?);
            Some((checked.paths.get(sources.path(id)?)?, sources.text(id)?))
        });
        let catalogs: Vec<FileMeta> = catalogs
            .map(|(path, text)| FileMeta {
                uri: path_to_uri(path),
                path: Some(path.clone()),
                lines: LineIndex::new(text),
            })
            .collect();
        self.files.extend(catalogs);
        for d in checked.output.diagnostics {
            if !self.index.diagnostics.contains(&d) {
                self.index.diagnostics.push(d);
            }
        }
        self.index.sources = sources;
    }

    #[must_use]
    pub fn meta(&self, id: FileId) -> Option<&FileMeta> {
        self.files.get(id.0 as usize)
    }

    #[must_use]
    pub fn file_for(&self, path: &Path) -> Option<FileId> {
        self.by_key.get(&path_key(path))?.last().copied()
    }

    /// The keys (`path_key`) of the files that have a path.
    pub fn file_keys(&self) -> impl Iterator<Item = &String> {
        self.by_key.keys()
    }

    /// Keeps which of the files are in several packages, or in several projects: `keys`.
    pub fn mark_shared(&mut self, keys: &BTreeSet<String>) {
        let files = self.by_key.iter();
        let shared = files.filter(|(key, ids)| ids.len() > 1 || keys.contains(*key));
        self.shared = shared.flat_map(|(_, ids)| ids).copied().collect();
    }

    /// Keeps for each file, by its key, the config with a mistake whose project may read it, and
    /// what such a project may use of the others.
    pub(crate) fn mark_unsure(
        &mut self,
        config_of: impl Fn(&str) -> Option<String>,
        mentions: Arc<Mentions>,
    ) {
        self.mentions = mentions;
        let files = self.by_key.iter();
        let unsure = files.filter_map(|(key, ids)| Some((config_of(key)?, ids)));
        self.unsure = unsure
            .flat_map(|(config, ids)| ids.iter().map(move |id| (*id, config.clone())))
            .collect();
    }

    /// The config that has to be mended before it is known who reads this file.
    #[must_use]
    pub fn unsure(&self, id: FileId) -> Option<&str> {
        self.unsure.get(&id).map(String::as_str)
    }

    /// The config that has to be mended before it is known who else uses a name that is declared
    /// in this file, or may be declared with it. `is_imported` when a contract needs an import to
    /// use it.
    #[must_use]
    pub fn mentioned(&self, name: &str, declared_in: FileId, is_imported: bool) -> Option<&str> {
        let path = self.meta(declared_in)?.path.as_ref()?;
        let file = path_key(path);
        self.mentions.config_of(name, &file, is_imported)
    }

    /// The copies of a file that is in several packages or projects. None of any other file.
    pub fn shared_copies(&self, path: &Path) -> impl Iterator<Item = FileId> {
        let copies = self.by_key.get(&path_key(path)).into_iter().flatten();
        copies.copied().filter(|id| self.is_shared(*id))
    }

    /// Whether another package, or another project of the window, has this file as well.
    #[must_use]
    pub fn is_shared(&self, id: FileId) -> bool {
        self.shared.contains(&id)
    }

    #[must_use]
    pub fn lines(&self, id: FileId) -> Option<&LineIndex> {
        self.meta(id).map(|m| &m.lines)
    }

    #[must_use]
    pub fn uri(&self, id: FileId) -> Option<&Uri> {
        self.meta(id)?.uri.as_ref()
    }
}

impl Workspace {
    #[must_use]
    pub fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            taken: Vec::new(),
            likely: Vec::new(),
            buffers: BTreeMap::new(),
        }
    }

    /// Leaves the contracts of `taken` to their own projects when it looks for loose files.
    #[must_use]
    pub fn without(self, taken: Vec<String>) -> Self {
        Self { taken, ..self }
    }

    /// Takes each of these directories, the innermost first, for a package while the `veld.toml`
    /// has a mistake and there is no earlier analysis that knows the packages.
    #[must_use]
    pub fn with_likely(self, likely: Vec<PathBuf>) -> Self {
        Self { likely, ..self }
    }

    pub fn open(&mut self, path: &Path, text: String) {
        self.buffers.insert(
            path_key(path),
            Buffer {
                path: path.to_path_buf(),
                text,
            },
        );
    }

    pub fn close(&mut self, path: &Path) {
        self.buffers.remove(&path_key(path));
    }

    #[must_use]
    pub fn buffer_text(&self, path: &Path) -> Option<&str> {
        self.buffers.get(&path_key(path)).map(|b| b.text.as_str())
    }

    /// Analyses the project. `prev` supplies what this analysis cannot know: the signatures while
    /// the contracts have errors, and the packages while the `veld.toml` has a mistake.
    #[must_use]
    pub fn analyze(&self, prev: Option<&Analysis>) -> Analysis {
        let (loaded, config_path, mut config_error) = self.load_project();
        let mut is_loaded = loaded.is_some() && config_error.is_none();
        let has_mistake = !is_loaded;
        let before = prev
            .filter(|_| config_path.is_some())
            .and_then(|a| a.project.as_ref());
        let project = match loaded {
            Some(mut current) => {
                if has_mistake && let Some(before) = before.filter(|p| p.file == current.file) {
                    recover_missing_roots(&mut current, before);
                }
                Some(current)
            }
            None => before.cloned(),
        };
        let mut builder = InputBuilder::default();
        if let Some(p) = &project {
            let unread = self.add_project_files(p, &mut builder);
            is_loaded &= unread.is_none();
            config_error = config_error.or(unread);
        }
        if has_mistake {
            // The packages from before the mistake are not all: a member that is new, or one that
            // the workspace excludes, is in none of them.
            let root = self.root.iter().filter(|_| project.is_none());
            self.add_loose_files(self.likely.iter().chain(root), &mut builder);
        }
        self.add_open_files(&mut builder);
        let (mut input, paths) = builder.finish(project.as_ref());
        match project.as_ref().map(installed_packages) {
            Some(Ok(packages)) => input.packages.extend(packages),
            Some(Err(e)) => {
                config_error.get_or_insert(e.to_string());
            }
            None => {}
        }
        let prefixes = project.as_ref().map(Project::prefixes).unwrap_or_default();
        let consumes = input.consumes.clone();
        let index = index::index_prefixed(&input, &prefixes);
        let (sigs, stale) = match &index.ir {
            Some(ir) => (Sigs::from_ir(ir), false),
            None => (prev.map(|a| a.sigs.clone()).unwrap_or_default(), true),
        };
        let (files, by_key) = file_table(&index, &paths);
        let mut analysis = Analysis {
            index,
            files,
            by_key,
            shared: BTreeSet::new(),
            unsure: BTreeMap::new(),
            mentions: Arc::default(),
            sigs,
            sigs_stale: stale,
            config_path,
            config_error,
            consumes,
            catalogs: project.as_ref().map(catalogs).unwrap_or_default(),
            lint: None,
            project: None,
            input,
            prefixes,
        };
        analysis.mark_shared(&BTreeSet::new());
        if let Some(p) = project.as_ref().filter(|_| is_loaded) {
            analysis.lint = Some(LintConfig::from_levels(&p.lint));
            analysis.check_project(p);
        }
        analysis.project = project;
        analysis
    }

    fn load_project(&self) -> (Option<Project>, Option<PathBuf>, Option<String>) {
        let Some(root) = &self.root else {
            return (None, None, None);
        };
        let Ok(path) = config::find_config(root) else {
            return (None, None, None);
        };
        let members = RefCell::new(Vec::new());
        // An open, unsaved `veld.toml` (the root's or a member's) wins over the disk.
        let result = config::load_with(&path, &|p| {
            if p != path {
                members.borrow_mut().push(p.to_path_buf());
            }
            self.buffer_text(p).map(str::to_string)
        });
        match result {
            Ok(project) => {
                // A missing source root is a diagnostic, but the other packages still have their
                // declared names, imports and paths. Index those packages from this config.
                let error = project
                    .packages
                    .iter()
                    .find(|pkg| is_missing(&pkg.root))
                    .and_then(|pkg| config::collect_sources(pkg).err())
                    .map(|error| error.to_string());
                (Some(project), Some(path), error)
            }
            Err(e) => {
                let error = self.with_member(e.to_string(), &path, &members.into_inner());
                (None, Some(path), Some(error))
            }
        }
    }

    /// Adds which other file has the mistake. The error is shown in the root file, and one of the
    /// syntax or of a key does not name the file it is in.
    fn with_member(&self, error: String, root: &Path, members: &[PathBuf]) -> String {
        let has_it = |path: &&PathBuf| {
            let open = self.buffer_text(path).map(str::to_string);
            let text = open.or_else(|| fs::read_to_string(path).ok());
            let parsed = text.map(|text| config::FileConfig::parse(&text));
            matches!(parsed, Some(Err(e)) if e.to_string() == error)
        };
        let dir = root.parent().unwrap_or(root);
        let Some(path) = members.iter().find(has_it) else {
            return error;
        };
        // One above the root may list the root as a member, so it is read as well.
        let absolute = || path.to_string_lossy().replace('\\', "/");
        let file = relative_to(dir, path).unwrap_or_else(absolute);
        format!("{error}\nin `{file}`")
    }

    /// Adds the contracts of every package. Returns why they are not all there: one that cannot
    /// be read stops `veld check` as well, and so does a directory that does not exist.
    fn add_project_files(&self, project: &Project, b: &mut InputBuilder) -> Option<String> {
        let mut unread = None;
        for pkg in &project.packages {
            let mut files: BTreeMap<String, (PathBuf, String)> = BTreeMap::new();
            match config::collect_sources(pkg) {
                Ok(found) => {
                    let found = found.into_iter();
                    files
                        .extend(found.map(|(rel, text)| (rel.clone(), (pkg.root.join(rel), text))));
                }
                Err(_) if is_not_made_yet(&pkg.root) => {}
                Err(e) => {
                    unread.get_or_insert(e.to_string());
                }
            }
            for buf in self.buffers.values() {
                if let Some(rel) = relative_to(&pkg.root, &buf.path)
                    && rel.ends_with(".veld")
                {
                    files.insert(rel, (buf.path.clone(), buf.text.clone()));
                }
            }
            for (rel, (path, text)) in files {
                b.add(&pkg.name, rel, path, text);
            }
        }
        unread
    }

    /// No usable `veld.toml`: every `.veld` file in these directories is loose, unless a package
    /// has it already.
    fn add_loose_files<'a>(&self, dirs: impl Iterator<Item = &'a PathBuf>, b: &mut InputBuilder) {
        let mut found = Vec::new();
        for dir in dirs {
            self.walk(dir, 0, &mut found);
        }
        let mut seen = b.keys();
        found.retain(|path| seen.insert(path_key(path)));
        for path in found {
            let text = match self.buffer_text(&path) {
                Some(t) => t.to_string(),
                None => fs::read_to_string(&path).unwrap_or_default(),
            };
            self.add_loose(&path, text, b);
        }
    }

    /// Adds the open contracts that are in no package and in no directory that was searched.
    fn add_open_files(&self, b: &mut InputBuilder) {
        let used = b.keys();
        for (key, buffer) in &self.buffers {
            let is_veld = buffer.path.extension().is_some_and(|e| e == "veld");
            if is_veld && !used.contains(key) {
                self.add_loose(&buffer.path, buffer.text.clone(), b);
            }
        }
    }

    /// Adds a file to the package of the likely directory it is in, else to the ad-hoc package.
    fn add_loose(&self, path: &Path, text: String, b: &mut InputBuilder) {
        let is_around = |dir: &&PathBuf| relative_to(dir, path).is_some();
        match self.likely.iter().find(is_around) {
            Some(dir) => {
                let package = format!("{AD_HOC_PACKAGE}:{}", dir_key(dir));
                b.add_ad_hoc(&package, path, Some(dir), text);
            }
            None => b.add_ad_hoc(AD_HOC_PACKAGE, path, self.root.as_deref(), text),
        }
    }

    fn walk(&self, dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let is_too_far = depth > MAX_AD_HOC_DEPTH || out.len() >= MAX_AD_HOC_FILES;
        if is_too_far || self.taken.contains(&dir_key(dir)) {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        for e in entries {
            let path = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() && is_searched(&e.file_name()) {
                self.walk(&path, depth + 1, out);
            } else if ft.is_file() && path.extension().is_some_and(|x| x == "veld") {
                out.push(path);
            }
        }
    }
}

/// Where each file of the index lives, by its id, and the ids by path.
fn file_table(
    index: &Index,
    paths: &BTreeMap<(String, String), PathBuf>,
) -> (Vec<FileMeta>, BTreeMap<String, Vec<FileId>>) {
    let mut by_key: BTreeMap<String, Vec<FileId>> = BTreeMap::new();
    let files = index.files.iter().map(|f| {
        let path = paths.get(&(f.package.clone(), f.rel_path.clone())).cloned();
        if let Some(p) = &path {
            by_key.entry(path_key(p)).or_default().push(f.id);
        }
        FileMeta {
            uri: path.as_deref().and_then(path_to_uri),
            path,
            lines: LineIndex::new(index.sources.text(f.id).unwrap_or("")),
        }
    });
    (files.collect(), by_key)
}

/// A missing directory is often a path being edited. Keep the last readable root of that
/// package without replacing the current configuration of its healthy siblings.
fn recover_missing_roots(project: &mut Project, previous: &Project) {
    for pkg in project
        .packages
        .iter_mut()
        .filter(|pkg| is_missing(&pkg.root))
    {
        let Some(member) = project
            .members
            .iter()
            .find(|member| member.name == pkg.name)
        else {
            continue;
        };
        // Package names can be reassigned while an editor updates several members together.
        let same_member = previous
            .members
            .iter()
            .any(|old| old.name == member.name && old.file == member.file);
        if same_member
            && let Some(old) = previous
                .packages
                .iter()
                .find(|old| old.name == pkg.name && old.root.is_dir())
        {
            pkg.root.clone_from(&old.root);
        }
    }
}

/// The directory of message catalogs of each package that has one.
fn catalogs(project: &Project) -> BTreeMap<String, PathBuf> {
    let packages = project.packages.iter();
    let catalogs =
        packages.filter_map(|p| Some((p.name.clone(), p.messages.as_ref()?.dir.clone())));
    catalogs.collect()
}

/// The registry packages of `[dependencies]` that are installed. They have no path, so the
/// editor resolves names in them and never offers to change them.
fn installed_packages(project: &Project) -> Result<Vec<PackageInput>, PackagesError> {
    if project.dependencies.is_empty() {
        return Ok(Vec::new());
    }
    let installed = project.registry_packages()?.into_iter();
    let input = installed.map(|p| PackageInput {
        name: p.name,
        kind: PackageKind::Registry,
        files: p
            .sources
            .into_iter()
            .map(|(path, text)| SourceFile { path, text })
            .collect(),
        base_url: None,
    });
    Ok(input.collect())
}

/// Whether contracts are looked for in a directory with this name.
pub(crate) fn is_searched(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    !SKIP_DIRS.contains(&name.as_ref()) && !name.starts_with('.')
}

/// Whether the contracts of a new project are missing: the default directory beside a `veld.toml`.
/// `veld check` reports that too, but it is no mistake to show while somebody starts.
pub(crate) fn is_not_made_yet(contracts: &Path) -> bool {
    let is_default = contracts
        .file_name()
        .is_some_and(|name| name == "contracts");
    let config = contracts.with_file_name(CONFIG_FILE);
    is_default && config.is_file() && !contracts.exists()
}

/// `p` relative to `root` with `/` separators, when `p` is inside `root`.
fn relative_to(root: &Path, p: &Path) -> Option<String> {
    let mut rest = p.components();
    for rc in root.components() {
        let pc = rest.next()?;
        let (a, b) = (
            rc.as_os_str().to_string_lossy(),
            pc.as_os_str().to_string_lossy(),
        );
        let same = if cfg!(windows) {
            a.eq_ignore_ascii_case(&b)
        } else {
            a == b
        };
        if !same {
            return None;
        }
    }
    let parts: Vec<String> = rest
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

#[derive(Default)]
struct InputBuilder {
    packages: BTreeMap<String, Vec<SourceFile>>,
    paths: BTreeMap<(String, String), PathBuf>,
}

impl InputBuilder {
    fn add(&mut self, package: &str, rel: String, path: PathBuf, text: String) {
        self.paths.insert((package.to_string(), rel.clone()), path);
        self.packages
            .entry(package.to_string())
            .or_default()
            .push(SourceFile { path: rel, text });
    }

    fn keys(&self) -> BTreeSet<String> {
        self.paths.values().map(|p| path_key(p)).collect()
    }

    /// Adds a file to a package that no config names. The file is named by its path under `root`
    /// (or its file name).
    fn add_ad_hoc(&mut self, package: &str, path: &Path, root: Option<&Path>, text: String) {
        let mut rel = root
            .and_then(|r| relative_to(r, path))
            .or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "untitled.veld".to_string());
        while self.paths.contains_key(&(package.to_owned(), rel.clone())) {
            rel = format!("dup_{rel}");
        }
        self.add(package, rel, path.to_path_buf(), text);
    }

    fn finish(
        self,
        project: Option<&Project>,
    ) -> (CompileInput, BTreeMap<(String, String), PathBuf>) {
        let mut consumes = BTreeMap::new();
        let mut packages = Vec::new();
        let configured: Vec<_> = project.map(|p| p.packages.clone()).unwrap_or_default();
        for pkg in &configured {
            if pkg.kind == PackageKind::Service && !pkg.consumes.is_empty() {
                consumes.insert(pkg.name.clone(), pkg.consumes.clone());
            }
        }
        for (name, files) in self.packages {
            let spec = configured.iter().find(|p| p.name == name);
            packages.push(PackageInput {
                kind: spec.map_or(PackageKind::Service, |p| p.kind),
                base_url: spec.and_then(|p| p.base_url.clone()),
                name,
                files,
            });
        }
        // A configured package with no files still exists, so `consumes` stays valid.
        for pkg in configured {
            if !packages.iter().any(|p| p.name == pkg.name) {
                packages.push(PackageInput {
                    name: pkg.name,
                    kind: pkg.kind,
                    files: Vec::new(),
                    base_url: pkg.base_url,
                });
            }
        }
        (CompileInput { packages, consumes }, self.paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn project_dir() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        write(
            d,
            "veld.toml",
            "[workspace]\nname = \"shop\"\nmembers = [\"iam\", \"app\"]\n",
        );
        write(d, "iam/veld.toml", "[service]\ncontracts = \".\"\n");
        write(
            d,
            "app/veld.toml",
            "[service]\ncontracts = \".\"\nconsumes = [\"iam\"]\n",
        );
        write(d, "iam/users.veld", "model User { id: uuid }\n");
        write(
            d,
            "app/orders.veld",
            "use iam:users.{User}\nmodel Order { owner: User }\n",
        );
        tmp
    }

    #[test]
    fn maps_files_to_packages_through_the_config() {
        let tmp = project_dir();
        let ws = Workspace::new(Some(tmp.path().to_path_buf()));
        let a = ws.analyze(None);
        assert!(a.config_error.is_none());
        assert_eq!(a.index.error_count(), 0);
        let f = a.file_for(&tmp.path().join("app/orders.veld")).unwrap();
        assert_eq!(a.index.file(f).unwrap().package, "app");
        assert!(a.sigs.decls.contains_key("iam:users.User"));
        assert!(!a.sigs_stale);
    }

    #[test]
    fn buffers_override_disk_and_new_files_join_their_package() {
        let tmp = project_dir();
        let mut ws = Workspace::new(Some(tmp.path().to_path_buf()));
        let orders = tmp.path().join("app/orders.veld");
        ws.open(&orders, "model Order { owner: Nope }\n".into());
        let a = ws.analyze(None);
        assert!(a.index.diagnostics.iter().any(|d| d.is_error()));
        assert!(a.sigs_stale || a.sigs.decls.is_empty());
        let fresh = tmp.path().join("app/extra.veld");
        ws.open(&orders, "model Order { id: uuid }\n".into());
        ws.open(
            &fresh,
            "use orders.{Order}\nmodel Extra { o: Order }\n".into(),
        );
        let a = ws.analyze(None);
        assert_eq!(
            a.index.error_count(),
            0,
            "{}",
            a.index.sources.render_all(&a.index.diagnostics)
        );
        let f = a.file_for(&fresh).unwrap();
        assert_eq!(a.index.file(f).unwrap().package, "app");
    }

    #[test]
    fn files_outside_any_package_form_one_ad_hoc_package() {
        let tmp = project_dir();
        let mut ws = Workspace::new(Some(tmp.path().to_path_buf()));
        write(tmp.path(), "scratch/a.veld", "model A { b: B }\n");
        let (a_path, b_path) = (
            tmp.path().join("scratch/a.veld"),
            tmp.path().join("scratch/b.veld"),
        );
        ws.open(&a_path, "model A { b: B }\n".into());
        ws.open(&b_path, "model B { x: int }\n".into());
        let a = ws.analyze(None);
        let fa = a.file_for(&a_path).unwrap();
        let fb = a.file_for(&b_path).unwrap();
        assert_eq!(a.index.file(fa).unwrap().package, AD_HOC_PACKAGE);
        assert_eq!(a.index.file(fb).unwrap().package, AD_HOC_PACKAGE);
    }

    #[test]
    fn without_a_config_every_veld_file_under_the_root_is_loaded() {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), "a.veld", "model A { x: int }\n");
        write(tmp.path(), "sub/b.veld", "model B { a: A }\n");
        let ws = Workspace::new(Some(tmp.path().to_path_buf()));
        let a = ws.analyze(None);
        assert_eq!(
            a.index
                .files
                .iter()
                .filter(|f| f.package == AD_HOC_PACKAGE)
                .count(),
            2
        );
    }

    #[test]
    fn a_broken_config_is_reported_and_falls_back_to_ad_hoc() {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), "veld.toml", "[project\n");
        write(tmp.path(), "a.veld", "model A { x: int }\n");
        let a = Workspace::new(Some(tmp.path().to_path_buf())).analyze(None);
        assert!(a.config_error.is_some());
        assert_eq!(a.index.error_count(), 0);
    }

    #[test]
    fn signatures_survive_a_broken_edit() {
        let tmp = project_dir();
        let mut ws = Workspace::new(Some(tmp.path().to_path_buf()));
        let good = ws.analyze(None);
        ws.open(
            &tmp.path().join("iam/users.veld"),
            "model User { id: }\n".into(),
        );
        let bad = ws.analyze(Some(&good));
        assert!(bad.sigs_stale);
        assert!(bad.sigs.decls.contains_key("iam:users.User"));
    }

    #[test]
    fn relative_paths_are_component_wise() {
        assert_eq!(
            relative_to(Path::new("/r/x"), Path::new("/r/x/a/b.veld")).as_deref(),
            Some("a/b.veld")
        );
        assert!(relative_to(Path::new("/r/x"), Path::new("/r/xy/a.veld")).is_none());
    }
}
