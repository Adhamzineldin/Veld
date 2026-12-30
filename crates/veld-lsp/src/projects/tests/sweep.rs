//! Every mistake in every line of every `veld.toml` of some windows, with a rename of every name:
//! one that is offered must leave no error behind once the config is mended.

use std::collections::BTreeMap;
use std::thread;

use lsp_types::{DiagnosticSeverity, TextEdit};
use veld_compiler::syntax::lexer::{Tok, lex};

use super::*;

type Files = BTreeMap<String, String>;

const HOLD: &str = "model Hold {\n  id: uuid\n  ref: uuid\n}\n";
const IAM: &str = "use holds.{Hold}\n@auth(none)\nservice Iam at \"/iam\" {\n  @idempotent\n  post \"/{id}\" mk(id: uuid) -> Hold\n}\n";
const SAGA: &str = "@auth(none)\nservice App at \"/app\" {\n  @idempotent\n  saga post \"/{id}\" s(id: uuid) {\n    step x = Iam.mk(id: id)\n    step y = Pay.take(id: x.ref)\n    timeout minutes(1)\n  }\n}\n@auth(none)\nservice Pay at \"/pay\" {\n  @idempotent\n  post \"/{id}\" take(id: uuid)\n}\n";
/// A principal and an endpoint, and a contract of the same package that uses both without an
/// import.
const SHOP: &str = "model User {\n  id: uuid\n  role: string\n}\nprincipal User\n@auth(none)\nservice Shop at \"/s\" {\n  post \"/{id}\" sell(id: uuid)\n}\n";
const STAFF: &str = "@auth(bearer)\nservice Staff at \"/staff\" {\n  post \"/{id}\" hire(id: uuid) {\n    require user.role == \"x\"\n  }\n}\nexample \"sells\" {\n  sell(id: \"5d2b3a0e-1c11-4a52-8d0f-0a4f1b7c9e21\") -> ok\n}\n";

fn uses_money(import: &str, name: &str) -> String {
    format!("use {import}.{{Money}}\nmodel {name} {{\n  m: Money\n}}\n")
}

