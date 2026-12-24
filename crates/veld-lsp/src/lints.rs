//! What `veld check` reports besides the compiler's diagnostics: lint findings (`L####`) and
//! examples that cannot be completed (`E0953`). The rules, their levels and their messages are
//! the ones of `veld-tools` and `veld-rules`; this only finds the place in an open project.
//!
//! Like the command, it looks at a contract that compiles. While there are errors the findings
//! of an earlier version would point at the wrong lines, so there are none.

use std::collections::BTreeMap;

use lsp_types::{Diagnostic, DiagnosticSeverity, Position};
use veld_compiler::syntax::lexer::{Tok, Token, lex};
use veld_compiler::{FileId, Span};
use veld_ir::{Ir, Origin, PackageKind};
use veld_tools::lint::{LintIssue, LintLevel, lint};

use crate::diag;
use crate::workspace::{AD_HOC_PACKAGE, Analysis};

/// The findings with the file each one is in.
#[must_use]
pub fn findings(a: &Analysis) -> Vec<(FileId, Diagnostic)> {
    let Some(ir) = a.index.ir.as_ref().filter(|_| !a.has_errors()) else {
        return Vec::new();
    };
    let mut out = broken_examples(a, ir);
    let Some(Ok(config)) = &a.lint else {
        return out;
    };
    // Findings of same-named files in two packages differ only in the package, which the IR does
    // not record: they are dealt out in the order of the packages.
    let mut seen: BTreeMap<(&str, &str, u32, u32), usize> = BTreeMap::new();
    let issues = lint(ir, config);
    for issue in &issues {
        let o = &issue.origin;
        let nth = seen
            .entry((issue.rule, &o.file, o.line, o.col))
            .or_default();
        let files = files_of(a, issue);
        if let Some(file) = files.get(*nth).or(files.last()) {
            out.extend(diagnostic(a, *file, issue).map(|d| (*file, d)));
        }
        *nth += 1;
    }
    out
}

/// The files an issue can be in: those with its path that declare its subject.
fn files_of(a: &Analysis, issue: &LintIssue) -> Vec<FileId> {
    let named: Vec<_> = a
        .index
        .files
        .iter()
        .filter(|f| f.rel_path == issue.origin.file && f.package != AD_HOC_PACKAGE)
        .filter(|f| matches!(f.package_kind, PackageKind::Service | PackageKind::Library))
        .collect();
    // `Orders.getOrder`, or `package:file` for a finding about the file itself.
    let first = issue.subject.split('.').next().unwrap_or_default();
    let of_package = issue.subject.split_once(':').map(|(package, _)| package);
    let declaring = named.iter().filter(|f| match of_package {
        Some(package) => f.package == package,
        None => f.ast.decls.iter().any(|d| d.name().name == first),
    });
    let declaring: Vec<FileId> = declaring.map(|f| f.id).collect();
    if declaring.is_empty() {
        return named.iter().map(|f| f.id).collect();
    }
    declaring
}

fn diagnostic(a: &Analysis, file: FileId, issue: &LintIssue) -> Option<Diagnostic> {
    let severity = match issue.level {
        LintLevel::Error => DiagnosticSeverity::ERROR,
        LintLevel::Warn | LintLevel::Off => DiagnosticSeverity::WARNING,
    };
    let message = format!("{}\nnote: lint rule `{}`", issue.message, issue.rule);
    let name = issue.subject.rsplit('.').next().unwrap_or_default();
    let span = span_at(a, file, &issue.origin, name)?;
    let mut d = diag::plain(&message, severity, Some(issue.code));
    d.range = a.lines(file)?.range(span.start as usize, span.end as usize);
    Some(d)
}

/// From the place of a finding to the end of `name` on that line, or of the word that is there.
fn span_at(a: &Analysis, file: FileId, origin: &Origin, name: &str) -> Option<Span> {
    let line_start = a
        .lines(file)?
        .offset(Position::new(origin.line.checked_sub(1)?, 0));
    let text = a.index.sources.text(file)?.get(line_start..)?;
    let line = text.lines().next().unwrap_or_default();
    // An origin counts characters, from 1.
    let before = line.chars().take((origin.col as usize).saturating_sub(1));
    let column: usize = before.map(char::len_utf8).sum();
    // The rest of the line is enough: a finding starts at a word, never inside a comment.
    let tokens = lex(line.get(column..)?, file).tokens;
    let named = |t: &&Token| matches!(&t.tok, Tok::Ident(n) if n == name);
    let word = tokens.iter().find(named).or(tokens.first());
    let start = line_start + column;
    let end = word.map_or(start, |t| start + t.span.end as usize);
    Some(Span::new(file, start, end))
}

