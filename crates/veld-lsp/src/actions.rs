//! Quick fixes: the compiler's fix-its (`spec/agent-cli.md` section 3) as code actions.

use std::collections::HashMap;

use lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, Range, TextEdit, Uri, WorkspaceEdit,
};
use veld_compiler::FileId;
use veld_compiler::fixes::{Applicability, AppliedFix};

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
        // An editor applies a preferred action without asking, so there is one only when it
        // cannot change a meaning or nothing else is offered.
        let only = fixes.len() == 1;
        for fix in fixes {
            let Some(edit) = workspace_edit(a, &fix) else {
                continue;
            };
            out.push(CodeActionOrCommand::CodeAction(CodeAction {
                is_preferred: Some(only || fix.applicability == Applicability::Safe),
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

/// `None` when a file of the fix has no URI: then no part of it may be applied.
// `Uri` caches parsed parts in cells, and its hash reads only the text.
#[allow(clippy::mutable_key_type)]
fn workspace_edit(a: &Analysis, fix: &AppliedFix) -> Option<WorkspaceEdit> {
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