/// The windows, each with a word about what is special there.
fn windows() -> Vec<(&'static str, Files)> {
    let window = |about, files: &[(&str, &str)]| {
        let files = files
            .iter()
            .map(|(f, t)| ((*f).to_owned(), (*t).to_owned()));
        (about, files.collect())
    };
    let one = "[service]\nname = \"one\"\ncontracts = \".\"\n";
    let two = "[workspace]\nname = \"two\"\nmembers = [\"app\", \"lib\"]\n";
    let app = "[service]\nname = \"app\"\ncontracts = \".\"\nconsumes = [\"iam\"]\n";
    let app = &app.replace("consumes = [\"iam\"]\n", "");
    let lib = "[library]\nname = \"lib\"\ncontracts = \"../../one/shared\"\n";
    let a = &uses_money("lib:money", "A");
    let own = &uses_money("shared.money", "O");
    vec![
        window(
            "the library of a workspace is inside another project",
            &[
                ("one/veld.toml", one),
                ("one/shared/money.veld", MONEY),
                ("one/own.veld", own),
                ("two/veld.toml", two),
                ("two/lib/veld.toml", lib),
                ("two/app/veld.toml", app),
                ("two/app/a.veld", a),
            ],
        ),
        window(
            "the library has an old copy in the default directory",
            &[
                ("one/veld.toml", one),
                ("one/shared/money.veld", MONEY),
                ("two/veld.toml", two),
                ("two/lib/veld.toml", lib),
                ("two/lib/contracts/money.veld", MONEY),
                ("two/app/veld.toml", app),
                ("two/app/a.veld", a),
            ],
        ),
        window(
            "a service reads a contract that the project around it does not",
            &[
                (
                    "one/veld.toml",
                    "[service]\nname = \"one\"\ncontracts = \"api\"\n",
                ),
                ("one/api/money.veld", MONEY),
                ("one/o.veld", &uses_money("api.money", "O")),
                (
                    "two/veld.toml",
                    "[service]\nname = \"two\"\ncontracts = \"../one\"\n",
                ),
            ],
        ),
        window(
            "the contracts of a service are beside it",
            &[
                (
                    "two/veld.toml",
                    "[service]\nname = \"two\"\ncontracts = \"../api\"\n",
                ),
                ("api/money.veld", MONEY),
                ("api/a.veld", &uses_money("money", "A")),
                ("three/veld.toml", one),
                ("three/own.veld", "model Other {\n  n: int\n}\n"),
            ],
        ),
        window(
            "a service reads a wider directory than a library in it",
            &[
                (
                    "shared/common/veld.toml",
                    "[library]\nname = \"common\"\ncontracts = \".\"\n",
                ),
                ("shared/common/money.veld", MONEY),
                ("shared/orders/o.veld", &uses_money("common.money", "Order")),
                (
                    "tools/veld.toml",
                    "[service]\nname = \"t\"\ncontracts = \"../shared\"\n",
                ),
            ],
        ),
        window(
            "a service reads a wider directory and uses names without an import",
            &[
                (
                    "shared/common/veld.toml",
                    "[service]\nname = \"common\"\ncontracts = \".\"\n",
                ),
                ("shared/common/shop.veld", SHOP),
                ("shared/staff/staff.veld", STAFF),
                (
                    "tools/veld.toml",
                    "[service]\nname = \"t\"\ncontracts = \"../shared\"\n",
                ),
            ],
        ),
        window(
            "a saga calls a service inside another project",
            &[
                ("one/veld.toml", one),
                ("one/holds.veld", HOLD),
                ("one/iam.veld", IAM),
                (
                    "two/veld.toml",
                    "[workspace]\nname = \"two\"\nmembers = [\"app\", \"iam\"]\n",
                ),
                (
                    "two/iam/veld.toml",
                    "[service]\nname = \"iam\"\ncontracts = \"../../one\"\n",
                ),
                (
                    "two/app/veld.toml",
                    "[service]\nname = \"app\"\ncontracts = \".\"\nconsumes = [\"iam\"]\n",
                ),
                ("two/app/b.veld", SAGA),
            ],
        ),
        window(
            "a workspace in the library of an outer service",
            &[
                (
                    "veld.toml",
                    "[service]\nname = \"outer\"\ncontracts = \"lib\"\n",
                ),
                (
                    "lib/veld.toml",
                    "[workspace]\nname = \"w\"\nmembers = [\"app\"]\n[library]\nname = \"common\"\ncontracts = \".\"\n",
                ),
                ("lib/money.veld", MONEY),
                (
                    "lib/app/veld.toml",
                    "[service]\nname = \"app\"\ncontracts = \"../../api\"\n",
                ),
                ("api/a.veld", &uses_money("common:money", "A")),
            ],
        ),
        window(
            "two workspaces share a library, one excludes a project",
            &[
                (
                    "one/veld.toml",
                    "[workspace]\nname = \"one\"\nmembers = [\"app\", \"lib\"]\nexclude = [\n  \"tools\",\n]\n",
                ),
                (
                    "one/lib/veld.toml",
                    "[library]\nname = \"lib\"\ncontracts = \"../../common\"\n",
                ),
                ("one/app/veld.toml", app),
                ("one/app/a.veld", a),
                (
                    "one/tools/veld.toml",
                    "[service]\nname = \"tools\"\ncontracts = \"../app/deep\"\n",
                ),
                ("one/app/deep/d.veld", "model Deep {\n  n: int\n}\n"),
                (
                    "two/veld.toml",
                    "[workspace]\nname = \"two\"\nmembers = [\"*\"]\n",
                ),
                (
                    "two/lib/veld.toml",
                    "[library]\nname = \"lib\"\ncontracts = \"../../common\"\n",
                ),
                ("two/app/veld.toml", app),
                ("two/app/a.veld", a),
                ("common/money.veld", MONEY),
            ],
        ),
    ]
}

/// The mistakes in one line that typing makes. Some are none in some lines.
fn damaged(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut all = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let (key, value) = line.split_once('=').unwrap_or((line, ""));
        let mut shorter = key.trim_end().to_owned();
        shorter.pop();
        let with = |new: &str| {
            let mut lines = lines.clone();
            lines[i] = new;
            lines.join("\n") + "\n"
        };
        all.push(with(&format!("{shorter} ={value}")));
        all.push(with(&format!("{key}=")));
        all.push(with(&format!("{key}{value}")));
        all.push(with(line.trim_end_matches(['"', ']'])));
        // The last letter of the last string.
        if let Some((start, end)) = line.rsplit_once('"') {
            let mut start = start.to_owned();
            start.pop();
            all.push(with(&format!("{start}\"{end}")));
        }
        all.push(with(&format!("# {line}\n]")));
        all.push(with(&format!("{line} x")));
        all.push(lines[..i].join("\n") + "\n[");
        let mut joined = lines.clone();
        let next = joined.get(i + 1).copied().unwrap_or_default();
        let both = format!("{line} {next}");
        joined.splice(i..(i + 2).min(lines.len()), [both.as_str()]);
        all.push(joined.join("\n") + "\n");
    }
    all
}

fn errors(root: &Path) -> Vec<String> {
    let mut p = Projects::new(vec![root.to_path_buf()]);
    p.refresh();
    let all = p.diagnostics().into_values().flatten();
    let errors = all.filter(|d| d.severity == Some(DiagnosticSeverity::ERROR));
    errors.map(|d| d.message.replace('\n', " | ")).collect()
}

