//! Fix-its: the exact edits that repair a diagnostic (`spec/agent-cli.md` section 3).
//!
//! The semantic passes attach a [`Fix`] without looking at the source text. [`SourceMap::fixes`]
//! turns it into edits against the real text and drops a fix that does not fit it, so a consumer
//! (the CLI's JSON output, the language server) never sees an edit it cannot apply.

use veld_ir::suggest::closest;

use crate::diagnostics::{Diagnostic, FileId, SourceMap, Span};
use crate::syntax::ast::Use;

/// How sure a fix is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Applicability {
    /// It cannot change what a contract that already compiles means.
    Safe,
    /// The most likely intention; check again after applying it.
    Suggested,
}

impl Applicability {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Applicability::Safe => "safe",
            Applicability::Suggested => "suggested",
        }
    }
}

/// A repair as a semantic pass proposes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    pub title: String,
    pub applicability: Applicability,
    pub edits: Vec<FixEdit>,
}

/// One edit of a [`Fix`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixEdit {
    /// What is replaced; an empty span is an insertion.
    pub span: Span,
    pub new_text: String,
    /// The text the span must hold, when the pass knows it. The fix is dropped otherwise.
    pub expect: Option<String>,
    /// Widen the span to its whole lines (with their line break) when nothing else is on them.
    pub whole_lines: bool,
}

impl FixEdit {
    #[must_use]
    pub fn replace(span: Span, new_text: impl Into<String>) -> FixEdit {
        FixEdit {
            span,
            new_text: new_text.into(),
            expect: None,
            whole_lines: false,
        }
    }

    fn insert(file: FileId, at: u32, new_text: String) -> FixEdit {
        FixEdit::replace(
            Span {
                file,
                start: at,
                end: at,
            },
            new_text,
        )
    }

    fn expecting(mut self, text: &str) -> FixEdit {
        self.expect = Some(text.to_string());
        self
    }
}

impl Fix {
    /// Replace the word `old` at `span` with `new`.
    #[must_use]
    pub fn rename(span: Span, old: &str, new: &str) -> Fix {
        Fix {
            title: format!("replace `{old}` with `{new}`"),
            applicability: Applicability::Suggested,
            edits: vec![FixEdit::replace(span, new).expecting(old)],
        }
    }

    /// Remove import `index` of `u`: the whole `use` when it is the only one.
    #[must_use]
    pub fn remove_import(u: &Use, index: usize) -> Option<Fix> {
        let import = u.imports.get(index)?;
        let (span, whole_lines) = if u.imports.len() == 1 {
            (u.span, true)
        } else if let Some(before) = index.checked_sub(1).and_then(|i| u.imports.get(i)) {
            (after(before.span).to(import.span), false)
        } else {
            let next = u.imports.get(index + 1)?;
            (import.span.to(before(next.span)), false)
        };
        Some(Fix {
            title: format!("remove the unused import `{}`", import.name.name),
            applicability: Applicability::Safe,
            edits: vec![FixEdit {
                whole_lines,
                ..FixEdit::replace(span, "")
            }],
        })
    }
}

/// The empty span right after `s`.
fn after(s: Span) -> Span {
    Span { start: s.end, ..s }
}

/// The empty span right before `s`.
fn before(s: Span) -> Span {
    Span { end: s.start, ..s }
}

/// The edit that imports `name` from `package` (`None`: the file's own) and `module` into a file
/// with the declarations `uses`: extend a `use` of the same module, else add one after the last.
#[must_use]
pub fn import_edit(
    file: FileId,
    uses: &[Use],
    package: Option<&str>,
    module: &str,
    name: &str,
) -> FixEdit {
    let same = uses.iter().find(|u| {
        u.package.as_ref().map(|p| p.name.as_str()) == package && u.module_path() == module
    });
    if let Some(last) = same.and_then(|u| u.imports.last()) {
        return FixEdit::insert(file, last.span.end, format!(", {name}"));
    }
    let package = package.map(|p| format!("{p}:")).unwrap_or_default();
    let line = format!("use {package}{module}.{{{name}}}");
    match uses.last() {
        Some(u) => FixEdit::insert(file, u.span.end, format!("\n{line}")),
        None => FixEdit::insert(file, 0, format!("{line}\n\n")),
    }
}

