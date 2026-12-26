//! Go to definition, find references and rename.

use std::collections::BTreeMap;

use lsp_types::{Location, Range, TextEdit, Uri, WorkspaceEdit};
use veld_compiler::index::Index;
use veld_compiler::language;
use veld_compiler::{FileId, Span};

use crate::query::{self, Symbol};
use crate::rename_guard::{self, Damage};
use crate::rfind;
use crate::uses::{self, Named, Target};
use crate::workspace::Analysis;

/// An LSP location for a span, when its file lives on disk.
#[must_use]
pub fn location(a: &Analysis, span: Span) -> Option<Location> {
    let meta = a.meta(span.file)?;
    let uri = meta.uri.clone()?;
    Some(Location::new(
        uri,
        meta.lines.range(span.start as usize, span.end as usize),
    ))
}

#[must_use]
pub fn definition(a: &Analysis, file: FileId, offset: u32) -> Option<Location> {
    let Some(hit) = query::symbol_at(&a.index, file, offset) else {
        // A name of the rules language: a field, a fact, a policy, a state, an error.
        let named = uses::at(&a.index, file, offset);
        let def = named.and_then(|n| uses::definition(&a.index, &n.target));
        return location(a, def.or_else(|| rfind::find(a, file, offset)?.def)?);
    };
    match &hit.symbol {
        Symbol::Package(name) => {
            let first =
                a.index.files.iter().find(|f| {
                    f.package == *name && f.package_kind != veld_ir::PackageKind::Prelude
                })?;
            location(a, Span::new(first.id, 0, 0))
        }
        s @ (Symbol::Decl(_)
        | Symbol::Field { .. }
        | Symbol::Variant { .. }
        | Symbol::Arm { .. }
        | Symbol::Service(_)
        | Symbol::Endpoint { .. }
        | Symbol::Param { .. }
        | Symbol::Module(_)
        | Symbol::Annotation(_)) => location(a, query::definition_span(&a.index, s)?),
    }
}

/// Every use of the name under the cursor, and its definition when `with_def` is set.
#[must_use]
pub fn references(a: &Analysis, file: FileId, offset: u32, with_def: bool) -> Vec<Location> {
    let Some(named) = uses::at(&a.index, file, offset) else {
        return Vec::new();
    };
    uses_of(a, &named.target, with_def)
}

/// The imports of a module, which is a file and has no name in it to ask for.
pub fn references_to_module(a: &Analysis, file: FileId, with_def: bool) -> Vec<Location> {
    uses_of(a, &Target::Symbol(Symbol::Module(file)), with_def)
}

/// Whether the name at `offset` is the one of a module.
pub fn is_module(a: &Analysis, file: FileId, offset: u32) -> bool {
    let named = uses::at(&a.index, file, offset);
    named.is_some_and(|n| matches!(n.target, Target::Symbol(Symbol::Module(_))))
}

fn uses_of(a: &Analysis, target: &Target, with_def: bool) -> Vec<Location> {
    let def = uses::definition(&a.index, target);
    uses::of(&a.index, target)
        .into_iter()
        .filter(|s| with_def || Some(*s) != def)
        .filter_map(|s| location(a, s))
        .collect()
}

/// Why a rename was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RenameError {
    #[error("nothing renamable here")]
    NotRenamable,
    #[error("`{0}` is a reserved word or not a valid identifier")]
    BadName(String),
    #[error("`{0}` is a built-in type name")]
    BuiltIn(String),
    #[error(
        "`{0}` is declared outside this project (in the prelude or a dependency) and cannot be renamed"
    )]
    Prelude(String),
    #[error("`{0}` already exists here")]
    Taken(String),
    /// `at` is the file and line of the use, so that the user can look at it.
    #[error("`{name}` cannot be renamed: the use at {at} would be left behind")]
    UseLeftBehind { name: String, at: String },
    #[error("`{name}` cannot be renamed: the translation at {at} names it, change that key first")]
    Translated { name: String, at: String },
    #[error(
        "`{name}` cannot be renamed: it is used in {file}, which several projects or packages read"
    )]
    Shared { name: String, file: String },
    /// The mistake and where it is.
    #[error("fix {0} first: until then a rename cannot be checked")]
    Unchecked(String),
    #[error("renaming to `{new}` would break the contract: {why}")]
    WouldBreak { new: String, why: String },
    #[error("renaming to `{new}` would change what another name means at {at}")]
    WouldRebind { new: String, at: String },
    #[error("renaming to `{new}` would change the result of the example at {at}")]
    WouldChangeExample { new: String, at: String },
    #[error(
        "the name `{0}` decides where a parameter is read from the request, so this rename would change the endpoint"
    )]
    BoundParameter(String),
}

