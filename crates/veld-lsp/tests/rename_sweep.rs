//! Renames every symbol of real contracts and checks what an editor would be left with.
//!
//! A rename that misses one use still looks fine in the editor, so the only honest judge is the
//! compiler: each accepted edit is applied to the open buffers (never to disk), the whole project
//! is analysed again, and the result must have no new error and resolve every name as before.
//! A refusal is always safe, so the sweeps also pin which renames must stay accepted.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::mem::{Discriminant, discriminant};
use std::path::{Path, PathBuf};

use lsp_types::WorkspaceEdit;
use veld_compiler::index::RefTarget;
use veld_compiler::syntax::lexer::{Tok, lex};
use veld_lsp::nav;
use veld_lsp::query::{self, Symbol};
use veld_lsp::rfind::{self, What};
use veld_lsp::uri::uri_to_path;
use veld_lsp::workspace::{Analysis, Workspace};

/// A project under test. `_tmp` keeps a fixture's directory alive.
struct Project {
    name: &'static str,
    root: PathBuf,
    _tmp: Option<tempfile::TempDir>,
}

fn fixture(name: &'static str) -> Project {
    let tmp = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/{name}.veld"));
    fs::write(tmp.path().join("veld.toml"), "[service]\nname = \"p\"\n").unwrap();
    fs::create_dir_all(tmp.path().join("contracts")).unwrap();
    fs::copy(source, tmp.path().join("contracts/a.veld")).unwrap();
    Project {
        name,
        root: tmp.path().to_path_buf(),
        _tmp: Some(tmp),
    }
}

/// A project of `examples/`. It is only read: the sweep edits buffers.
fn example(name: &'static str) -> Project {
    Project {
        name,
        root: Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(name),
        _tmp: None,
    }
}

fn kind(s: &Symbol) -> &'static str {
    match s {
        Symbol::Decl(_) => "declaration",
        Symbol::Field { .. } => "field",
        Symbol::Variant { .. } => "variant",
        Symbol::Arm { .. } => "arm",
        Symbol::Service(_) => "service",
        Symbol::Endpoint { .. } => "endpoint",
        Symbol::Param { .. } => "parameter",
        Symbol::Module(_) | Symbol::Package(_) | Symbol::Annotation(_) => "other",
    }
}

/// How every name of the project resolves, without the names and positions a rename may change:
/// the compiler's reference table, and the kind of each word `rfind` lists, per file.
type Bindings = (Vec<(usize, bool)>, Vec<Vec<Discriminant<What>>>);

fn bindings(a: &Analysis) -> Bindings {
    let refs = a.index.refs.iter().map(|r| match &r.target {
        RefTarget::Decl(d) => (*d, false),
        RefTarget::Variant { decl, .. } => (*decl, true),
        RefTarget::Module(f) => (f.0 as usize, false),
    });
    let words = a.index.files.iter().map(|f| {
        let found = rfind::collect(a, f.id, None);
        found.iter().map(|w| discriminant(&w.what)).collect()
    });
    (refs.collect(), words.collect())
}

/// Applies `edit` to buffers, analyses the project again and says what is wrong with it, if
/// anything. The buffers are closed afterwards, so the next rename starts from disk.
fn damage(
    ws: &mut Workspace,
    a: &Analysis,
    before: &Bindings,
    edit: WorkspaceEdit,
) -> Option<String> {
    let mut touched = Vec::new();
    for (uri, edits) in edit.changes.unwrap() {
        let path = uri_to_path(&uri).unwrap();
        let file = a.file_for(&path).unwrap();
        let (lines, mut text) = (
            a.lines(file).unwrap(),
            a.index.sources.text(file).unwrap().to_owned(),
        );
        let mut spans: Vec<_> = edits
            .into_iter()
            .map(|e| {
                (
                    lines.offset(e.range.start),
                    lines.offset(e.range.end),
                    e.new_text,
                )
            })
            .collect();
        spans.sort();
        for (start, end, new) in spans.into_iter().rev() {
            text.replace_range(start..end, &new);
        }
        ws.open(&path, text);
        touched.push(path);
    }
    let after = ws.analyze(None);
    for path in &touched {
        ws.close(path);
    }
    if after.index.error_count() > a.index.error_count() {
        let first = after
            .index
            .diagnostics
            .iter()
            .find(|d| d.is_error())
            .unwrap();
        return Some(format!("{} {}", first.code, first.message));
    }
    (bindings(&after) != *before).then(|| "a name now resolves differently".to_owned())
}

/// Every identifier of the project, by file and offset.
fn identifiers(a: &Analysis) -> Vec<(veld_compiler::FileId, u32, String)> {
    let mut out = Vec::new();
    for f in a.index.files.iter().filter(|f| a.uri(f.id).is_some()) {
        for t in lex(a.index.sources.text(f.id).unwrap(), f.id).tokens {
            if let Tok::Ident(name) = t.tok {
                out.push((f.id, t.span.start, name));
            }
        }
    }
    out
}

fn edits(e: &WorkspaceEdit) -> BTreeSet<String> {
    let changes = e.changes.iter().flatten();
    changes
        .flat_map(|(uri, es)| {
            es.iter()
                .map(move |e| format!("{} {:?}", uri.as_str(), e.range))
        })
        .collect()
}

#[derive(Default)]
struct Tally {
    accepted: usize,
    refused: usize,
    damaged: Vec<String>,
}