/// The texts of the files that a rename changes.
pub(super) type Changes = BTreeMap<PathBuf, String>;

/// What a rename of each name changes, when it is offered. Every use of a name is asked, because
/// the answer must not depend on it, and each rename is returned once.
fn renames(p: &Projects) -> BTreeSet<Changes> {
    let mut all = BTreeSet::new();
    for (a, owns) in p.analyses() {
        let own = |id| a.uri(id).is_some_and(&owns);
        for file in a.index.files.iter().filter(|f| own(f.id)) {
            let text = a.index.sources.text(file.id).unwrap();
            let tokens = lex(text, file.id).tokens.into_iter();
            for name in tokens.filter(|t| matches!(t.tok, Tok::Ident(_))) {
                let Ok(edit) = nav::rename(a, file.id, name.span.start, "renamed") else {
                    continue;
                };
                let changes = edit.changes.unwrap().into_iter().map(|(uri, edits)| {
                    let path = uri_to_path(&uri).unwrap();
                    let text = fs::read_to_string(&path).unwrap();
                    (path, apply(&text, edits))
                });
                all.insert(changes.collect());
            }
        }
    }
    all
}

pub(super) fn apply(text: &str, mut edits: Vec<TextEdit>) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    edits.sort_by_key(|e| Reverse((e.range.start.line, e.range.start.character)));
    for e in edits {
        let (from, to) = (e.range.start.character, e.range.end.character);
        let line = &mut lines[e.range.start.line as usize];
        line.replace_range(from as usize..to as usize, &e.new_text);
    }
    lines.join("\n") + "\n"
}

/// The errors of a window on the disk after `changes`, which are taken back.
pub(super) fn errors_after(root: &Path, changes: &Changes) -> Vec<String> {
    let read = |path: &PathBuf| (path.clone(), fs::read_to_string(path).unwrap());
    let before: Changes = changes.keys().map(read).collect();
    let put = |files: &Changes| {
        files
            .iter()
            .for_each(|(f, text)| fs::write(f, text).unwrap())
    };
    put(changes);
    let found = errors(root);
    put(&before);
    found
}

/// Makes every mistake in one window and returns the renames that would break it. What is left
/// after a rename is the same for every mistake, so each one is tried once.
fn sweep(files: &Files) -> Vec<String> {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    files.iter().for_each(|(f, text)| write(root, &[(f, text)]));
    assert_eq!(errors(root), [""; 0], "the window has errors by itself");
    let mut tried: BTreeMap<Changes, Vec<String>> = BTreeMap::new();
    let mut broken = Vec::new();
    let is_config = |(file, _): &(&String, &String)| file.ends_with("veld.toml");
    let configs = files.iter().filter(is_config);
    for (config, bad) in
        configs.flat_map(|(f, good)| damaged(good).into_iter().map(move |b| (f, b)))
    {
        let path = root.join(config);
        // The mistake is typed in a healthy window, or the window is opened on the saved one.
        let mut typed = Projects::new(vec![root.to_path_buf()]);
        typed.refresh();
        typed.open(&path, 1, bad.clone());
        typed.refresh();
        fs::write(&path, &bad).unwrap();
        let mut saved = Projects::new(vec![root.to_path_buf()]);
        saved.refresh();
        for (p, how) in [(typed, "typed"), (saved, "saved")] {
            // Without an error there the text is another config, and a rename may follow it.
            if !problems(&p).iter().any(|e| e.contains("veld.toml")) {
                continue;
            }
            for changes in renames(&p) {
                fs::write(&path, &files[config]).unwrap();
                let left = tried.entry(changes);
                let left = left.or_insert_with_key(|changes| errors_after(root, changes));
                if let Some(error) = left.first() {
                    broken.push(format!("{config}, {how}: {bad:?} -> {error}"));
                }
            }
        }
        fs::write(&path, &files[config]).unwrap();
    }
    assert!(!tried.is_empty(), "no rename was offered at all");
    broken
}

#[test]
fn no_mistake_in_a_config_lets_a_rename_break_a_project() {
    let sweeps = windows().into_iter().map(|(about, files)| {
        let sweep = thread::spawn(move || sweep(&files));
        (about, sweep)
    });
    let sweeps: Vec<_> = sweeps.collect();
    let broken = sweeps.into_iter().flat_map(|(about, sweep)| {
        let broken = sweep.join().expect(about);
        broken.into_iter().map(move |b| format!("{about}: {b}"))
    });
    let broken: Vec<_> = broken.collect();
    assert!(broken.is_empty(), "{broken:#?}");
}
