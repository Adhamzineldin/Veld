//! Decides whether a rename is complete before it is offered.
//!
//! Two independent checks, because each sees what the other cannot:
//!
//! - [`uncovered_use`] looks at the text. Every place that spells the name must be edited or be
//!   known to mean something else. It catches a use that no table lists, also in a file that does
//!   not compile. Spelling is used only to refuse; what gets edited is decided by resolution.
//! - [`check_result`] compiles the project with the edits applied, in memory, and runs its
//!   examples. It catches a new name that collides with, hides or captures another one, and a
//!   string that quotes the old one.
//!
//! When in doubt both refuse: refusing a safe rename costs a retype, accepting an unsafe one
//! costs a contract.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::mem::discriminant;

use veld_compiler::index::{Index, IndexedFile, RefTarget};
use veld_compiler::messages::parse_catalog;
use veld_compiler::syntax::ast::{self, DeclKind};
use veld_compiler::syntax::lexer::{Tok, Token, lex};
use veld_compiler::{Diagnostic, FileId, Span};
use veld_ir::{Example, Ir};
use veld_rules::run_example;

use crate::query::{self, Symbol};
use crate::rfind::{self, Found};
use crate::scope::visible_in;
use crate::uses::{self, Target};
use crate::workspace::Analysis;

// ---- before the new name is known ----------------------------------------------------------

/// The first place that spells `name` and that a rename of `target` would leave behind, given
/// the spans it does edit. `None` means that no use can be missed.
pub(crate) fn uncovered_use(
    a: &Analysis,
    target: &Target,
    name: &str,
    edited: &[Span],
) -> Option<Span> {
    // An edit in a file the editor cannot open would be dropped, which is a missed use as well.
    if let Some(s) = edited.iter().find(|s| a.uri(s.file).is_none()) {
        return Some(*s);
    }
    let edited: BTreeSet<(FileId, u32)> = edited.iter().map(|s| (s.file, s.start)).collect();
    // A file without a URI is the prelude, which cannot name anything of the project.
    let mut files = a.index.files.iter().filter(|f| a.uri(f.id).is_some());
    files.find_map(|f| uncovered_in(a, f, target, name, &edited))
}

fn uncovered_in(
    a: &Analysis,
    f: &IndexedFile,
    target: &Target,
    name: &str,
    edited: &BTreeSet<(FileId, u32)>,
) -> Option<Span> {
    let text = a.index.sources.text(f.id)?;
    if !text.contains(name) {
        return None;
    }
    let lexed = lex(text, f.id);
    // An unterminated string or comment can swallow uses, so its file proves nothing.
    if let Some(d) = lexed.diagnostics.first() {
        return Some(d.primary);
    }
    let grammar = grammar_words(&lexed.tokens);
    let mut spelled = lexed
        .tokens
        .iter()
        .filter(|t| matches!(&t.tok, Tok::Ident(n) if n == name))
        .map(|t| t.span)
        .filter(|s| !edited.contains(&(s.file, s.start)) && !grammar.contains(&s.start))
        .peekable();
    spelled.peek()?;
    let words = rfind::collect(a, f.id, None);
    spelled.find(|s| !means_something_else(&a.index, &words, target, *s))
}