/// `E0953`: values an example leaves out that cannot be filled in, or that break an invariant.
fn broken_examples(a: &Analysis, ir: &Ir) -> Vec<(FileId, Diagnostic)> {
    let failed = ir.examples.iter().filter_map(|ex| {
        let filled = match ex.event {
            Some(_) => veld_rules::fill_event_example(ir, ex).map(|_| ()),
            None => veld_rules::fill_example(ir, ex).map(|_| ()),
        };
        Some((ex, filled.err().filter(|e| e.code() == "E0953")?))
    });
    failed
        .filter_map(|(ex, error)| {
            let package = &ir.package(ex.package).name;
            let mut files = a.index.files.iter();
            let file = files.find(|f| f.rel_path == ex.origin.file && f.package == *package)?;
            let span = span_at(a, file.id, &ex.origin, "")?;
            let code = Some(error.code());
            let mut d = diag::plain(&error.to_string(), DiagnosticSeverity::ERROR, code);
            let lines = a.lines(file.id)?;
            d.range = lines.range(span.start as usize, span.end as usize);
            Some((file.id, d))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::{self, RenameError};
    use crate::workspace::Workspace;
    use lsp_types::{NumberOrString, Range};
    use std::fs;
    use std::path::Path;
    use veld_project::packages::{self, LockedPackage, Lockfile};

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    /// Every published diagnostic as `file:line code`, sorted.
    fn published(a: &Analysis) -> Vec<String> {
        let mut out = Vec::new();
        for (uri, list) in diag::all(a) {
            let file = uri.as_str().rsplit('/').next().unwrap().to_owned();
            out.extend(list.iter().map(|d| {
                let code = match &d.code {
                    Some(NumberOrString::String(c)) => c.as_str(),
                    _ => "-",
                };
                format!("{file}:{} {code}", d.range.start.line + 1)
            }));
        }
        out.sort();
        out
    }

    const TOML: &str = "[service]\nname = \"p\"\n";
    const UNUSED: &str = "/// Spare.\nmodel Spare {\n  id: uuid\n}\n";

    #[test]
    fn findings_follow_the_unsaved_text_and_the_unsaved_config() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            &[("veld.toml", TOML), ("contracts/a.veld", UNUSED)],
        );
        let (toml, file) = (
            tmp.path().join("veld.toml"),
            tmp.path().join("contracts/a.veld"),
        );
        let mut ws = Workspace::new(Some(tmp.path().to_path_buf()));
        assert_eq!(published(&ws.analyze(None)), ["a.veld:2 L0001"]);
        // One line further down, then gone while the text has an error, then back.
        ws.open(&file, format!("\n{UNUSED}"));
        assert_eq!(published(&ws.analyze(None)), ["a.veld:3 L0001"]);
        ws.open(&file, UNUSED.replace("uuid", "uid"));
        assert_eq!(published(&ws.analyze(None)), ["a.veld:3 E0205"]);
        ws.close(&file);
        for (level, expected) in [("\"off\"", 0), ("\"warn\"", 1), ("\"error\"", 1)] {
            ws.open(&toml, format!("{TOML}[lint]\nunused-model = {level}\n"));
            let a = ws.analyze(None);
            assert_eq!(published(&a).len(), expected, "{level}");
        }
        ws.open(&toml, format!("{TOML}[lint]\nunused-modle = \"off\"\n"));
        let a = ws.analyze(None);
        assert_eq!(published(&a), ["veld.toml:1 -"]);
        assert!(matches!(&a.lint, Some(Err(e)) if e.to_string().contains("unused-modle")));
        ws.close(&toml);
        assert_eq!(published(&ws.analyze(None)), ["a.veld:2 L0001"]);
    }

    #[test]
    fn a_finding_covers_its_name() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            &[("veld.toml", TOML), ("contracts/a.veld", UNUSED)],
        );
        let a = Workspace::new(Some(tmp.path().to_path_buf())).analyze(None);
        let [(_, d)] = &findings(&a)[..] else {
            panic!("one finding");
        };
        let expected = Range::new(Position::new(1, 6), Position::new(1, 11));
        assert_eq!(d.range, expected);
        assert!(d.message.contains("`unused-model`"), "{}", d.message);
    }

    #[test]
    fn files_with_one_name_in_two_packages_keep_their_findings() {
        let tmp = tempfile::tempdir().unwrap();
        let member = "[service]\ncontracts = \".\"\n";
        write(
            tmp.path(),
            &[
                (
                    "veld.toml",
                    "[workspace]\nname = \"w\"\nmembers = [\"one\", \"two\"]\n",
                ),
                ("one/veld.toml", member),
                ("two/veld.toml", member),
                ("one/m.veld", UNUSED),
                ("two/m.veld", &UNUSED.replace("Spare {", "Other {")),
                ("one/same.veld", &UNUSED.replace("Spare {", "Same {")),
                ("two/same.veld", &UNUSED.replace("Spare {", "Same {")),
            ],
        );
        let a = Workspace::new(Some(tmp.path().to_path_buf())).analyze(None);
        for name in ["one/m.veld", "two/m.veld", "one/same.veld", "two/same.veld"] {
            let file = a.file_for(&tmp.path().join(name)).unwrap();
            let count = findings(&a).iter().filter(|(f, _)| *f == file).count();
            assert_eq!(count, 1, "{name}");
        }
    }

    #[test]
    fn loose_files_are_not_linted() {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), &[("a.veld", UNUSED)]);
        let a = Workspace::new(Some(tmp.path().to_path_buf())).analyze(None);
        assert_eq!(published(&a), Vec::<String>::new());
    }

    /// Installs registry packages of one file each: name, dependencies, file and text.
    fn install(root: &Path, installed: &[(&str, &[&str], &str, &str)]) {
        let packages = installed.iter().map(|(name, dependencies, _, _)| {
            let dependencies = dependencies.iter().map(|d| (*d).to_owned()).collect();
            LockedPackage {
                name: (*name).to_owned(),
                version: "1.0.0".into(),
                sha256: "ab".repeat(32),
                registry: "https://r.example".into(),
                dependencies,
            }
        });
        let lock = Lockfile {
            packages: packages.collect(),
        };
        write(root, &[(packages::LOCK_FILE, &lock.to_toml())]);
        for (name, _, file, text) in installed {
            let dir = packages::cache_dir(root, name, "1.0.0").unwrap();
            write(&dir, &[(packages::MANIFEST_FILE, "")]);
            write(&dir.join(packages::CONTRACTS_DIR), &[(file, text)]);
        }
    }

    #[test]
    fn a_dependency_of_a_dependency_cannot_be_imported() {
        let tmp = tempfile::tempdir().unwrap();
        let toml = format!("{TOML}\n[dependencies]\n\"@acme/billing\" = \"^1.0.0\"\n");
        let contract =
            format!("use @acme/money:cash.{{Coin}}\n{UNUSED}model Till {{\n  c: Coin\n}}\n");
        write(
            tmp.path(),
            &[("veld.toml", &toml), ("contracts/a.veld", &contract)],
        );
        let bill = "use @acme/money:cash.{Coin}\nmodel Bill {\n  total: Coin\n}\n";
        let cash = "model Coin {\n  cents: int\n}\n";
        install(
            tmp.path(),
            &[
                ("@acme/billing", &["@acme/money"], "bill.veld", bill),
                ("@acme/money", &[], "cash.veld", cash),
            ],
        );
        let a = Workspace::new(Some(tmp.path().to_path_buf())).analyze(None);
        // The unused models are not reported: `veld check` stops at the error too.
        assert_eq!(published(&a), ["a.veld:1 E0206"]);
    }

    #[test]
    fn an_installed_dependency_resolves_and_is_neither_linted_nor_renamed() {
        let tmp = tempfile::tempdir().unwrap();
        let contract = "use @acme/money:cash.{Coin}\n\n/// The till.\n@auth(none)\nservice Till at \"/t\" {\n  /// All coins.\n  get \"/\" coins() -> Coin[]\n}\n";
        let toml = format!("{TOML}\n[dependencies]\n\"@acme/money\" = \"^1.0.0\"\n");
        write(
            tmp.path(),
            &[("veld.toml", &toml), ("contracts/a.veld", contract)],
        );
        let missing = Workspace::new(Some(tmp.path().to_path_buf())).analyze(None);
        assert_eq!(published(&missing), ["a.veld:1 E0203"]);

        let cash = "model Coin {\n  bad_name: int\n}\nmodel Unused {\n  x: int\n}\n";
        install(tmp.path(), &[("@acme/money", &[], "cash.veld", cash)]);
        let a = Workspace::new(Some(tmp.path().to_path_buf())).analyze(None);
        assert_eq!(published(&a), Vec::<String>::new());
        let file = a.file_for(&tmp.path().join("contracts/a.veld")).unwrap();
        let at = u32::try_from(contract.find("Coin[]").unwrap()).unwrap();
        let refused = nav::rename(&a, file, at, "Token").unwrap_err();
        assert!(matches!(refused, RenameError::Prelude(_)), "{refused}");
    }
}