/// The identifier a rename would change, if the cursor is on a renamable symbol.
pub fn prepare_rename(
    a: &Analysis,
    file: FileId,
    offset: u32,
) -> Result<(Range, String), RenameError> {
    let plan = plan(a, file, offset)?;
    let lines = a.lines(file).ok_or(RenameError::NotRenamable)?;
    let at = plan.cursor;
    Ok((
        lines.range(at.start as usize, at.end as usize),
        plan.name.to_owned(),
    ))
}

fn text_of(ix: &Index, span: Span) -> &str {
    ix.sources
        .text(span.file)
        .and_then(|t| t.get(span.start as usize..span.end as usize))
        .unwrap_or("")
}

/// A rename without its new name: what changes and where.
struct Plan<'a> {
    target: Target,
    /// The identifier under the cursor.
    cursor: Span,
    name: &'a str,
    declared_in: FileId,
    /// Every span to edit, in source order.
    edits: Vec<Span>,
}

/// The rename of the name under the cursor, when no use would be left behind. Both requests go
/// through here: a client may send `rename` without preparing it.
fn plan(a: &Analysis, file: FileId, offset: u32) -> Result<Plan<'_>, RenameError> {
    let ix = &a.index;
    // Without its config a project is a part of itself, and which files are missing is unknown.
    if a.has_broken_config() {
        return Err(RenameError::Unchecked("the mistake in `veld.toml`".into()));
    }
    let Named { target, span } = uses::at(ix, file, offset).ok_or(RenameError::NotRenamable)?;
    if let Target::Symbol(Symbol::Module(_) | Symbol::Package(_) | Symbol::Annotation(_)) = target {
        return Err(RenameError::NotRenamable);
    }
    let def = uses::definition(ix, &target).ok_or(RenameError::NotRenamable)?;
    let name = text_of(ix, def);
    if a.uri(def.file).is_none() {
        return Err(RenameError::Prelude(name.to_owned()));
    }
    if text_of(ix, span) != name {
        // An import alias, or the caller under its default name `user`: renaming it would not
        // rename the definition.
        return Err(RenameError::NotRenamable);
    }
    if rename_guard::binds_by_name(&target, name) {
        return Err(RenameError::BoundParameter(name.to_owned()));
    }
    let mut edits = uses::of(ix, &target);
    // A use under an import alias spells another name and stays as it is.
    edits.retain(|s| text_of(ix, *s) == name);
    if let Some(s) = rename_guard::uncovered_use(a, &target, name, &edits) {
        return Err(RenameError::UseLeftBehind {
            name: name.to_owned(),
            at: place(a, s),
        });
    }
    // Who shares a file is certain only without a mistake, so that is told first.
    if let Some(config) = config_to_mend(a, &target, def, &edits) {
        return Err(unchecked_for(config));
    }
    // This analysis does not see the uses that the other project has, and a copy of the file in
    // another package would keep its old text when the rename is tried.
    if let Some(s) = edits.iter().find(|s| a.is_shared(s.file)) {
        return Err(RenameError::Shared {
            name: name.to_owned(),
            file: ix.file(s.file).map_or("", |f| &f.rel_path).to_owned(),
        });
    }
    if let Some(at) = rename_guard::translated_at(a, &target, name) {
        return Err(RenameError::Translated {
            name: name.to_owned(),
            at,
        });
    }
    if let Some(d) = rename_guard::syntax_error(ix) {
        let at = place(a, d.primary);
        return Err(RenameError::Unchecked(format!("the syntax error at {at}")));
    }
    if let Some(d) = rename_guard::unrun_example(a, name) {
        let at = place(a, d.primary);
        return Err(RenameError::Unchecked(format!("the error at {at}")));
    }
    Ok(Plan {
        target,
        cursor: span,
        name,
        declared_in: def.file,
        edits,
    })
}