/// The identifiers that are syntax where they stand, by offset: a word right before a string
/// (`message "..."`, `get "/path"`, `key "k"`) and the arguments of annotations (`by: user`). The
/// two arguments that do name something, `since:` and `when:`, are left out.
#[allow(
    clippy::wildcard_enum_match_arm,
    reason = "token scanning: only a few tokens matter, the rest are skipped"
)]
fn grammar_words(tokens: &[Token]) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    let mut annotation_depth = 0_usize;
    let mut naming = false;
    for (i, t) in tokens.iter().enumerate() {
        let before = |n: usize| i.checked_sub(n).and_then(|j| tokens.get(j)).map(|t| &t.tok);
        match &t.tok {
            Tok::LParen if annotation_depth > 0 => annotation_depth += 1,
            Tok::LParen if matches!(before(2), Some(Tok::At)) => {
                (annotation_depth, naming) = (1, false);
            }
            Tok::RParen => annotation_depth = annotation_depth.saturating_sub(1),
            Tok::Comma if annotation_depth == 1 => naming = false,
            Tok::Ident(w) => {
                let argument = matches!(tokens.get(i + 1).map(|t| &t.tok), Some(Tok::Colon));
                let quoted = matches!(tokens.get(i + 1).map(|t| &t.tok), Some(Tok::Str(_)));
                if quoted || (annotation_depth > 0 && !naming) {
                    out.insert(t.span.start);
                }
                if annotation_depth == 1 && argument {
                    naming = matches!(w.as_str(), "since" | "when");
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether the identifier at `at` is known to denote something else than `target`.
fn means_something_else(ix: &Index, words: &[Found], target: &Target, at: Span) -> bool {
    if let Some(hit) = query::symbol_at(ix, at.file, at.start) {
        return Target::Symbol(hit.symbol) != *target;
    }
    let mut here = words
        .iter()
        .filter(|w| w.span.start == at.start && w.span.end == at.end)
        .peekable();
    here.peek().is_some() && here.all(|w| uses::target_of(w).as_ref() != Some(target))
}

/// Whether the name of a parameter decides which part of the request it reads
/// (`spec/language.md` section 6). A path parameter does too, but its `{name}` is renamed along.
pub(crate) fn binds_by_name(target: &Target, name: &str) -> bool {
    matches!(target, Target::Symbol(Symbol::Param { .. })) && matches!(name, "body" | "query")
}

/// The first error that keeps the project from being parsed. Until it is fixed the compiler does
/// not check names at all, so nothing could vouch for a rename.
pub(crate) fn syntax_error(ix: &Index) -> Option<&Diagnostic> {
    let mut errors = ix.diagnostics.iter().filter(|d| d.is_error());
    errors.find(|d| d.code.starts_with("E00"))
}

/// The first error, when it keeps an example from being run that has `name` in a string. Only the
/// result of the example tells whether the string means the name, and also whether it was right to
/// rename it along: the endpoint may still answer with the old one.
pub(crate) fn unrun_example<'a>(a: &'a Analysis, name: &str) -> Option<&'a Diagnostic> {
    let mut files = a.index.files.iter();
    if a.index.ir.is_some() || !files.any(|f| is_quoted(a, f, name)) {
        return None;
    }
    a.index.diagnostics.iter().find(|d| d.is_error())
}

/// Whether a string in an example of `f` has the word `name`.
fn is_quoted(a: &Analysis, f: &IndexedFile, name: &str) -> bool {
    let text = a.index.sources.text(f.id).unwrap_or("");
    if f.ast.examples.is_empty() || !text.contains(name) {
        return false;
    }
    let within = |s: Span, outer: Span| outer.start <= s.start && s.end <= outer.end;
    let quotes_name = |s: Span| {
        let string = text.get(s.start as usize..s.end as usize).unwrap_or("");
        let mut words = string.split(|c: char| !(c.is_alphanumeric() || c == '_'));
        words.any(|w| w == name)
    };
    // The title of an example says something about it and is not compared.
    let in_example = |s: Span| {
        let mut examples = f.ast.examples.iter();
        examples.any(|x| within(s, x.span) && !within(s, x.name.span))
    };
    let tokens = lex(text, f.id).tokens.into_iter();
    let mut strings = tokens.filter(|t| matches!(t.tok, Tok::Str(_)));
    strings.any(|t| in_example(t.span) && quotes_name(t.span))
}

/// The catalog line that translates a message of `target`, as `ar.toml:3`. A key spells the
/// name (`"shop/Order.notEmpty"`), and a catalog is not a contract, so a rename leaves it alone.
pub(crate) fn translated_at(a: &Analysis, target: &Target, name: &str) -> Option<String> {
    let key = catalog_key(&a.index, target, name)?;
    a.catalogs.values().find_map(|dir| {
        let mut files: Vec<_> = fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        let catalogs = files
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "toml"));
        catalogs.into_iter().find_map(|path| {
            let text = fs::read_to_string(path).ok()?;
            catalog_position(&text, &key, path.file_name()?.to_string_lossy().as_ref())
        })
    })
}