/// Renames each symbol to a name nobody uses, from its declaration and from each of its uses.
fn sweep(p: &Project) -> BTreeMap<&'static str, Tally> {
    let mut ws = Workspace::new(Some(p.root.clone()));
    let a = ws.analyze(None);
    let before = bindings(&a);
    let mut out: BTreeMap<&'static str, Tally> = BTreeMap::new();
    let mut by_symbol: BTreeMap<String, Option<BTreeSet<String>>> = BTreeMap::new();
    for (file, at, name) in identifiers(&a) {
        let Some(hit) = query::symbol_at(&a.index, file, at) else {
            assert!(nav::rename(&a, file, at, "zzRenamed").is_err());
            continue;
        };
        if kind(&hit.symbol) == "other" {
            continue;
        }
        let new = if name.starts_with(char::is_uppercase) {
            "ZzRenamed"
        } else {
            "zzRenamed"
        };
        let result = nav::rename(&a, file, at, new);
        assert_eq!(
            nav::prepare_rename(&a, file, at).is_ok(),
            result.is_ok(),
            "{}: prepareRename and rename disagree about `{name}` at {at}",
            p.name
        );
        let found = result.as_ref().ok().map(edits);
        // A use under an import alias is refused although its declaration is not.
        let key = format!("{:?} {name}", hit.symbol);
        if let Some(first) = by_symbol.get(&key) {
            assert_eq!(
                *first, found,
                "{}: `{name}` at {at} edits other places",
                p.name
            );
            continue;
        }
        by_symbol.insert(key, found);
        let tally = out.entry(kind(&hit.symbol)).or_default();
        let Ok(edit) = result else {
            tally.refused += 1;
            continue;
        };
        tally.accepted += 1;
        if let Some(why) = damage(&mut ws, &a, &before, edit) {
            tally.damaged.push(format!("{name}: {why}"));
        }
    }
    out
}

fn report(name: &str, tallies: &BTreeMap<&'static str, Tally>) -> String {
    let mut s = String::new();
    for (k, t) in tallies {
        let _ = writeln!(
            s,
            "{name} {k}: accepted {}, refused {}, damaged {}",
            t.accepted,
            t.refused,
            t.damaged.len()
        );
        for d in &t.damaged {
            let _ = writeln!(s, "    {d}");
        }
    }
    s
}

/// Renames each symbol that can be renamed to every other name of the project: a name that is
/// free in one file may be taken in another, or by another kind of name.
fn collisions(p: &Project) -> (usize, Vec<String>) {
    let mut ws = Workspace::new(Some(p.root.clone()));
    let a = ws.analyze(None);
    let before = bindings(&a);
    let ids = identifiers(&a);
    let names: BTreeSet<&str> = ids.iter().map(|(_, _, n)| n.as_str()).collect();
    let (mut accepted, mut damaged) = (0, Vec::new());
    for (file, at, name) in &ids {
        let definition = query::symbol_at(&a.index, *file, *at).is_some_and(|h| h.is_definition);
        if !definition || nav::prepare_rename(&a, *file, *at).is_err() {
            continue;
        }
        for new in names.iter().filter(|n| *n != name) {
            let Ok(edit) = nav::rename(&a, *file, *at, new) else {
                continue;
            };
            accepted += 1;
            if let Some(why) = damage(&mut ws, &a, &before, edit) {
                damaged.push(format!("{}: {name} -> {new}: {why}", p.name));
            }
        }
    }
    (accepted, damaged)
}

/// Sweeps `p`, and checks that no accepted rename does damage and that exactly `accepted`
/// symbols of each kind can be renamed. Kinds that are not listed accept none.
fn check_sweep(p: &Project, accepted: &[(&str, usize)]) {
    let tallies = sweep(p);
    let report = report(p.name, &tallies);
    assert!(tallies.values().all(|t| t.damaged.is_empty()), "{report}");
    let found: Vec<_> = tallies
        .iter()
        .filter(|(_, t)| t.accepted > 0)
        .map(|(k, t)| (*k, t.accepted))
        .collect();
    assert_eq!(found, accepted, "{report}");
}

fn check_collisions(p: &Project) {
    let (accepted, damaged) = collisions(p);
    assert!(accepted > 0, "{}: nothing was renamed", p.name);
    assert!(damaged.is_empty(), "{damaged:#?}");
}

// The uses in rules, examples and sagas are why most names of these three are refused.

#[test]
fn renames_in_the_rules_contract_are_safe() {
    let accepted = [("declaration", 3), ("endpoint", 1), ("service", 1)];
    check_sweep(&fixture("bookings"), &accepted);
}

#[test]
fn renames_in_the_platform_contract_are_safe() {
    let accepted = [("declaration", 5), ("endpoint", 3), ("service", 2)];
    check_sweep(&fixture("platform"), &accepted);
}

#[test]
fn renames_in_the_extras_contract_are_safe() {
    let accepted = [("declaration", 2), ("endpoint", 1), ("service", 1)];
    check_sweep(&fixture("extras"), &accepted);
}

// Contracts without rules, over several files and packages: everything the compiler records can
// be renamed, so a guard that refuses too much fails here.

#[test]
fn renames_across_the_library_packages_are_safe() {
    let accepted = [
        ("declaration", 9),
        ("endpoint", 6),
        ("service", 2),
        ("variant", 7),
    ];
    check_sweep(&example("library-package"), &accepted);
}

#[test]
fn renames_across_the_microservices_are_safe() {
    let accepted = [
        ("declaration", 31),
        ("endpoint", 26),
        ("service", 5),
        ("variant", 24),
    ];
    check_sweep(&example("microservices"), &accepted);
}

#[test]
fn no_new_name_collides_in_the_rules_contracts() {
    check_collisions(&fixture("bookings"));
    check_collisions(&fixture("extras"));
}

#[test]
fn no_new_name_collides_in_the_platform_contract() {
    check_collisions(&fixture("platform"));
}

#[test]
fn no_new_name_collides_across_packages() {
    check_collisions(&example("library-package"));
}