/// One edit against the real source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub span: Span,
    /// The text `span` holds now.
    pub old_text: String,
    pub new_text: String,
}

/// A [`Fix`] whose edits fit the source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedFix {
    pub title: String,
    pub applicability: Applicability,
    pub edits: Vec<Edit>,
}

impl Diagnostic {
    #[must_use]
    pub fn with_fix(mut self, fix: Fix) -> Diagnostic {
        self.fixes.push(fix);
        self
    }

    /// The help `did you mean ..` and the rename that does it, when `word` is close to a candidate.
    pub(crate) fn rename_fix<'a>(
        &self,
        word: &str,
        candidates: impl IntoIterator<Item = &'a str>,
    ) -> Option<(String, Fix)> {
        let near = closest(word, candidates)?;
        let fix = Fix::rename(self.primary, word, &near);
        Some((format!("did you mean `{near}`?"), fix))
    }
}

impl SourceMap {
    /// The fixes of `d` that fit the source text, in the order the pass proposed them.
    #[must_use]
    pub fn fixes(&self, d: &Diagnostic) -> Vec<AppliedFix> {
        d.fixes.iter().filter_map(|f| self.fit(f)).collect()
    }

    fn fit(&self, fix: &Fix) -> Option<AppliedFix> {
        let mut edits = Vec::new();
        for e in &fix.edits {
            let text = self.text(e.span.file)?;
            let span = if e.whole_lines {
                whole_lines(text, e.span)
            } else {
                e.span
            };
            let old_text = text.get(span.start as usize..span.end as usize)?;
            if e.expect.as_ref().is_some_and(|want| want != old_text) {
                return None;
            }
            edits.push(Edit {
                span,
                old_text: old_text.to_string(),
                new_text: e.new_text.clone(),
            });
        }
        Some(AppliedFix {
            title: fix.title.clone(),
            applicability: fix.applicability,
            edits,
        })
    }
}

/// `span` widened to whole lines when only blanks share its first and last line.
fn whole_lines(text: &str, span: Span) -> Span {
    let (start, end) = (span.start as usize, span.end as usize);
    let (Some(head), Some(tail)) = (text.get(..start), text.get(end..)) else {
        return span;
    };
    let line_start = head.rfind('\n').map_or(0, |i| i + 1);
    let line_len = tail.find('\n').map_or(tail.len(), |i| i + 1);
    let blank = |s: Option<&str>| s.is_some_and(|s| s.trim().is_empty());
    if blank(head.get(line_start..)) && blank(tail.get(..line_len)) {
        Span::new(span.file, line_start, end + line_len)
    } else {
        span
    }
}

