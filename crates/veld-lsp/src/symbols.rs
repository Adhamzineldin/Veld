//! `workspace/symbol`: declarations and their members by name, over all projects.

use lsp_types::{DocumentSymbol, Location, SymbolInformation, Uri};

use crate::outline;
use crate::projects::Projects;
use crate::workspace::Analysis;

/// More than this is no help in a list one types into.
const LIMIT: usize = 500;

/// The symbols whose names have the characters of `query` in order, whatever their case. An
/// empty query gives the declarations without their members.
#[must_use]
pub fn find(projects: &Projects, query: &str) -> Vec<SymbolInformation> {
    let mut out = Vec::new();
    for (a, owns) in projects.analyses() {
        for f in &a.index.files {
            let uri = a.uri(f.id).filter(|u| owns(u));
            out.extend(uri.map(|u| in_file(a, f.id, u, query)));
        }
    }
    let mut out: Vec<SymbolInformation> = out.into_iter().flatten().collect();
    let len = query.chars().count();
    // Whole names first, then the shortest: `User` before `UserSettings`.
    out.sort_by_cached_key(|s| {
        let start = s.location.range.start;
        let more = s.name.chars().count().abs_diff(len);
        let uri = s.location.uri.as_str().to_owned();
        (more, s.name.clone(), uri, start.line, start.character)
    });
    out.truncate(LIMIT);
    out
}

fn in_file(
    a: &Analysis,
    file: veld_compiler::FileId,
    uri: &Uri,
    query: &str,
) -> Vec<SymbolInformation> {
    let mut out = Vec::new();
    for top in outline::document_symbols(a, file) {
        if matches(&top.name, query) {
            out.push(information(&top, uri, None));
        }
        if query.is_empty() {
            continue;
        }
        let members = top.children.iter().flatten();
        let found = members.filter(|m| matches(&m.name, query));
        out.extend(found.map(|m| information(m, uri, Some(&top.name))));
    }
    out
}

fn information(s: &DocumentSymbol, uri: &Uri, container: Option<&str>) -> SymbolInformation {
    #[allow(deprecated)]
    SymbolInformation {
        name: s.name.clone(),
        kind: s.kind,
        tags: s.tags.clone(),
        deprecated: None,
        location: Location::new(uri.clone(), s.selection_range),
        container_name: container.map(str::to_owned),
    }
}

fn matches(name: &str, query: &str) -> bool {
    let mut name = name.chars().flat_map(char::to_lowercase);
    let mut query = query.chars().flat_map(char::to_lowercase);
    query.all(|q| name.any(|c| c == q))
}
