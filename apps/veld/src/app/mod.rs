//! The application around a generated server: where its code lives, what it holds, and which
//! generated interfaces it must implement. Shared by `generate --stubs` and `check --impl`.

pub mod stubs;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use veld_codegen::handlers::{Handlers, Part};
use veld_ir::Ir;
use veld_project::config::{EmitterRef, Project, TargetSpec};
use veld_project::output::Manifest;

use crate::error::user;
use crate::pipeline;

/// The language an application writes its handlers in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    TypeScript,
    Java,
    Rust,
}

impl Language {
    fn of(target: &TargetSpec) -> Option<Language> {
        match &target.emitter {
            EmitterRef::Builtin(id) => match id.as_str() {
                "node" => Some(Language::TypeScript),
                "java" => Some(Language::Java),
                "rust" => Some(Language::Rust),
                _ => None,
            },
            EmitterRef::Plugin(_) => None,
        }
    }

    /// The files that make a directory the root of an application.
    fn markers(self) -> &'static [&'static str] {
        match self {
            Language::TypeScript => &["package.json", "tsconfig.json"],
            Language::Java => &["pom.xml", "build.gradle.kts", "build.gradle"],
            Language::Rust => &["Cargo.toml"],
        }
    }

    fn extensions(self) -> &'static [&'static str] {
        match self {
            Language::TypeScript => &["ts", "tsx", "mts", "cts"],
            Language::Java => &["java"],
            Language::Rust => &["rs"],
        }
    }
}

/// One file of the application.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: PathBuf,
    pub text: String,
}

impl SourceFile {
    /// Whether `name` occurs as a whole word.
    pub fn mentions(&self, name: &str) -> bool {
        mentions(&self.text, name)
    }

    /// The 1-based line of the first occurrence of `needle`.
    pub fn line_of(&self, needle: &str) -> Option<u32> {
        let at = self.text.find(needle)?;
        let before = self.text.get(..at)?.matches('\n').count();
        u32::try_from(before + 1).ok()
    }
}

/// Whether `name` occurs in `text` as a whole word.
pub fn mentions(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    text.match_indices(name).any(|(at, _)| {
        let before = text.get(..at).and_then(|t| t.chars().next_back());
        let after = text.get(at + name.len()..).and_then(|t| t.chars().next());
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}

/// The application of one server target.
#[derive(Debug)]
pub struct App<'a> {
    pub target: &'a TargetSpec,
    pub language: Language,
    /// The directory of its build file, or of its member when it has none.
    pub dir: PathBuf,
    /// Where its own code goes.
    pub source_dir: PathBuf,
    pub handlers: Handlers,
    /// Every file Veld generated in the workspace: no part of the application.
    generated: BTreeSet<PathBuf>,
}

impl<'a> App<'a> {
    /// `None` for a target whose generator does not say what an application writes: a client, a
    /// plugin.
    pub fn of(project: &Project, ir: &Ir, target: &'a TargetSpec) -> Result<Option<App<'a>>> {
        let Some(language) = Language::of(target) else {
            return Ok(None);
        };
        let job = pipeline::build_job(project, ir, target).map_err(|e| user(e.join("\n")))?;
        let Some(handlers) = pipeline::job_handlers(ir, &job) else {
            return Ok(None);
        };
        let member = || project.member(&target.member).map(|m| m.dir.clone());
        let dir = crate::setup::app_dir(project, target, language.markers())
            .or_else(member)
            .unwrap_or_else(|| project.root.clone());
        Ok(Some(App {
            target,
            language,
            source_dir: source_dir(language, &dir, &target.out),
            dir,
            handlers,
            generated: generated_files(project),
        }))
    }

    /// The application's own source files, in a stable order.
    pub fn sources(&self) -> Vec<SourceFile> {
        let mut out = Vec::new();
        self.walk(&self.dir, &mut out);
        if !self.source_dir.starts_with(&self.dir) {
            self.walk(&self.source_dir, &mut out);
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    fn walk(&self, dir: &Path, out: &mut Vec<SourceFile>) {
        const SKIPPED: [&str; 5] = ["node_modules", "target", "dist", "build", "out"];
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !name.starts_with('.') && !SKIPPED.contains(&name.as_str()) {
                    self.walk(&path, out);
                }
                continue;
            }
            let ours = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| self.language.extensions().contains(&e));
            if !kind.is_file() || !ours || self.generated.contains(&path) {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path) {
                out.push(SourceFile { path, text });
            }
        }
    }

    /// The generated Java files of this target.
    pub fn generated_java(&self) -> Vec<PathBuf> {
        let own = |p: &&PathBuf| {
            p.starts_with(&self.target.out) && p.extension().is_some_and(|e| e == "java")
        };
        self.generated.iter().filter(own).cloned().collect()
    }

    pub fn is_generated(&self, path: &Path) -> bool {
        self.generated.contains(path)
    }
}

/// The files that name the interface of `part` or what it is passed to.
pub fn uses<'s>(sources: &'s [SourceFile], part: &Part) -> Vec<&'s SourceFile> {
    sources
        .iter()
        .filter(|s| s.mentions(&part.type_name) || s.mentions(&part.entry))
        .collect()
}

/// Where the application's own code goes: next to the generated code when that is inside the
/// source directory, else the source directory itself.
fn source_dir(language: Language, app: &Path, out: &Path) -> PathBuf {
    match language {
        Language::TypeScript => {
            let src = app.join("src");
            match out.parent() {
                Some(parent) if parent.starts_with(&src) => parent.to_path_buf(),
                _ => src,
            }
        }
        Language::Java => out
            .ancestors()
            .find(|d| d.ends_with("src/main/java"))
            .map_or_else(|| app.join("src/main/java"), Path::to_path_buf),
        Language::Rust => app.join("src"),
    }
}

fn generated_files(project: &Project) -> BTreeSet<PathBuf> {
    let mut all = BTreeSet::new();
    for target in &project.targets {
        if let Ok(Some(manifest)) = Manifest::load(&target.out) {
            all.extend(manifest.files.keys().map(|rel| join(&target.out, rel)));
        }
    }
    all
}

/// `base` and a relative path with `/`, component by component, so it equals a walked path.
pub fn join(base: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(base.to_path_buf(), |p, part| p.join(part))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mention_is_a_whole_word() {
        assert!(mentions("const x: BookingsService = {", "BookingsService"));
        assert!(!mentions("MyBookingsService", "BookingsService"));
        assert!(!mentions("BookingsServiceImpl", "BookingsService"));
        assert!(mentions(
            "a BookingsServiceImpl b BookingsService",
            "BookingsService"
        ));
    }

    #[test]
    fn code_goes_next_to_the_output_only_inside_the_source_directory() {
        let dir = |l, out: &str| source_dir(l, Path::new("app"), Path::new(out));
        let ts = Language::TypeScript;
        assert_eq!(dir(ts, "app/src/generated"), Path::new("app/src"));
        assert_eq!(dir(ts, "app/src/api/gen"), Path::new("app/src/api"));
        assert_eq!(dir(ts, "app/generated/server"), Path::new("app/src"));
        assert_eq!(
            dir(Language::Rust, "app/generated/server"),
            Path::new("app/src")
        );
        let java = Language::Java;
        assert_eq!(
            dir(java, "app/src/main/java"),
            Path::new("app/src/main/java")
        );
        assert_eq!(dir(java, "app/target/gen"), Path::new("app/src/main/java"));
    }
}