/// The config with a mistake whose project may read one of the files with `edits`, or may use the
/// name elsewhere.
fn config_to_mend<'a>(
    a: &'a Analysis,
    target: &Target,
    def: Span,
    edits: &[Span],
) -> Option<&'a str> {
    let ix = &a.index;
    let package = |file| ix.file(file).map(|f| &f.package);
    // A contract that another package uses may be in a project with another declaration of the
    // name, which is not imported from here.
    let is_alone = edits.iter().all(|s| package(s.file) == package(def.file));
    let is_imported = is_alone && matches!(target, Target::Symbol(Symbol::Decl(_)));
    let reader = edits.iter().find_map(|s| a.unsure(s.file));
    reader.or_else(|| a.mentioned(text_of(ix, def), def.file, is_imported))
}

/// The refusal while a project may use the name, but its config does not tell.
fn unchecked_for(config: &str) -> RenameError {
    RenameError::Unchecked(format!("the mistake shown in `{config}`"))
}

/// `file.veld:12`, for a message.
fn place(a: &Analysis, s: Span) -> String {
    let file = a.index.file(s.file).map_or("", |f| f.rel_path.as_str());
    let line = a
        .lines(s.file)
        .map_or(0, |l| l.range(s.start as usize, s.end as usize).start.line);
    format!("{file}:{}", line + 1)
}

/// Renames the name under the cursor everywhere in the workspace. The edit is compiled before it
/// is returned, so what the editor applies leaves the project as valid as it was.
pub fn rename(
    a: &Analysis,
    file: FileId,
    offset: u32,
    new: &str,
) -> Result<WorkspaceEdit, RenameError> {
    let plan = plan(a, file, offset)?;
    if language::SCALARS.contains(&new) || language::GENERICS.contains(&new) {
        return Err(RenameError::BuiltIn(new.to_string()));
    }
    if !language::is_valid_ident(new) {
        return Err(RenameError::BadName(new.to_string()));
    }
    if new == plan.name {
        return Ok(WorkspaceEdit::default());
    }
    if rename_guard::binds_by_name(&plan.target, new) {
        return Err(RenameError::BoundParameter(new.to_string()));
    }
    if let Some(config) = a.mentioned(new, plan.declared_in, false) {
        return Err(unchecked_for(config));
    }
    if let Target::Symbol(symbol) = &plan.target {
        check_collision(&a.index, symbol, new)?;
    }
    rename_guard::check_result(a, &plan.edits, new).map_err(|d| refusal(new, d))?;
    Ok(workspace_edit(a, &plan.edits, new))
}

fn refusal(new: &str, damage: Damage) -> RenameError {
    let new = new.to_owned();
    match damage {
        Damage::Error(why) => RenameError::WouldBreak { new, why },
        Damage::Rebound(at) => RenameError::WouldRebind { new, at },
        Damage::Example(at) => RenameError::WouldChangeExample { new, at },
    }
}

fn workspace_edit(a: &Analysis, edits: &[Span], new: &str) -> WorkspaceEdit {
    let mut changes: BTreeMap<Uri, Vec<TextEdit>> = BTreeMap::new();
    for l in edits.iter().filter_map(|s| location(a, *s)) {
        let edit = TextEdit::new(l.range, new.to_string());
        changes.entry(l.uri).or_default().push(edit);
    }
    WorkspaceEdit {
        changes: Some(changes.into_iter().collect()),
        ..WorkspaceEdit::default()
    }
}