/// Use decoded keys for the safety check. Keep a line number when the key can be located
/// on one line, and name the file when the value extends over several lines.
fn catalog_position(text: &str, prefix: &str, file: &str) -> Option<String> {
    let starts_with_key = |line: &str| {
        ['"', '\''].into_iter().any(|quote| {
            line.trim_start()
                .strip_prefix(quote)
                .is_some_and(|key| key.starts_with(prefix))
        })
    };
    let has_key =
        |catalog: &BTreeMap<String, String>| catalog.keys().any(|key| key.starts_with(prefix));
    let literal_line = text.lines().position(starts_with_key);
    match parse_catalog(text) {
        Ok(catalog) if !has_key(&catalog) => return None,
        Err(_) if literal_line.is_none() => return None,
        _ => {}
    }
    let line = literal_line.or_else(|| {
        text.lines()
            .position(|line| parse_catalog(line).is_ok_and(|catalog| has_key(&catalog)))
    });
    Some(line.map_or_else(|| file.to_owned(), |line| format!("{file}:{}", line + 1)))
}

/// How the message keys of `target` start (`veld_ir::message_keys`).
fn catalog_key(ix: &Index, target: &Target, name: &str) -> Option<String> {
    let (package, path) = match target {
        Target::Symbol(Symbol::Decl(d)) => (&ix.decls.get(*d)?.package, name.to_owned()),
        Target::Symbol(Symbol::Service(s)) => (&ix.services.get(*s)?.package, name.to_owned()),
        Target::Symbol(Symbol::Endpoint { service, .. }) => {
            let s = ix.services.get(*service)?;
            (&s.package, format!("{}.{name}", s.name))
        }
        Target::Defined(def) => {
            let f = ix.file(def.file)?;
            f.ast.policies.iter().find(|p| p.name.span == *def)?;
            (&f.package, name.to_owned())
        }
        Target::Symbol(_) => return None,
    };
    Some(format!("{package}/{path}."))
}

// ---- once the edits are known --------------------------------------------------------------

/// What is wrong with a renamed project.
#[derive(Debug)]
pub(crate) enum Damage {
    /// The first new error.
    Error(String),
    /// A name that now stands for something else, as `file.veld:12`.
    Rebound(String),
    /// An example that now has another result, as `file.veld:12`.
    Example(String),
}

/// Compiles the project with `edited` spans replaced by `new` and compares it with the present
/// one: no new error, every name stands for the same thing, and every example has the same result.
pub(crate) fn check_result(a: &Analysis, edited: &[Span], new: &str) -> Result<(), Damage> {
    let mut texts: BTreeMap<FileId, String> = BTreeMap::new();
    // From the end, so that an edit does not move the ones still to come.
    for s in edited.iter().rev() {
        let text = texts
            .entry(s.file)
            .or_insert_with(|| a.index.sources.text(s.file).unwrap_or("").to_owned());
        text.replace_range(s.start as usize..s.end as usize, new);
    }
    let after = a.index_with(&texts);
    if let Some(message) = new_error(&a.index.diagnostics, &after.diagnostics) {
        return Err(Damage::Error(message));
    }
    for f in &after.files {
        let (was, is) = (meanings(&a.index, f.id), meanings(&after, f.id));
        if was != is {
            let same = was.iter().zip(&is).take_while(|(x, y)| x == y).count();
            let at = is.get(same).map_or(0, |m| m.at as usize);
            // An edit adds no lines, so the line is the one the user has on screen.
            let before = after.sources.text(f.id).and_then(|t| t.get(..at));
            let line = before.map_or(0, |t| t.matches('\n').count()) + 1;
            return Err(Damage::Rebound(format!("{}:{line}", f.rel_path)));
        }
    }
    match changed_example(&a.index, &after) {
        Some(at) => Err(Damage::Example(at)),
        None => Ok(()),
    }
}

/// The message of the first error of `new` that `old` does not have. Errors are counted by file
/// and code, because messages quote names, which a rename changes. `old` may have more: the
/// catalogs and the packages of a project are checked, but not compiled again for a rename.
fn new_error(old: &[Diagnostic], new: &[Diagnostic]) -> Option<String> {
    let kind = |d: &Diagnostic| (d.primary.file, d.code);
    let errors = |all| -> Vec<&Diagnostic> {
        let all: &[Diagnostic] = all;
        all.iter().filter(|d| d.is_error()).collect()
    };
    let (old, new) = (errors(old), errors(new));
    let mut known: Vec<_> = old.iter().map(|d| kind(d)).collect();
    let extra = new.iter().find(|d| {
        let at = known.iter().position(|k| *k == kind(d));
        at.map(|i| known.swap_remove(i)).is_none()
    })?;
    // Of several errors of one kind, the one that was not there says what is wrong.
    let fresh = |d: &&&Diagnostic| {
        kind(d) == kind(extra) && old.iter().all(|known| known.message != d.message)
    };
    let shown = new.iter().find(fresh).unwrap_or(extra);
    Some(shown.message.clone())
}

