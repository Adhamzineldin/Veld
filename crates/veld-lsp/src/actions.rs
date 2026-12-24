//! Quick fixes: the compiler's fix-its (`spec/agent-cli.md` section 3) as code actions.

use std::collections::HashMap;

use lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, Range, TextEdit, Uri, WorkspaceEdit,
};
use veld_compiler::fixes::{Applicability, AppliedFix};
use veld_compiler::{FileId, Span};

use crate::diag;
use crate::workspace::Analysis;

/// The fixes of the diagnostics of `file` that touch `range`.
#[must_use]
pub fn quick_fixes(a: &Analysis, file: FileId, range: Range) -> Vec<CodeActionOrCommand> {
    let mut out = Vec::new();
    for d in &a.index.diagnostics {
        if d.primary.file != file || d.fixes.is_empty() {
            continue;
        }
        let Some(shown) = diag::convert(a, d).filter(|s| touches(s.range, range)) else {
            continue;
        };
        let fixes = a.index.sources.fixes(d);
        // An editor applies a preferred action without asking, so only a fix that cannot change
        // a meaning is one. A suggestion is a guess, also when it is the only one.
        for fix in fixes {
            let Some(edit) = workspace_edit(a, &fix) else {
                continue;
            };
            out.push(CodeActionOrCommand::CodeAction(CodeAction {
                is_preferred: Some(fix.applicability == Applicability::Safe),
                title: fix.title,
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![shown.clone()]),
                edit: Some(edit),
                ..CodeAction::default()
            }));
        }
    }
    out
}

/// Whether two ranges share a position; a cursor at either end counts.
fn touches(a: Range, b: Range) -> bool {
    a.start <= b.end && b.start <= a.end
}

/// `None` when a file of the fix has no URI or two of its edits overlap: then no part of it may
/// be applied.
fn workspace_edit(a: &Analysis, fix: &AppliedFix) -> Option<WorkspaceEdit> {
    let mut spans: Vec<_> = fix.edits.iter().map(|e| e.span).collect();
    spans.sort_unstable();
    let clash = |pair: &[Span]| pair[0].file == pair[1].file && pair[0].end > pair[1].start;
    if spans.windows(2).any(clash) {
        return None;
    }
    let mut changes: HashMap<Uri, Vec<TextEdit>> = HashMap::new();
    for e in &fix.edits {
        let meta = a.meta(e.span.file)?;
        let range = meta.lines.range(e.span.start as usize, e.span.end as usize);
        changes
            .entry(meta.uri.clone()?)
            .or_default()
            .push(TextEdit::new(range, e.new_text.clone()));
    }
    Some(WorkspaceEdit::new(changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use std::collections::BTreeMap;
    use veld_compiler::fixes::{Edit, apply};

    /// A contract with one mistake, the code it has, and its fix: title, preferred.
    const CASES: [(&str, &str, &str, bool); 5] = [
        (
            "model A {\n  x: Strng\n}\nmodel String2 {\n  y: strin\n}\n",
            "E0205",
            "replace `strin` with `string`",
            false,
        ),
        (
            "model Guest {\n  id: uuid\n}\nmodel A {\n  g: Gest\n}\n",
            "E0205",
            "replace `Gest` with `Guest`",
            false,
        ),
        (
            "use b.{B}\n\n// 😀\nmodel A {\n  x: int\n}\n",
            "W0201",
            "remove the unused import `B`",
            true,
        ),
        (
            "use b.{B, C}\n\nmodel A {\n  x: C\n}\n",
            "W0201",
            "remove the unused import `B`",
            true,
        ),
        (
            "/* 😀 */ model A { b: B }\n",
            "E0205",
            "add `use b.{B}`",
            false,
        ),
    ];

    /// The analysis of `a.veld` with `text`, next to a module `b`.
    fn analysis(dir: &std::path::Path, text: &str) -> (Analysis, FileId) {
        let toml = "[service]\nname = \"p\"\ncontracts = \".\"\n";
        std::fs::write(dir.join("veld.toml"), toml).unwrap();
        let b = "model B {\n  x: int\n}\nmodel C {\n  x: int\n}\n";
        std::fs::write(dir.join("b.veld"), b).unwrap();
        let mut ws = Workspace::new(Some(dir.to_path_buf()));
        ws.open(&dir.join("a.veld"), text.to_owned());
        let a = ws.analyze(None);
        let file = a.file_for(&dir.join("a.veld")).unwrap();
        (a, file)
    }

    fn actions(a: &Analysis, file: FileId) -> Vec<CodeAction> {
        let everything = a.lines(file).unwrap().full_range();
        let found = quick_fixes(a, file, everything).into_iter();
        found
            .filter_map(|x| match x {
                CodeActionOrCommand::CodeAction(c) => Some(c),
                CodeActionOrCommand::Command(_) => None,
            })
            .collect()
    }

    /// The text after an action, applied the way an editor does it: by line and UTF-16 column.
    fn applied(a: &Analysis, file: FileId, action: &CodeAction) -> String {
        let changes = action.edit.as_ref().unwrap().changes.as_ref().unwrap();
        assert_eq!(changes.keys().collect::<Vec<_>>(), [a.uri(file).unwrap()]);
        let lines = a.lines(file).unwrap();
        let edits: Vec<Edit> = changes[a.uri(file).unwrap()]
            .iter()
            .map(|e| {
                let (start, end) = (lines.offset(e.range.start), lines.offset(e.range.end));
                Edit {
                    span: Span::new(file, start, end),
                    old_text: lines.text()[start..end].to_owned(),
                    new_text: e.new_text.clone(),
                }
            })
            .collect();
        apply(lines.text(), &edits).unwrap()
    }

    fn codes(a: &Analysis) -> BTreeMap<&'static str, usize> {
        let mut out = BTreeMap::new();
        for d in &a.index.diagnostics {
            *out.entry(d.code).or_default() += 1;
        }
        out
    }

    #[test]
    fn a_fix_removes_its_problem_and_adds_none() {
        let tmp = tempfile::tempdir().unwrap();
        for (text, code, title, preferred) in CASES {
            let (before, file) = analysis(tmp.path(), text);
            let found = actions(&before, file);
            let action = found.iter().find(|x| x.title == title);
            let action = action.unwrap_or_else(|| panic!("{title}: {found:?}"));
            assert_eq!(action.is_preferred, Some(preferred), "{title}");
            let (after, _) = analysis(tmp.path(), &applied(&before, file, action));
            let (mut expected, left) = (codes(&before), codes(&after));
            let count = expected.get_mut(code).unwrap();
            *count -= 1;
            expected.retain(|_, n| *n > 0);
            assert_eq!(left, expected, "{title}");
        }
    }

    #[test]
    fn a_fix_with_overlapping_edits_or_no_file_is_not_offered() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, file) = analysis(tmp.path(), CASES[1].0);
        let edit = |file, start, end| Edit {
            span: Span::new(file, start, end),
            old_text: String::new(),
            new_text: "x".into(),
        };
        let fix = |edits| AppliedFix {
            title: "t".into(),
            applicability: Applicability::Safe,
            edits,
        };
        assert!(workspace_edit(&a, &fix(vec![edit(file, 0, 4), edit(file, 4, 6)])).is_some());
        assert!(workspace_edit(&a, &fix(vec![edit(file, 4, 9), edit(file, 0, 5)])).is_none());
        let prelude = a.index.files.last().unwrap().id;
        assert!(workspace_edit(&a, &fix(vec![edit(file, 0, 1), edit(prelude, 0, 1)])).is_none());
    }
}