fn check_collision(ix: &Index, sym: &Symbol, new: &str) -> Result<(), RenameError> {
    let taken = match sym {
        Symbol::Decl(d) => {
            let pkg = ix.decls.get(*d).map(|d| d.package.as_str()).unwrap_or("");
            ix.decls.iter().any(|x| x.package == pkg && x.name == new)
                || ix
                    .services
                    .iter()
                    .any(|s| s.package == pkg && s.name == new)
                || rename_guard::taken_where_visible(ix, *d, new)
        }
        Symbol::Service(s) => {
            let pkg = ix
                .services
                .get(*s)
                .map(|s| s.package.as_str())
                .unwrap_or("");
            ix.decls.iter().any(|x| x.package == pkg && x.name == new)
                || ix
                    .services
                    .iter()
                    .any(|x| x.package == pkg && x.name == new)
                || ix
                    .services
                    .get(*s)
                    .is_some_and(|s| rename_guard::taken_in(ix, s.file, new))
        }
        Symbol::Variant { decl, .. } => ix
            .decls
            .get(*decl)
            .is_some_and(|d| d.variants.iter().any(|v| v == new)),
        Symbol::Arm { decl, .. } => ix
            .decls
            .get(*decl)
            .is_some_and(|d| d.arms.iter().any(|(l, _)| l == new)),
        Symbol::Endpoint { service, .. } => {
            query::service_ast(ix, *service)
                .is_some_and(|s| s.endpoints.iter().any(|e| e.name.name == new))
                || ix
                    .services
                    .get(*service)
                    .is_some_and(|s| rename_guard::called_without_service(ix, &s.package, new))
        }
        Symbol::Param {
            service, endpoint, ..
        } => query::service_ast(ix, *service)
            .and_then(|s| s.endpoints.get(*endpoint))
            .is_some_and(|e| e.params.iter().any(|p| p.name.name == new)),
        Symbol::Field { .. } | Symbol::Module(_) | Symbol::Package(_) | Symbol::Annotation(_) => {
            false
        }
    };
    if taken {
        Err(RenameError::Taken(new.to_string()))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use std::fs;

    const TOML: &str = "[workspace]\nname = \"p\"\nmembers = [\"iam\", \"app\"]\n";
    const IAM_TOML: &str = "[service]\ncontracts = \".\"\n";
    const APP_TOML: &str = "[service]\ncontracts = \".\"\nconsumes = [\"iam\"]\n";
    const USERS: &str = "model User {\n  id: uuid\n}\nenum Role { admin, guest }\n";
    const APP: &str = "use iam:users.{User as U, Role}\nmodel Order {\n  a: U\n  r: Role = .admin\n}\nmodel B { u: U }\nservice S at \"/s\" {\n  get \"/\" list() -> Order\n}\n";

    fn setup() -> (tempfile::TempDir, Analysis) {
        let tmp = tempfile::tempdir().unwrap();
        for (p, t) in [
            ("veld.toml", TOML),
            ("iam/veld.toml", IAM_TOML),
            ("app/veld.toml", APP_TOML),
            ("iam/users.veld", USERS),
            ("app/app.veld", APP),
        ] {
            let path = tmp.path().join(p);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, t).unwrap();
        }
        let a = Workspace::new(Some(tmp.path().to_path_buf())).analyze(None);
        assert_eq!(
            a.index.error_count(),
            0,
            "{}",
            a.index.sources.render_all(&a.index.diagnostics)
        );
        (tmp, a)
    }

    fn off(a: &Analysis, f: FileId, needle: &str, add: usize) -> u32 {
        u32::try_from(a.index.sources.text(f).unwrap().find(needle).unwrap() + add).unwrap()
    }

    #[test]
    fn definition_crosses_packages_and_imports() {
        let (tmp, a) = setup();
        let app = a.file_for(&tmp.path().join("app/app.veld")).unwrap();
        let loc = definition(&a, app, off(&a, app, "a: U", 3)).unwrap();
        assert!(loc.uri.as_str().ends_with("iam/users.veld"));
        assert_eq!(loc.range.start.line, 0);
        let loc = definition(&a, app, off(&a, app, "users.{", 1)).unwrap();
        assert!(loc.uri.as_str().ends_with("iam/users.veld"));
        let loc = definition(&a, app, off(&a, app, "iam:", 1)).unwrap();
        assert!(loc.uri.as_str().ends_with("iam/users.veld"));
        let loc = definition(&a, app, off(&a, app, "{User as", 2)).unwrap();
        assert_eq!(loc.range.start.line, 0);
        // An endpoint name is its own definition.
        assert!(definition(&a, app, off(&a, app, "list() -> Order", 0)).is_some());
    }

    #[test]
    fn references_span_files() {
        let (tmp, a) = setup();
        let users = a.file_for(&tmp.path().join("iam/users.veld")).unwrap();
        let refs = references(&a, users, off(&a, users, "User", 1), true);
        assert_eq!(refs.len(), 4, "{refs:?}");
    }

    #[test]
    fn rename_edits_every_file_and_respects_aliases() {
        let (tmp, a) = setup();
        let users = a.file_for(&tmp.path().join("iam/users.veld")).unwrap();
        let edit = rename(&a, users, off(&a, users, "User", 1), "Account").unwrap();
        let changes = edit.changes.unwrap();
        assert_eq!(changes.len(), 2);
        let total: usize = changes.values().map(Vec::len).sum();
        assert_eq!(
            total, 2,
            "declaration and the import name; `U` uses are untouched"
        );
        let r = rename(&a, users, off(&a, users, "admin", 1), "root").unwrap();
        assert_eq!(r.changes.unwrap().values().map(Vec::len).sum::<usize>(), 2);
        // The alias `U` itself is not renamable.
        let app = a.file_for(&tmp.path().join("app/app.veld")).unwrap();
        assert_eq!(
            prepare_rename(&a, app, off(&a, app, "a: U", 3)).unwrap_err(),
            RenameError::NotRenamable
        );
    }

    #[test]
    fn rename_refuses_bad_names_and_collisions() {
        let (tmp, a) = setup();
        let users = a.file_for(&tmp.path().join("iam/users.veld")).unwrap();
        let at = off(&a, users, "User", 1);
        assert_eq!(
            rename(&a, users, at, "model").unwrap_err(),
            RenameError::BadName("model".into())
        );
        assert_eq!(
            rename(&a, users, at, "string").unwrap_err(),
            RenameError::BuiltIn("string".into())
        );
        assert_eq!(
            rename(&a, users, at, "1x").unwrap_err(),
            RenameError::BadName("1x".into())
        );
        assert_eq!(
            rename(&a, users, at, "Role").unwrap_err(),
            RenameError::Taken("Role".into())
        );
        let app = a.file_for(&tmp.path().join("app/app.veld")).unwrap();
        let nf = off(&a, app, "list() -> Order", 0);
        assert!(rename(&a, app, nf, "x").is_ok());
        assert!(prepare_rename(&a, users, off(&a, users, "model", 1)).is_err());
    }

    #[test]
    fn rename_accepts_endpoints_and_fields() {
        let (tmp, a) = setup();
        let app = a.file_for(&tmp.path().join("app/app.veld")).unwrap();
        let count = |at, new| {
            let edit = rename(&a, app, at, new).unwrap();
            edit.changes.unwrap().values().map(Vec::len).sum::<usize>()
        };
        assert_eq!(count(off(&a, app, "list", 1), "all"), 1);
        assert_eq!(count(off(&a, app, "r: Role", 0), "role"), 1);
        // The name of the other field of `Order`: the compiler refuses it.
        let taken = rename(&a, app, off(&a, app, "r: Role", 0), "a").unwrap_err();
        assert!(matches!(taken, RenameError::WouldBreak { .. }), "{taken:?}");
    }

    #[test]
    fn a_translated_name_is_not_renamed_away_from_its_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        let toml = "[service]\nname = \"shop\"\n";
        let contract = "model Order {\n  n: int\n  rule some: n > 0 message \"none\"\n}\nmodel Plain {\n  n: int\n}\n";
        for (p, t) in [
            ("veld.toml", toml),
            ("contracts/a.veld", contract),
            (
                "messages/ar.toml",
                "# Arabic\n\"shop/Order.some\" = \"x\"\n",
            ),
        ] {
            let path = tmp.path().join(p);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, t).unwrap();
        }
        let a = Workspace::new(Some(tmp.path().to_path_buf())).analyze(None);
        assert_eq!(a.config_error, None);
        let file = a.file_for(&tmp.path().join("contracts/a.veld")).unwrap();
        let refused = RenameError::Translated {
            name: "Order".into(),
            at: "ar.toml:2".into(),
        };
        let at = off(&a, file, "Order", 0);
        assert_eq!(rename(&a, file, at, "Sale").unwrap_err(), refused);
        assert_eq!(prepare_rename(&a, file, at).unwrap_err(), refused);
        assert!(rename(&a, file, off(&a, file, "Plain", 0), "Sale").is_ok());
        fs::write(
            tmp.path().join("messages/ar.toml"),
            "# Arabic\n\"shop/\\u004Frder.some\" = \"x\"\n",
        )
        .unwrap();
        assert_eq!(rename(&a, file, at, "Sale").unwrap_err(), refused);
        assert_eq!(prepare_rename(&a, file, at).unwrap_err(), refused);
    }
}