/// The first example with another result than before. An example compares strings that quote
/// names, and nothing else than running it tells which of them matter.
fn changed_example(before: &Index, after: &Index) -> Option<String> {
    let (before, after) = (before.ir.as_ref()?, after.ir.as_ref()?);
    let result = |ir: &Ir, example: &Example| match run_example(ir, example) {
        Ok(report) => Ok(discriminant(&report.verdict)),
        Err(e) => Err(e.code()),
    };
    // A rename adds no example and moves none to another line, so both lists are in one order.
    let mut pairs = before.examples.iter().zip(&after.examples);
    let (example, _) = pairs.find(|(x, y)| result(before, x) != result(after, y))?;
    Some(format!("{}:{}", example.origin.file, example.origin.line))
}

/// One resolved name. Offsets move when a name changes length, so a place is counted in tokens;
/// `at` is only for the message and is not compared.
#[derive(Debug)]
struct Meaning {
    token: usize,
    target: Option<Settled>,
    at: u32,
}

impl PartialEq for Meaning {
    fn eq(&self, other: &Self) -> bool {
        (self.token, &self.target) == (other.token, &other.target)
    }
}

/// A target in terms that survive a rename. The entries of an index are in source order, so
/// their positions do.
#[derive(Debug, PartialEq)]
enum Settled {
    Symbol(Symbol),
    Module(FileId),
    Defined(FileId, usize),
}

/// What each name of `file` stands for, in source order.
fn meanings(ix: &Index, file: FileId) -> Vec<Meaning> {
    let starts = |f: FileId| -> Vec<u32> {
        let tokens = lex(ix.sources.text(f).unwrap_or(""), f).tokens;
        tokens.iter().map(|t| t.span.start).collect()
    };
    let own = starts(file);
    let ordinal = |tokens: &[u32], at: u32| tokens.partition_point(|s| *s <= at);
    let settle = |t: Target| match t {
        Target::Symbol(s) => Settled::Symbol(s),
        Target::Defined(s) if s.file == file => Settled::Defined(file, ordinal(&own, s.start)),
        Target::Defined(s) => Settled::Defined(s.file, ordinal(&starts(s.file), s.start)),
    };
    let refs = ix.refs.iter().filter(|r| r.span.file == file);
    let mut out: Vec<Meaning> = refs
        .map(|r| Meaning {
            token: ordinal(&own, r.span.start),
            target: match &r.target {
                RefTarget::Decl(d) => Some(Settled::Symbol(Symbol::Decl(*d))),
                RefTarget::Module(f) => Some(Settled::Module(*f)),
                RefTarget::Variant { decl, name } => {
                    query::variant_index(ix, *decl, name).map(|variant| {
                        Settled::Symbol(Symbol::Variant {
                            decl: *decl,
                            variant,
                        })
                    })
                }
            },
            at: r.span.start,
        })
        .collect();
    let words = rfind::collect_in(ix, file, None);
    out.extend(words.iter().map(|w| Meaning {
        token: ordinal(&own, w.span.start),
        target: uses::target_of(w).map(settle),
        at: w.span.start,
    }));
    out.sort_by_key(|m| m.token);
    out
}

// ---- collisions that have a better message than the compiler's -------------------------------

/// Whether `new` already means something in a file that would spell the declaration `decl` that
/// way: the file that declares it, and each file that imports it without an alias. The prelude is
/// visible everywhere, and shadowing it would silently change what `NotFound` means there.
pub(crate) fn taken_where_visible(ix: &Index, decl: usize, new: &str) -> bool {
    let Some(entry) = ix.decls.get(decl) else {
        return false;
    };
    ix.files
        .iter()
        .filter(|f| {
            f.id == entry.file || visible_in(ix, f.id).get(&entry.name).copied() == Some(decl)
        })
        .any(|f| taken_in(ix, f.id, new))
}