/// `text` after `edits`, which must not overlap. Returns `None` when an edit does not fit.
#[must_use]
pub fn apply(text: &str, edits: &[Edit]) -> Option<String> {
    let mut sorted: Vec<&Edit> = edits.iter().collect();
    sorted.sort_by_key(|e| std::cmp::Reverse((e.span.start, e.span.end)));
    let mut out = text.to_string();
    for e in sorted {
        let range = e.span.start as usize..e.span.end as usize;
        if out.get(range.clone())? != e.old_text {
            return None;
        }
        out.replace_range(range, &e.new_text);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::{CompileInput, CompileOutput, PackageInput, SourceFile, compile};
    use veld_ir::PackageKind;

    fn package(name: &str, files: &[(&str, &str)]) -> PackageInput {
        PackageInput {
            name: name.into(),
            kind: PackageKind::Service,
            files: files
                .iter()
                .map(|(path, text)| SourceFile {
                    path: (*path).into(),
                    text: (*text).into(),
                })
                .collect(),
            base_url: None,
        }
    }

    fn build(files: &[(&str, &str)]) -> CompileOutput {
        compile(&CompileInput {
            packages: vec![package("app", files)],
            consumes: BTreeMap::new(),
        })
    }

    /// Applies the first fix of the first diagnostic with `code` to `a.veld` and compiles again.
    fn repair(files: &[(&str, &str)], code: &str) -> (String, Vec<&'static str>) {
        let out = build(files);
        let d = out.diagnostics.iter().find(|d| d.code == code).unwrap();
        let fix = out.sources.fixes(d).remove(0);
        let text = apply(files[0].1, &fix.edits).unwrap();
        let mut fixed = files.to_vec();
        fixed[0].1 = &text;
        let codes = build(&fixed).diagnostics.iter().map(|d| d.code).collect();
        (text, codes)
    }

    const SHARED: (&str, &str) = (
        "shared.veld",
        "model User { id: uuid }\nmodel Room { n: int }\n",
    );

    #[test]
    fn a_misspelled_type_is_renamed() {
        let (text, codes) = repair(
            &[(
                "a.veld",
                "model Booking { id: uuid }\nmodel B { b: Bokking }\n",
            )],
            "E0205",
        );
        assert!(text.ends_with("model B { b: Booking }\n"), "{text}");
        assert!(codes.is_empty(), "{codes:?}");
    }

    #[test]
    fn a_missing_import_is_added_at_the_top() {
        let (text, codes) = repair(&[("a.veld", "model B { u: User }\n"), SHARED], "E0205");
        assert_eq!(text, "use shared.{User}\n\nmodel B { u: User }\n");
        assert!(codes.is_empty(), "{codes:?}");
    }

    #[test]
    fn a_missing_import_extends_the_use_of_the_same_module() {
        let src = "use shared.{Room}\n\nmodel B { u: User, r: Room }\n";
        let (text, codes) = repair(&[("a.veld", src), SHARED], "E0205");
        assert!(text.starts_with("use shared.{Room, User}\n"), "{text}");
        assert!(codes.is_empty(), "{codes:?}");
    }

    #[test]
    fn a_near_miss_in_another_module_is_renamed_and_imported() {
        let (text, codes) = repair(&[("a.veld", "model B { u: Usr }\n"), SHARED], "E0205");
        assert_eq!(text, "use shared.{User}\n\nmodel B { u: User }\n");
        assert!(codes.is_empty(), "{codes:?}");
    }

    #[test]
    fn an_unused_import_is_removed_with_its_line_or_its_comma() {
        let only = "use shared.{User}\nmodel B { n: int }\n";
        let (text, codes) = repair(&[("a.veld", only), SHARED], "W0201");
        assert_eq!((text.as_str(), codes.len()), ("model B { n: int }\n", 0));
        for src in [
            "use shared.{User, Room}\nmodel B { r: Room }\n",
            "use shared.{Room, User}\nmodel B { r: Room }\n",
        ] {
            let (text, codes) = repair(&[("a.veld", src), SHARED], "W0201");
            assert_eq!(text, "use shared.{Room}\nmodel B { r: Room }\n");
            assert!(codes.is_empty(), "{codes:?}");
        }
    }

    #[test]
    fn a_fix_that_does_not_fit_the_text_is_dropped() {
        let mut m = SourceMap::default();
        let f = m.add("a.veld", "abc def\n");
        let d = Diagnostic::error("E0205", "x", Span::new(f, 0, 3));
        let fits = d.clone().with_fix(Fix::rename(d.primary, "abc", "xyz"));
        assert_eq!(m.fixes(&fits).len(), 1);
        let not = d.clone().with_fix(Fix::rename(d.primary, "abcd", "xyz"));
        assert!(m.fixes(&not).is_empty());
    }

    #[test]
    fn apply_refuses_text_that_changed() {
        let f = FileId(0);
        let edit = Edit {
            span: Span::new(f, 0, 3),
            old_text: "abc".into(),
            new_text: "x".into(),
        };
        assert_eq!(
            apply("abc!", std::slice::from_ref(&edit)).as_deref(),
            Some("x!")
        );
        assert_eq!(apply("abd!", &[edit]), None);
    }
}
