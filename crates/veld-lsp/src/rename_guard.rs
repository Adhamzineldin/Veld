//! Decides whether a rename would reach every use of a name.
//!
//! `query::occurrences` knows the uses the compiler records: types, imports and literal
//! defaults. Names inside rules, examples, sagas, channels and annotations are not among them, so
//! editing only the recorded uses can leave a contract that no longer compiles. Until those uses
//! can be edited too, a rename is allowed only when every place that spells the name is either
//! edited or known to mean something else. A place that cannot be explained counts against the
//! rename: refusing one that was safe costs a retype, accepting one that was not costs a contract.
//!
//! Spelling is used only to refuse. What gets edited is always decided by resolution.

use std::collections::BTreeSet;

use veld_compiler::index::{Index, IndexedFile};
use veld_compiler::syntax::ast::{self, DeclKind};
use veld_compiler::syntax::lexer::{Tok, lex};
use veld_compiler::{FileId, Span};

use crate::query::{self, Symbol};
use crate::rfind::{self, Found, What};
use crate::scope::{LocalKind, visible_in};
use crate::workspace::Analysis;

/// The first place that spells `name` and that a rename of `symbol` would leave behind, given
/// the spans it does edit. `None` means that no use can be missed.
pub(crate) fn uncovered_use(
    a: &Analysis,
    symbol: &Symbol,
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
    files.find_map(|f| uncovered_in(a, f, symbol, name, &edited))
}

fn uncovered_in(
    a: &Analysis,
    f: &IndexedFile,
    symbol: &Symbol,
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
    let mut spelled = lexed
        .tokens
        .iter()
        .filter(|t| matches!(&t.tok, Tok::Ident(n) if n == name))
        .map(|t| t.span)
        .filter(|s| !edited.contains(&(s.file, s.start)))
        .peekable();
    spelled.peek()?;
    let words = rfind::collect(a, f.id, None);
    spelled.find(|s| !means_something_else(&a.index, &words, symbol, *s))
}

/// Whether the identifier at `at` is known to denote another symbol than `symbol`.
fn means_something_else(ix: &Index, words: &[Found], symbol: &Symbol, at: Span) -> bool {
    if let Some(hit) = query::symbol_at(ix, at.file, at.start) {
        return hit.symbol != *symbol;
    }
    words
        .iter()
        .find(|w| w.span.start == at.start && w.span.end == at.end)
        .is_some_and(|w| symbol_of(&w.what).as_ref() != Some(symbol))
}

/// The renamable symbol a word of the rules language denotes. `None` is a word that is none:
/// a keyword, a fact, a lambda variable, the name of a rule.
fn symbol_of(what: &What) -> Option<Symbol> {
    match *what {
        What::Decl(d) | What::Const(d) => Some(Symbol::Decl(d)),
        What::Service(s) => Some(Symbol::Service(s)),
        What::Endpoint { service, endpoint } => Some(Symbol::Endpoint { service, endpoint }),
        What::Variant { decl, variant } | What::State { decl, variant } => {
            Some(Symbol::Variant { decl, variant })
        }
        What::Member { owner, index } => Some(Symbol::Field {
            decl: owner,
            field: index,
        }),
        What::Param {
            service,
            endpoint,
            index,
        } => Some(Symbol::Param {
            service,
            endpoint,
            param: index,
        }),
        What::Local(ref l) => match l.kind {
            LocalKind::Field { owner, index } => Some(Symbol::Field {
                decl: owner,
                field: index,
            }),
            LocalKind::Param {
                service,
                endpoint,
                index,
            } => Some(Symbol::Param {
                service,
                endpoint,
                param: index,
            }),
            LocalKind::Fact { .. }
            | LocalKind::Principal { .. }
            | LocalKind::PolicyParam { .. }
            | LocalKind::Now
            | LocalKind::Result
            | LocalKind::Step { .. } => None,
        },
        What::Rule { .. }
        | What::Require { .. }
        | What::Ensure { .. }
        | What::PageMember(_)
        | What::Builtin(_)
        | What::Keyword(_)
        | What::Policy { .. }
        | What::Principal { .. }
        | What::Example { .. }
        | What::Lambda(_)
        | What::Channel { .. }
        | What::Handler { .. }
        | What::Flow { .. }
        | What::Flag(_) => None,
    }
}

/// Whether the name of a parameter decides which part of the request it reads
/// (`spec/language.md` section 6): `{name}` of the path, `body` or `query`. These uses are not
/// identifiers, so [`uncovered_use`] cannot see them.
pub(crate) fn binds_by_name(ix: &Index, symbol: &Symbol, name: &str) -> bool {
    let Symbol::Param {
        service, endpoint, ..
    } = symbol
    else {
        return false;
    };
    let path = query::service_ast(ix, *service)
        .and_then(|s| s.endpoints.get(*endpoint))
        .map(|e| e.path.value.as_str());
    matches!(name, "body" | "query") || path.is_some_and(|p| p.contains(&format!("{{{name}}}")))
}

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
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("veld.toml"), "[service]\nname = \"p\"\n").unwrap();
        fs::create_dir_all(tmp.path().join("contracts")).unwrap();
        let path = tmp.path().join("contracts/a.veld");
        fs::write(&path, text).unwrap();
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

    #[test]
    fn a_use_in_a_rule_blocks_and_is_named() {
        let text = SHOP.replace(
            "one(id: uuid) -> Item\n",
            "one(id: uuid) -> Item {\n    fact it: Item = id\n    require it.id == id\n  }\n",
        );
        assert_eq!(attempt(&text, "Item", "Thing"), left_behind("Item", 9));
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
        assert_eq!(attempt(&text, "id: uuid)", "key"), bound("id"));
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
}