/// Whether `new` is taken for a declaration or a service of `file`: a declaration, an import, a
/// prelude name or a service there, or a policy or channel anywhere in its package. The index has
/// no entries for the last two, but the compiler gives them the same names (`E0201`).
pub(crate) fn taken_in(ix: &Index, file: FileId, new: &str) -> bool {
    let package = ix.file(file).map(|f| f.package.as_str());
    let beside_decls = |f: &IndexedFile| {
        let channel = |d: &ast::Decl| matches!(d.kind, DeclKind::Channel(_));
        f.ast.policies.iter().any(|p| p.name.name == new)
            || f.ast
                .decls
                .iter()
                .any(|d| channel(d) && d.name().name == new)
    };
    visible_in(ix, file).contains_key(new)
        || ix.services.iter().any(|s| s.file == file && s.name == new)
        || ix
            .files
            .iter()
            .filter(|f| Some(f.package.as_str()) == package)
            .any(beside_decls)
}

/// Whether an example of the package calls `endpoint` without naming its service. A second
/// endpoint of that name would make the call ambiguous (`E0950`).
pub(crate) fn called_without_service(ix: &Index, package: &str, endpoint: &str) -> bool {
    ix.files
        .iter()
        .filter(|f| f.package == package)
        .flat_map(|f| &f.ast.examples)
        .filter_map(|x| x.body.as_call())
        .any(|c| c.service.is_none() && c.endpoint.name == endpoint)
}

#[cfg(test)]
mod tests {
    use crate::nav::{RenameError, prepare_rename, rename};
    use crate::workspace::{Analysis, Workspace};
    use std::fs;

    /// Renames the first `old` of a one-file project to `new`; `Ok` is the number of edits.
    /// `prepareRename` must agree whenever the refusal is about the symbol, not the new name.
    fn attempt(text: &str, old: &str, new: &str) -> Result<usize, RenameError> {
        let config = ("veld.toml", "[service]\nname = \"p\"\n");
        attempt_in(&[("contracts/a.veld", text), config], old, new)
    }

    /// The same in the first file of a project.
    fn attempt_in(files: &[(&str, &str)], old: &str, new: &str) -> Result<usize, RenameError> {
        let tmp = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = tmp.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let (first, text) = files[0];
        let path = tmp.path().join(first);
        let a: Analysis = Workspace::new(Some(tmp.path().to_path_buf())).analyze(None);
        let file = a.file_for(&path).unwrap();
        let at = u32::try_from(text.find(old).unwrap()).unwrap();
        let result = rename(&a, file, at, new);
        if let Err(e @ RenameError::UseLeftBehind { .. }) = &result {
            assert_eq!(prepare_rename(&a, file, at).unwrap_err(), *e);
        }
        result.map(|e| e.changes.unwrap().values().map(Vec::len).sum())
    }

    fn left_behind(name: &str, line: u32) -> Result<usize, RenameError> {
        Err(RenameError::UseLeftBehind {
            name: name.into(),
            at: format!("a.veld:{line}"),
        })
    }

    const SHOP: &str = "model Item {\n  id: uuid\n}\nmodel Other {\n  Item: int\n}\nservice Shop at \"/s\" {\n  get \"/{id}\" one(id: uuid) -> Item\n  get \"/\" all() -> Item[]\n}\n";

    #[test]
    fn a_name_that_means_something_else_does_not_block() {
        // The field `Item` of `Other` is spelled like the model and is not a use of it.
        assert_eq!(attempt(SHOP, "Item", "Thing"), Ok(3));
    }

    /// `SHOP` with a block on its first endpoint.
    fn shop_with(block: &str) -> String {
        let plain = "one(id: uuid) -> Item\n";
        SHOP.replace(plain, &format!("one(id: uuid) -> Item {{\n{block}  }}\n"))
    }

    #[test]
    fn uses_in_rules_are_renamed_along() {
        let text = shop_with("    fact it: Item = id\n    require it.id == id\n");
        assert_eq!(attempt(&text, "Item", "Thing"), Ok(4));
        // The declaration, `{id}` in the path, the key of the fact and the comparison.
        assert_eq!(attempt(&text, "id: uuid)", "key"), Ok(4));
        assert_eq!(attempt(&text, "it: Item", "found"), Ok(2));
    }

    #[test]
    fn a_name_that_would_capture_another_is_refused() {
        // Both names are valid, but `it.id == id` would compare the fact's field with the fact.
        let text = shop_with("    fact it: Item = id\n    require it.id == id\n");
        assert!(attempt(&text, "it: Item", "id").is_err());
        let lambda = "model Bag {\n  n: int\n  list: int[]\n  rule r: all(list, x => x > n)\n}\n";
        assert_eq!(attempt(lambda, "x =>", "y"), Ok(2));
        assert!(attempt(lambda, "x =>", "n").is_err());
    }

    #[test]
    fn nothing_is_renamed_while_a_file_does_not_parse() {
        let text = format!("{SHOP}model Broken {{\n  a int\n}}\n");
        let unchecked = Err(RenameError::Unchecked(
            "the syntax error at a.veld:12".into(),
        ));
        assert_eq!(attempt(&text, "Item", "Thing"), unchecked);
    }

    #[test]
    fn a_use_in_a_statement_that_does_not_parse_blocks() {
        let text = SHOP.replace(
            "one(id: uuid) -> Item\n",
            "one(id: uuid) -> Item {\n    fct it: Item = id\n  }\n",
        );
        assert_eq!(attempt(&text, "Item", "Thing"), left_behind("Item", 9));
    }

    #[test]
    fn a_file_with_an_open_string_proves_nothing() {
        let text = format!("{SHOP}example \"Item {{\n");
        assert_eq!(attempt(&text, "Item", "Thing"), left_behind("Item", 11));
    }

    #[test]
    fn a_name_in_a_comment_does_not_block() {
        let text = format!("// Item, see Item\n{SHOP}");
        assert_eq!(attempt(&text, "Item {", "Thing"), Ok(3));
    }

    #[test]
    fn parameters_bound_by_name_are_refused_and_others_are_not() {
        let text = SHOP.replace("all()", "all(@query max: int)");
        let bound = |n: &str| Err(RenameError::BoundParameter(n.into()));
        // A path parameter is renamed with its `{id}`.
        assert_eq!(attempt(&text, "id: uuid)", "key"), Ok(2));
        assert_eq!(attempt(&text, "max", "limit"), Ok(1));
        assert_eq!(attempt(&text, "max", "body"), bound("body"));
        assert_eq!(attempt(&text, "max", "query"), bound("query"));
    }

    #[test]
    fn names_of_the_prelude_policies_and_channels_are_taken() {
        let text = format!(
            "{SHOP}policy Open(n: int) {{\n  permit when true\n}}\nevent Sold {{\n  id: uuid\n}}\nchannel Sales {{\n  carries Sold\n}}\n"
        );
        for new in ["NotFound", "Open", "Sales", "Sold", "Shop"] {
            let taken = Err(RenameError::Taken(new.into()));
            assert_eq!(attempt(&text, "Item", new), taken, "{new}");
        }
        assert_eq!(
            attempt(&text, "Shop", "Open"),
            Err(RenameError::Taken("Open".into()))
        );
    }

    #[test]
    fn a_union_arm_is_renamed_unless_the_label_is_taken() {
        let text = format!("{SHOP}union Found {{\n  item: Item,\n  other: Other\n}}\n");
        assert_eq!(attempt(&text, "item:", "thing"), Ok(1));
        assert_eq!(
            attempt(&text, "item:", "other"),
            Err(RenameError::Taken("other".into()))
        );
    }

    #[test]
    fn an_endpoint_does_not_take_a_name_an_example_calls() {
        let text = format!(
            "{SHOP}service Extra at \"/x\" {{\n  get \"/\" spare() -> Item\n}}\nexample \"all\" {{\n  all() -> ok\n}}\n"
        );
        assert_eq!(
            attempt(&text, "spare", "all"),
            Err(RenameError::Taken("all".into()))
        );
        assert_eq!(attempt(&text, "spare", "one"), Ok(1));
    }

    #[test]
    fn events_channels_and_handlers_are_renamed_everywhere() {
        let text = "event Paid {\n  id: uuid\n}\nchannel Payments {\n  carries Paid\n  key id\n}\nmodel Pong { ok: bool }\n@auth(none)\nservice Shop at \"/s\" {\n  publishes Payments\n  get \"/ping\" ping() -> Pong\n}\nservice Mailer {\n  subscribes Payments as \"mailer\" {\n    on Paid -> sendReceipt\n  }\n}\nexample \"paid\" {\n  given event Paid { id: \"5d2b3a0e-1c11-4a52-8d0f-0a4f1b7c9e21\" } on Payments\n  expect Mailer.sendReceipt called\n}\n";
        for (old, new, edits) in [
            ("Paid", "Settled", 4),
            ("id: uuid", "key", 3),
            ("Payments", "Money", 4),
            ("sendReceipt", "send", 2),
            ("Mailer", "Post", 2),
        ] {
            assert_eq!(attempt(text, old, new), Ok(edits), "{old}");
        }
    }

    #[test]
    fn names_that_an_example_quotes_are_renamed_along() {
        let text = "enum State {\n  held\n  paid\n  flow held -> paid\n}\nmodel Stay {\n  id: uuid\n  state: State\n}\n@auth(none)\nservice Stays at \"/stays\" {\n  post \"/{id}/pay\" pay(id: uuid) -> Stay | InvalidTransition {\n    fact stay: Stay = id\n    transition stay.state: held -> paid\n  }\n}\nexample \"twice\" {\n  given stay = { id: \"5d2b3a0e-1c11-4a52-8d0f-0a4f1b7c9e21\", state: .paid }\n  pay(id: \"5d2b3a0e-1c11-4a52-8d0f-0a4f1b7c9e21\") -> InvalidTransition { field: \"state\", from: \"paid\", to: \"paid\" }\n}\nexample \"none\" {\n  given stay = absent\n  pay(id: \"5d2b3a0e-1c11-4a52-8d0f-0a4f1b7c9e21\") -> NotFound { resource: \"stay\" }\n}\n";
        // The declaration, the flow, the transition, the given value and `from` and `to`.
        assert_eq!(attempt(text, "paid", "settled"), Ok(6));
        // The declaration, the transition, the given value and `field`.
        assert_eq!(attempt(text, "state: State", "phase"), Ok(4));
        // The fact, the transition, two `given` lines and `resource`.
        assert_eq!(attempt(text, "stay: Stay", "visit"), Ok(5));
    }

    const SHEET: &str = "model Row {\n  start: int\n  end: int\n  rule ordered: start < end\n}\nmodel Part {\n  rows: Row[]\n}\nmodel Sheet {\n  part: Part\n}\n@auth(none)\nservice Sheets at \"/s\" {\n  post \"/pay\" pay(body: Sheet) -> 200 Sheet\n}\nexample \"short\" {\n  pay(body: { part: { rows: [{ start: 3, end: 2 }] } }) -> ValidationError { issues: [{ path: \"body.part.rows[0]\", code: \"rule\" }] }\n}\n";

    #[test]
    fn the_path_of_an_issue_is_renamed_along() {
        // The declaration, the value of the example and the path.
        assert_eq!(attempt(SHEET, "part: Part", "piece"), Ok(3));
        assert_eq!(attempt(SHEET, "rows: Row", "lines"), Ok(3));
    }

    #[test]
    fn a_rename_that_changes_the_result_of_an_example_is_refused() {
        let changed = |line: u32| {
            Err(RenameError::WouldChangeExample {
                new: "lines".into(),
                at: format!("a.veld:{line}"),
            })
        };
        // The path has the name that `part` has on the wire, so nothing says what follows it.
        let wired = SHEET.replace("  part: Part", "  part: Part @wire(\"p\")");
        let wired = wired.replace("body.part.rows", "body.p.rows");
        assert_eq!(attempt(&wired, "rows: Row", "lines"), changed(16));
        // The statement quotes the name as well, in a text of its author.
        let text = "model Stay {\n  id: uuid\n  open: bool\n}\n@auth(none)\nservice Stays at \"/stays\" {\n  get \"/{id}\" one(id: uuid) -> Stay | NotFound {\n    fact stay: Stay = id\n    require stay.open else NotFound { resource: \"stay\" }\n  }\n}\nexample \"closed\" {\n  given stay = { open: false }\n  one(id: \"5d2b3a0e-1c11-4a52-8d0f-0a4f1b7c9e21\") -> NotFound { resource: \"stay\" }\n}\n";
        assert_eq!(attempt(text, "stay: Stay", "lines"), changed(12));
    }

    #[test]
    fn problems_that_a_rename_does_not_touch_do_not_block_it() {
        let text = "model Item {\n  n: int\n  rule some: n > 0 message \"none\"\n}\nmodel Plain {\n  n: int\n}\n";
        let config = ("veld.toml", "[service]\nname = \"p\"\n");
        // `E1301`: a text of a catalog must be a string.
        let catalog = ("messages/ar.toml", "\"p/Item.some\" = 5\n");
        let files = [("contracts/a.veld", text), config, catalog];
        assert_eq!(attempt_in(&files, "Plain", "Sale"), Ok(1));
        let translated = RenameError::Translated {
            name: "Item".into(),
            at: "ar.toml:1".into(),
        };
        assert_eq!(attempt_in(&files, "Item", "Sale"), Err(translated));
        // An unknown name stays unknown, unless it is the new one.
        let text = "model Order {\n  n: int\n}\nmodel Bag {\n  a: Ordr\n}\n";
        assert_eq!(attempt(text, "Bag", "Box"), Ok(1));
        let rebound = RenameError::WouldRebind {
            new: "Ordr".into(),
            at: "a.veld:5".into(),
        };
        assert_eq!(attempt(text, "Order", "Ordr"), Err(rebound));
    }

    #[test]
    fn a_new_error_is_named_also_beside_an_old_one_of_its_kind() {
        let text = "model A {\n  x: int\n  x: int\n  y: int\n  z: int\n}\n";
        let Err(RenameError::WouldBreak { why, .. }) = attempt(text, "y: int", "z") else {
            panic!("a second field `z` is an error");
        };
        assert!(why.contains("`z`"), "{why}");
    }

    #[test]
    fn a_string_of_an_example_that_cannot_be_run_blocks_its_names() {
        // `p` is a name on the wire only, so the path is not renamed along.
        let shop = "model Row {\n  n: int\n  rule some: n > 0\n}\nmodel Part {\n  rows: Row[]\n}\nmodel Order {\n  part: Part @wire(\"p\")\n}\n@auth(none)\nservice Shop at \"/s\" {\n  post \"/\" add(body: Order) -> Order\n}\nexample \"rows are checked\" {\n  Shop.add(body: { part: { rows: [{ n: 0 }] } })\n    -> ValidationError { issues: [{ path: \"body.p.rows[0]\" }] }\n}\n";
        let refused = attempt(shop, "rows: Row", "lines");
        let Err(RenameError::WouldChangeExample { .. }) = refused else {
            panic!("{refused:?}");
        };
        let broken = format!("{shop}model Other {{\n  x: Nope\n}}\n");
        let unchecked = Err(RenameError::Unchecked("the error at a.veld:20".into()));
        assert_eq!(attempt(&broken, "rows: Row", "lines"), unchecked);
        // The title of an example does not count, and other names are still renamed.
        assert_eq!(attempt(&broken, "Part {", "Piece"), Ok(2));
        let titled = broken.replace("rows are checked", "Part is checked");
        assert_eq!(attempt(&titled, "Part {", "Piece"), Ok(2));
        // The path in the example would be renamed along, and what the statement says would not.
        let stays = "model Stay {\n  open: bool\n}\n@auth(none)\nservice Stays at \"/s\" {\n  get \"/{id}\" one(id: uuid) -> Stay | NotFound {\n    fact stay: Stay = id\n    require stay.open else NotFound { resource: \"stay\" }\n  }\n}\nexample \"closed\" {\n  given stay = { open: false }\n  one(id: \"5d2b3a0e-1c11-4a52-8d0f-0a4f1b7c9e21\") -> NotFound { resource: \"stay\" }\n}\n";
        let refused = attempt(stays, "stay: Stay", "visit");
        let Err(RenameError::WouldChangeExample { .. }) = refused else {
            panic!("{refused:?}");
        };
        let broken = format!("{stays}model Other {{\n  x: Nope\n}}\n");
        let unchecked = Err(RenameError::Unchecked("the error at a.veld:16".into()));
        assert_eq!(attempt(&broken, "stay: Stay", "visit"), unchecked);
    }

    #[test]
    fn a_translation_of_another_package_does_not_block() {
        let order = "model Order {\n  n: int\n  rule some: n > 0 message \"none\"\n}\n";
        let service = "[service]\n";
        let files = [
            ("shop/contracts/a.veld", order),
            ("webshop/contracts/a.veld", order),
            (
                "veld.toml",
                "[workspace]\nname = \"w\"\nmembers = [\"shop\", \"webshop\"]\n",
            ),
            ("shop/veld.toml", service),
            ("webshop/veld.toml", service),
            (
                "webshop/messages/ar.toml",
                "\"webshop/Order.some\" = \"x\"\n",
            ),
        ];
        assert_eq!(attempt_in(&files, "Order", "Sale"), Ok(1));
    }
}
