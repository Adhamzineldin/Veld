use super::*;
use crate::nav::RenameError;
use std::{fs, slice};

mod damage;
mod language;
mod sweep;

const LIBRARY: &str = "[service]\nname = \"s\"\ncontracts = \".\"\n";

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

/// The projects of `folders` as paths relative to `base`.
fn found(base: &Path, folders: &[&str]) -> Vec<String> {
    let folders = folders.iter().map(|f| base.join(f)).collect();
    let mut p = Projects::new(folders);
    p.refresh();
    let base = path_key(base);
    let roots = p.projects.iter().map(|p| match &p.place {
        Some(place) => place.key[base.len()..].trim_matches('/').to_owned(),
        None => "(outside)".to_owned(),
    });
    roots.collect()
}

#[test]
fn a_project_is_a_config_that_is_not_a_member() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace = "[workspace]\nname = \"w\"\nmembers = [\"app\", \"iam\"]\n";
    write(
        tmp.path(),
        &[
            ("repo/shop/veld.toml", workspace),
            ("repo/shop/app/veld.toml", LIBRARY),
            (
                "repo/shop/iam/veld.toml",
                &LIBRARY.replace("\"s\"", "\"i\""),
            ),
            ("repo/shop/tools/own/veld.toml", LIBRARY),
            ("repo/node_modules/x/veld.toml", LIBRARY),
            ("repo/notes/loose.veld", "model Loose {\n  id: uuid\n}\n"),
        ],
    );
    // A config in a workspace that does not list it is an error of its own (`E0710`). The
    // folder itself has the loose files.
    assert_eq!(
        found(tmp.path(), &["repo"]),
        ["repo/shop", "repo/shop/tools/own", "repo"]
    );
    // Two members of one workspace opened as folders are one project.
    assert_eq!(
        found(tmp.path(), &["repo/shop/app", "repo/shop/iam"]),
        ["repo/shop"]
    );
    // A folder inside another one adds nothing.
    assert_eq!(
        found(tmp.path(), &["repo/notes", "repo"]),
        found(tmp.path(), &["repo"])
    );
    // A member with a mistake stays with its workspace.
    write(tmp.path(), &[("repo/shop/app/veld.toml", "[servic]\n")]);
    assert_eq!(found(tmp.path(), &["repo/shop/app"]), ["repo/shop"]);
}

#[test]
fn a_file_belongs_to_the_innermost_project() {
    let tmp = tempfile::tempdir().unwrap();
    let model = "model Loose {\n  id: uuid\n}\n";
    write(
        tmp.path(),
        &[
            ("outer/loose.veld", model),
            ("outer/inner/veld.toml", LIBRARY),
            ("outer/inner/a.veld", model),
            ("outer/inner_not/b.veld", "model Other {\n  id: uuid\n}\n"),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().join("outer")]);
    p.refresh();
    let root_of = |path: &str| {
        let (a, file) = p.locate(&tmp.path().join(path)).unwrap();
        (
            a.config_path.is_some(),
            a.index.file(file).unwrap().package.clone(),
        )
    };
    assert_eq!(root_of("outer/inner/a.veld"), (true, "s".to_owned()));
    assert!(!root_of("outer/loose.veld").0);
    assert!(!root_of("outer/inner_not/b.veld").0);
    // One `Loose` in each project: no clash, and each file is reported once.
    let problems: Vec<Diagnostic> = p.diagnostics().into_values().flatten().collect();
    assert!(
        problems.iter().all(|d| d.message.contains("never used")),
        "{problems:?}"
    );
}

#[test]
fn a_file_without_a_folder_finds_its_project() {
    let tmp = tempfile::tempdir().unwrap();
    let (used, user) = (
        "model A {\n  id: uuid\n}\n",
        "use a.{A}\nmodel B {\n  a: A\n}\n",
    );
    write(
        tmp.path(),
        &[
            ("p/veld.toml", LIBRARY),
            ("p/a.veld", used),
            ("p/b.veld", user),
        ],
    );
    let mut p = Projects::new(Vec::new());
    let path = tmp.path().join("p/b.veld");
    p.open(&path, 1, user.to_owned());
    p.refresh();
    let (a, _) = p.locate(&path).unwrap();
    assert!(
        !a.has_errors(),
        "the import is found: {:?}",
        a.index.diagnostics
    );
    // One that is in no project is still served, and forgotten when it is closed.
    let alone = tmp.path().join("alone.veld");
    p.open(&alone, 1, used.to_owned());
    p.refresh();
    assert!(p.locate(&alone).is_some());
    p.close(&alone);
    p.refresh();
    assert!(p.locate(&alone).is_none());
}

const QUIET: &str = "[lint]\nunused-model = \"off\"\nmissing-description = \"off\"\n";
const MONEY: &str = "model Money {\n  n: int\n}\n";

/// A workspace in `name` whose library is the directory `shared` beside it.
fn with_shared_library(root: &Path, name: &str) {
    let workspace =
        format!("[workspace]\nname = \"{name}\"\nmembers = [\"app\", \"lib\"]\n{QUIET}");
    let library = "[library]\nname = \"common\"\ncontracts = \"../../shared\"\n";
    let user = "use common:money.{Money}\nmodel A {\n  m: Money\n}\n";
    write(
        &root.join(name),
        &[
            ("veld.toml", &workspace),
            ("lib/veld.toml", library),
            ("app/veld.toml", LIBRARY),
            ("app/a.veld", user),
        ],
    );
    write(root, &[("shared/money.veld", MONEY)]);
}

/// The problems of a window as `file: code`.
fn problems(p: &Projects) -> Vec<String> {
    let code = |d: &Diagnostic| match &d.code {
        Some(lsp_types::NumberOrString::String(code)) => code.clone(),
        Some(lsp_types::NumberOrString::Number(_)) | None => String::new(),
    };
    let of_file = |(uri, found): (Uri, Vec<Diagnostic>)| -> Vec<String> {
        let path = uri_to_path(&uri).unwrap();
        let dir = path.parent().unwrap().file_name().unwrap();
        let place = Path::new(dir).join(path.file_name().unwrap());
        let place = place.to_string_lossy().replace('\\', "/");
        found
            .iter()
            .map(|d| format!("{place}: {}", code(d)))
            .collect()
    };
    p.diagnostics().into_iter().flat_map(of_file).collect()
}

/// The number of edits of a rename of `Money` at its declaration.
fn rename_money(p: &Projects, shared: &Path) -> Result<usize, RenameError> {
    let (a, file) = p.locate(shared).unwrap();
    let edit = nav::rename(a, file, 6, "Cash")?;
    Ok(edit.changes.unwrap().values().map(Vec::len).sum())
}

#[test]
fn contracts_beside_a_project_belong_to_it() {
    let tmp = tempfile::tempdir().unwrap();
    with_shared_library(tmp.path(), "backend");
    // The folder is the repository, whose loose files are not the ones of the library.
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    let shared = tmp.path().join("shared/money.veld");
    p.open(&shared, 1, MONEY.to_owned());
    p.refresh();
    assert_eq!(problems(&p), [""; 0]);
    let (a, file) = p.locate(&shared).unwrap();
    assert_eq!(a.index.file(file).unwrap().package, "common");
    // The declaration, the import and the field.
    assert_eq!(rename_money(&p, &shared), Ok(3));
    // A new file there is part of it before it is saved.
    let coins = tmp.path().join("shared/coins.veld");
    p.open(
        &coins,
        1,
        "use money.{Money}\nmodel Coin { m: Money }\n".into(),
    );
    p.refresh();
    assert_eq!(problems(&p), [""; 0]);
}

#[test]
fn a_directory_of_two_projects_is_followed_by_both_and_not_renamed_in() {
    let tmp = tempfile::tempdir().unwrap();
    with_shared_library(tmp.path(), "one");
    with_shared_library(tmp.path(), "two");
    let folders = ["one", "two"].map(|f| tmp.path().join(f));
    let mut p = Projects::new(folders.to_vec());
    let shared = tmp.path().join("shared/money.veld");
    p.open(&shared, 1, MONEY.to_owned());
    p.refresh();
    assert_eq!(problems(&p), [""; 0]);
    let refused = RenameError::Shared {
        name: "Money".into(),
        file: "money.veld".into(),
    };
    assert_eq!(rename_money(&p, &shared), Err(refused));
    // Both see the unsaved text, and an error in it is reported once.
    p.open(&shared, 2, "model Cash {\n  n: Nope\n}\n".into());
    p.refresh();
    assert_eq!(
        problems(&p),
        [
            "app/a.veld: E0205",
            "shared/money.veld: E0205",
            "app/a.veld: E0205"
        ]
    );
}

#[test]
fn a_mistake_in_a_config_does_not_give_its_contracts_away() {
    let tmp = tempfile::tempdir().unwrap();
    with_shared_library(tmp.path(), "one");
    let coins = "use money.{Money}\nmodel Coin {\n  m: Money\n}\n";
    write(tmp.path(), &[("shared/coins.veld", coins)]);
    let shared = tmp.path().join("shared/money.veld");
    let member = tmp.path().join("one/app/veld.toml");
    let mistake = LIBRARY.replace("name", "nam");
    let unchecked = || Err(RenameError::Unchecked("the mistake in `veld.toml`".into()));
    // Known since the start, or made while the window is open.
    for folder in [tmp.path().to_path_buf(), tmp.path().join("one")] {
        let mut p = Projects::new(vec![folder]);
        p.open(&shared, 1, MONEY.to_owned());
        p.open(&tmp.path().join("shared/coins.veld"), 1, coins.to_owned());
        p.refresh();
        assert_eq!(rename_money(&p, &shared), Ok(5));
        p.open(&member, 1, mistake.clone());
        p.refresh();
        assert_eq!(problems(&p), ["one/veld.toml: E0701"]);
        assert_eq!(rename_money(&p, &shared), unchecked());
    }
    // The project without a mistake does not speak for the other one.
    with_shared_library(tmp.path(), "two");
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.open(&tmp.path().join("two/app/veld.toml"), 1, mistake);
    p.open(&shared, 1, MONEY.to_owned());
    p.refresh();
    let refused = RenameError::Unchecked("the mistake shown in `two/veld.toml`".into());
    assert_eq!(rename_money(&p, &shared), Err(refused));
    // It answers for the shared files, also when it is found after the other one, and it still
    // finds the uses in `one`, whose packages are known from before the mistake.
    with_shared_library(tmp.path(), "three");
    p.open(
        &tmp.path().join("one/app/veld.toml"),
        1,
        "[servic]\n".into(),
    );
    p.disk_changed(&[tmp.path().join("three/veld.toml")]);
    p.refresh();
    let at = Position::new(0, 7);
    let found = p.references(&shared, at, false).unwrap();
    assert_eq!(
        uses(&found),
        [
            "app/a.veld:1",
            "app/a.veld:1",
            "app/a.veld:3",
            "app/a.veld:3",
            "shared/coins.veld:1",
            "shared/coins.veld:3"
        ]
    );
}

#[test]
fn a_project_that_a_broken_config_mentions_still_answers() {
    let tmp = tempfile::tempdir().unwrap();
    let root = "[workspace]\nname = \"w\"\nmembers = [\"app\"]\nexclude = [\"tools\"]\n";
    let server = "[server]\nemitter = \"node\"\nout = \"../gen\"\napp = \"../tools\"\n";
    let app = format!("{LIBRARY}{server}");
    let user = "use money.{Money}\nmodel U {\n  m: Money\n}\n";
    write(
        tmp.path(),
        &[
            ("repo/veld.toml", root),
            ("repo/app/veld.toml", &app),
            ("repo/tools/veld.toml", LIBRARY),
            ("repo/tools/money.veld", MONEY),
            ("repo/tools/u.veld", user),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().join("repo")]);
    let config = tmp.path().join("repo/app/veld.toml");
    p.open(&config, 1, app.replace("app =", "ap ="));
    p.refresh();
    let money = tmp.path().join("repo/tools/money.veld");
    let found = p.references(&money, Position::new(0, 7), false);
    assert_eq!(uses(&found.unwrap()), ["tools/u.veld:1", "tools/u.veld:3"]);
    // Whether an unknown key means it as contracts is not known. `app` never does.
    let refused = RenameError::Unchecked("the mistake shown in `repo/veld.toml`".into());
    assert_eq!(rename_money(&p, &money), Err(refused));
    for (version, text) in [(2, app.replace("name", "nam")), (3, app)] {
        p.open(&config, version, text);
        p.refresh();
        assert_eq!(rename_money(&p, &money), Ok(3));
    }
}

#[test]
fn what_a_project_read_before_a_mistake_is_remembered() {
    let tmp = tempfile::tempdir().unwrap();
    with_shared_library(tmp.path(), "one");
    let shared = tmp.path().join("shared/money.veld");
    let library = tmp.path().join("one/lib/veld.toml");
    let text = fs::read_to_string(&library).unwrap();
    let unchecked = || Err(RenameError::Unchecked("the mistake in `veld.toml`".into()));
    // `None`: the file is deleted. The config of the library is not in the second folder.
    let elsewhere = text.replace("contracts = \"../../shared\"", "contract = 1");
    for change in [Some(elsewhere), None] {
        for folder in [tmp.path().to_path_buf(), tmp.path().join("one/app")] {
            fs::write(&library, &text).unwrap();
            let mut p = Projects::new(vec![folder]);
            p.open(&shared, 1, MONEY.to_owned());
            p.refresh();
            assert_eq!(rename_money(&p, &shared), Ok(3));
            match &change {
                Some(text) => fs::write(&library, text).unwrap(),
                None => fs::remove_file(&library).unwrap(),
            }
            p.disk_changed(slice::from_ref(&library));
            p.refresh();
            assert_eq!(problems(&p).len(), 1, "{:?}", problems(&p));
            assert_eq!(rename_money(&p, &shared), unchecked());
        }
    }
}

#[test]
fn a_broken_workspace_may_list_the_projects_inside_it() {
    let tmp = tempfile::tempdir().unwrap();
    // With a mistake in the name of its table it is no workspace, and each member that has a
    // name is a project of its own. A pattern names no directory.
    let workspace = "[workspac]\nname = \"w\"\nmembers = [\"libs/*\", \"apps/*\"]\n";
    let library = "[library]\nname = \"lib\"\ncontracts = \".\"\n";
    let user = "use lib:money.{Money}\nmodel B {\n  m: Money\n}\n";
    write(
        tmp.path(),
        &[
            ("w/veld.toml", workspace),
            ("w/libs/lib/veld.toml", library),
            ("w/libs/lib/money.veld", MONEY),
            ("w/apps/app/veld.toml", LIBRARY),
            ("w/apps/app/b.veld", user),
            ("beside/veld.toml", LIBRARY),
            ("beside/money.veld", MONEY),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let money = tmp.path().join("w/libs/lib/money.veld");
    let unchecked = Err(RenameError::Unchecked(
        "the mistake shown in `w/veld.toml`".into(),
    ));
    assert_eq!(rename_money(&p, &money), unchecked);
    // A project that is not inside it goes on.
    let beside = tmp.path().join("beside/money.veld");
    assert_eq!(rename_money(&p, &beside), Ok(1));
    let mended = workspace.replace("workspac", "workspace");
    p.open(&tmp.path().join("w/veld.toml"), 1, mended);
    p.refresh();
    assert_eq!(rename_money(&p, &money), Ok(3));
}

/// `one` with its contracts, and the workspace `two` whose library reads them as well. The
/// app of `two` imports `Money` from there.
fn with_library_inside_another(root: &Path) {
    let workspace = format!("[workspace]\nname = \"two\"\nmembers = [\"app\", \"lib\"]\n{QUIET}");
    let user = "use lib:money.{Money}\nmodel B {\n  m: Money\n}\n";
    write(
        root,
        &[
            ("one/veld.toml", &format!("{LIBRARY}{QUIET}")),
            ("one/a.veld", "model Alone {\n  n: int\n}\n"),
            ("one/money.veld", MONEY),
            ("two/veld.toml", &workspace),
            (
                "two/lib/veld.toml",
                "[library]\ncontracts = \"../../one\"\n",
            ),
            ("two/app/veld.toml", LIBRARY),
            ("two/app/b.veld", user),
        ],
    );
}

/// The answer to a rename while the config of `two` has a mistake.
fn unchecked_for_two() -> Result<usize, RenameError> {
    let mistake = "the mistake shown in `two/veld.toml`";
    Err(RenameError::Unchecked(mistake.into()))
}

#[test]
fn contracts_that_a_broken_config_lost_are_found_by_their_imports() {
    let tmp = tempfile::tempdir().unwrap();
    with_library_inside_another(tmp.path());
    write(
        tmp.path(),
        &[
            ("two/lib/veld.toml", "[library]\nname =\n"),
            // The same file name with something else in it.
            ("three/veld.toml", &format!("{LIBRARY}{QUIET}")),
            ("three/money.veld", "model Money2 {\n  n: int\n}\n"),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let money = tmp.path().join("one/money.veld");
    assert_eq!(rename_money(&p, &money), unchecked_for_two());
    // The whole directory is read, also what nobody imports yet.
    let alone = tmp.path().join("one/a.veld");
    assert_eq!(rename_money(&p, &alone), unchecked_for_two());
    let three = tmp.path().join("three/money.veld");
    assert_eq!(rename_money(&p, &three), Ok(1), "it is not the one");
    // Without the import nothing in `two` needs it.
    let user = tmp.path().join("two/app/b.veld");
    p.open(&user, 1, "model B {\n  m: int\n}\n".into());
    p.refresh();
    assert_eq!(rename_money(&p, &money), Ok(1));
    // One in the default directory may be an old copy: the library does not say where it is.
    p.open(&user, 2, fs::read_to_string(&user).unwrap());
    let copy = tmp.path().join("two/lib/contracts/money.veld");
    write(tmp.path(), &[("two/lib/contracts/money.veld", MONEY)]);
    p.disk_changed(&[copy]);
    p.refresh();
    assert_eq!(rename_money(&p, &money), unchecked_for_two());
    // It is the one when the library is fine and the mistake is in another file.
    let fine = "[library]\nname = \"lib\"\n";
    let mistake = LIBRARY.replace("name", "nam");
    let configs = [("lib", fine), ("app", &mistake)];
    let configs = configs.map(|(member, text)| {
        let config = tmp.path().join(format!("two/{member}/veld.toml"));
        fs::write(&config, text).unwrap();
        config
    });
    p.disk_changed(&configs);
    p.refresh();
    assert_eq!(problems(&p), ["two/veld.toml: E0701"]);
    assert_eq!(rename_money(&p, &money), Ok(1));
}

#[test]
fn the_contracts_beside_a_broken_project_tell_as_well() {
    let tmp = tempfile::tempdir().unwrap();
    with_library_inside_another(tmp.path());
    let user = tmp.path().join("two/app/b.veld");
    let text = fs::read_to_string(&user).unwrap();
    fs::remove_file(&user).unwrap();
    write(
        tmp.path(),
        &[
            ("two/lib/veld.toml", "[library]\nname =\n"),
            (
                "two/app/veld.toml",
                "[service]\ncontracts = \"../../contracts/app\"\n",
            ),
            ("contracts/app/b.veld", &text),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let money = tmp.path().join("one/money.veld");
    assert_eq!(rename_money(&p, &money), unchecked_for_two());
    assert_eq!(problems(&p), ["two/veld.toml: E0700"]);
}

#[test]
fn contracts_that_a_broken_config_lost_are_found_by_its_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    with_library_inside_another(tmp.path());
    // The app does not import from it, so nothing but the snapshot tells.
    write(
        tmp.path(),
        &[("two/app/b.veld", "model B {\n  m: int\n}\n")],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let snapshot = p.projects.iter().find_map(|p| {
        let is_two = p.place.as_ref().is_some_and(|p| p.key.ends_with("/two"));
        let ir = p.analysis.as_ref()?.index.ir.as_ref()?;
        is_two.then(|| serde_json::to_string(ir).unwrap())
    });
    write(
        tmp.path(),
        &[
            ("two/veld.lock.ir.json", &snapshot.unwrap()),
            ("two/lib/veld.toml", "[library]\nname =\n"),
        ],
    );
    let money = tmp.path().join("one/money.veld");
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    assert_eq!(rename_money(&p, &money), unchecked_for_two());
    fs::remove_file(tmp.path().join("two/veld.lock.ir.json")).unwrap();
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    assert_eq!(rename_money(&p, &money), Ok(1), "it was never generated");
}

#[test]
fn an_unsaved_mistake_does_not_hide_what_the_saved_config_says() {
    let tmp = tempfile::tempdir().unwrap();
    with_library_inside_another(tmp.path());
    let money = tmp.path().join("one/money.veld");
    let library = tmp.path().join("two/lib/veld.toml");
    // The editor restores an unsaved text before the first look at the projects.
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    let mistake = "[library]\nname =\n";
    p.open(&library, 1, mistake.to_owned());
    p.refresh();
    assert_eq!(rename_money(&p, &money), unchecked_for_two());
    fs::write(&library, mistake).unwrap();
    p.disk_changed(slice::from_ref(&library));
    p.refresh();
    assert_eq!(rename_money(&p, &money), unchecked_for_two());
}

#[test]
fn a_project_is_still_understood_while_its_config_has_a_mistake() {
    let user = "use money.{Money}\nmodel A {\n  m: Money\n}\n";
    for (dir, line) in [
        ("two/contracts", ""),
        ("notes", "contracts = \"../notes\"\n"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let good = format!("[service]\nname = \"two\"\n{line}{QUIET}");
        let files = [("a.veld", user), ("money.veld", MONEY)];
        write(&tmp.path().join(dir), &files);
        write(tmp.path(), &[("two/veld.toml", &good)]);
        let config = tmp.path().join("two/veld.toml");
        let file = tmp.path().join(dir).join("a.veld");
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.open(&file, 1, user.to_owned());
        p.refresh();
        let found = |p: &Projects| uses(&p.references(&file, Position::new(2, 6), true).unwrap());
        let before = found(&p);
        assert_eq!(before.len(), 3);
        // Twice: the second analysis with the mistake follows one that had it, too.
        for version in 1..3 {
            p.open(&config, version, format!("{good}[servic]\n"));
            p.refresh();
            assert_eq!(found(&p), before, "{dir}");
            assert_eq!(problems(&p), ["two/veld.toml: E0701"]);
            let money = tmp.path().join(dir).join("money.veld");
            let refused = RenameError::Unchecked("the mistake in `veld.toml`".into());
            assert_eq!(rename_money(&p, &money), Err(refused));
        }
    }
}

#[test]
fn nothing_beside_a_project_is_renamed_while_another_may_read_it() {
    let tmp = tempfile::tempdir().unwrap();
    with_shared_library(tmp.path(), "one");
    let own = "model Own {\n  n: int\n}\n";
    // Since the start, and its text does not say what it reads.
    let files = [
        ("two/veld.toml", "[service]\nname =\n"),
        ("one/app/b.veld", own),
    ];
    write(tmp.path(), &files);
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    let two = tmp.path().join("two/veld.toml");
    p.refresh();
    let shared = tmp.path().join("shared/money.veld");
    let unchecked = Err(RenameError::Unchecked(
        "the mistake shown in `two/veld.toml`".into(),
    ));
    assert_eq!(rename_money(&p, &shared), unchecked);
    // What is in its own directory is.
    assert_eq!(rename_money(&p, &tmp.path().join("one/app/b.veld")), Ok(1));
    p.open(&two, 1, LIBRARY.to_owned());
    p.refresh();
    assert_eq!(rename_money(&p, &shared), Ok(3));
}

#[test]
fn a_folder_with_a_slash_at_its_end_is_the_same_folder() {
    let tmp = tempfile::tempdir().unwrap();
    with_shared_library(tmp.path(), "one");
    let mut p = Projects::new(["one/", "shared/"].map(|f| tmp.path().join(f)).to_vec());
    p.refresh();
    assert_eq!(problems(&p), [""; 0]);
    assert_eq!(
        rename_money(&p, &tmp.path().join("shared/money.veld")),
        Ok(3)
    );
}

#[test]
fn a_directory_of_two_packages_is_not_renamed_in_and_all_uses_are_found() {
    let tmp = tempfile::tempdir().unwrap();
    let library = "[library]\ncontracts = \"../shared\"\n";
    let user = |lib: &str, model: &str| {
        format!("use {lib}:money.{{Money}}\nmodel {model} {{\n  m: Money\n}}\n")
    };
    let workspace =
        format!("[workspace]\nname = \"w\"\nmembers = [\"app\", \"l1\", \"l2\"]\n{QUIET}");
    write(
        tmp.path(),
        &[
            ("veld.toml", &workspace),
            ("l1/veld.toml", library),
            ("l2/veld.toml", library),
            ("shared/money.veld", MONEY),
            ("app/veld.toml", LIBRARY),
            ("app/a.veld", &user("l1", "A")),
            ("app/b.veld", &user("l2", "B")),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    assert_eq!(problems(&p), [""; 0]);
    let shared = tmp.path().join("shared/money.veld");
    let refused = RenameError::Shared {
        name: "Money".into(),
        file: "money.veld".into(),
    };
    assert_eq!(rename_money(&p, &shared), Err(refused));
    let everywhere = [
        "app/a.veld:1",
        "app/a.veld:3",
        "app/b.veld:1",
        "app/b.veld:3",
    ];
    let from = |file: &str, line, character| {
        let at = Position::new(line, character);
        uses(&p.references(&tmp.path().join(file), at, false).unwrap())
    };
    assert_eq!(from("shared/money.veld", 0, 7), everywhere);
    assert_eq!(from("app/a.veld", 2, 6), everywhere);
    // The field of one file is nobody else's.
    assert_eq!(from("app/a.veld", 2, 2), [""; 0]);
}

#[test]
fn the_uses_in_every_project_are_found() {
    let tmp = tempfile::tempdir().unwrap();
    with_shared_library(tmp.path(), "one");
    with_shared_library(tmp.path(), "two");
    write(
        tmp.path(),
        &[("two/app/more.veld", "use common:money.{Money}\n")],
    );
    let mut p = Projects::new(["one", "two"].map(|f| tmp.path().join(f)).to_vec());
    p.refresh();
    let at = Position::new(2, 6);
    let found = p.references(&tmp.path().join("one/app/a.veld"), at, true);
    // Both projects have an `app/a.veld`, and the declaration is there once.
    assert_eq!(
        uses(&found.unwrap()),
        [
            "app/a.veld:1",
            "app/a.veld:1",
            "app/a.veld:3",
            "app/a.veld:3",
            "app/more.veld:1",
            "shared/money.veld:1",
        ]
    );
    assert!(
        p.references(&tmp.path().join("no.veld"), at, true)
            .is_none()
    );
    // A module has no name in its file.
    let module = Position::new(0, 12);
    let found = p.references(&tmp.path().join("one/app/a.veld"), module, false);
    assert_eq!(
        uses(&found.unwrap()),
        ["app/a.veld:1", "app/a.veld:1", "app/more.veld:1"]
    );
}

/// Places as `dir/file:line`, sorted.
fn uses(found: &[Location]) -> Vec<String> {
    let place = |l: &Location| {
        let path = path_key(&uri_to_path(&l.uri).unwrap());
        let parts: Vec<&str> = path.rsplitn(3, '/').collect();
        format!("{}/{}:{}", parts[1], parts[0], l.range.start.line + 1)
    };
    let mut all: Vec<String> = found.iter().map(place).collect();
    all.sort();
    all
}

#[test]
fn the_problems_of_the_last_project_leave_with_it() {
    let tmp = tempfile::tempdir().unwrap();
    let broken = "model X {\n  a: Nope\n}\n";
    write(
        tmp.path(),
        &[("p/veld.toml", LIBRARY), ("p/x.veld", broken)],
    );
    let mut p = Projects::new(Vec::new());
    for file in ["p/x.veld", "loose.veld"].map(|f| tmp.path().join(f)) {
        p.open(&file, 1, broken.to_owned());
        assert!(p.refresh());
        assert_eq!(problems(&p).len(), 1);
        p.close(&file);
        assert!(p.refresh(), "there is something to publish");
        assert_eq!(problems(&p), [""; 0]);
        assert!(!p.refresh());
    }
}

#[test]
fn an_outside_project_leaves_with_its_last_open_file() {
    let tmp = tempfile::tempdir().unwrap();
    let broken = "model X {\n  a: Nope\n}\n";
    write(
        tmp.path(),
        &[
            ("work/veld.toml", LIBRARY),
            ("other/veld.toml", LIBRARY),
            ("other/x.veld", broken),
            ("other/y.veld", &broken.replace('X', "Y")),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().join("work")]);
    let files = ["other/x.veld", "other/y.veld"].map(|f| tmp.path().join(f));
    for f in &files {
        p.open(f, 1, fs::read_to_string(f).unwrap());
    }
    p.refresh();
    let both = ["other/x.veld: E0205", "other/y.veld: E0205"];
    assert_eq!(problems(&p), both);
    p.close(&files[0]);
    p.refresh();
    assert_eq!(problems(&p), both, "its project still has an open file");
    p.close(&files[1]);
    assert!(p.refresh());
    assert_eq!(problems(&p), [""; 0]);
}

#[test]
fn an_open_file_brings_a_project_the_search_does_not_find() {
    let tmp = tempfile::tempdir().unwrap();
    let (deep, built) = ("a/b/c/d/e/f/g", "build");
    for dir in [deep, built] {
        write(
            &tmp.path().join(dir),
            &[
                ("veld.toml", &format!("{LIBRARY}{QUIET}")),
                ("t.veld", "use u.{U}\nmodel T {\n  u: U\n}\n"),
                ("u.veld", "model U {\n  a: int\n}\n"),
            ],
        );
    }
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    for dir in [deep, built] {
        let file = tmp.path().join(dir).join("t.veld");
        p.open(&file, 1, fs::read_to_string(&file).unwrap());
        p.refresh();
        assert_eq!(problems(&p), [""; 0], "{dir}");
        assert!(p.locate(&file).unwrap().0.config_path.is_some(), "{dir}");
    }
}

#[test]
fn a_member_that_its_workspace_does_not_list_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace = "[workspace]\nname = \"w\"\nmembers = [\"app\"]\n";
    write(
        tmp.path(),
        &[
            ("veld.toml", workspace),
            ("app/veld.toml", LIBRARY),
            ("tools/veld.toml", LIBRARY),
            ("tools/t.veld", "use u.{U}\nmodel T {\n  u: U\n}\n"),
            ("tools/u.veld", "model U {\n  a: int\n}\n"),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    assert_eq!(problems(&p), ["tools/veld.toml: E0710"]);
    // Listing it is the fix, and it is seen before it is saved.
    let listed = workspace.replace("\"app\"", "\"app\", \"tools\"");
    write(
        tmp.path(),
        &[("tools/veld.toml", &LIBRARY.replace("\"s\"", "\"t\""))],
    );
    p.open(&tmp.path().join("veld.toml"), 1, format!("{listed}{QUIET}"));
    p.refresh();
    assert_eq!(problems(&p), [""; 0]);
}

#[test]
fn typing_outside_of_every_folder_does_not_search_again() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), &[("work/veld.toml", LIBRARY)]);
    let mut p = Projects::new(vec![tmp.path().join("work")]);
    let alone = tmp.path().join("alone.veld");
    p.open(&alone, 1, "model A { b: Nope }\n".into());
    p.refresh();
    let found = problems(&p);
    assert_eq!(found.len(), 1, "{found:?}");
    p.open(&alone, 2, "model A { b: int }\n".into());
    assert!(!p.moved, "the projects are the same");
    assert!(p.refresh());
    assert_eq!(problems(&p), [""; 0]);
}

#[test]
fn a_new_config_makes_a_project_of_loose_files() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), &[("a.veld", "model A {\n  id: uuid\n}\n")]);
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let file = tmp.path().join("a.veld");
    assert!(p.locate(&file).unwrap().0.config_path.is_none());
    write(tmp.path(), &[("veld.toml", LIBRARY)]);
    p.disk_changed(&[tmp.path().join("veld.toml")]);
    assert!(p.refresh());
    assert!(p.locate(&file).unwrap().0.config_path.is_some());
    assert!(!p.refresh(), "nothing changed since");
}

/// The files that a rename to `Cash` changes, with the number of edits in each.
fn cash(p: &Projects, file: &Path, at: Position) -> Result<Vec<String>, RenameError> {
    let (a, id) = p.locate(file).unwrap();
    let offset = a.lines(id).unwrap().offset(at);
    let edit = nav::rename(a, id, u32::try_from(offset).unwrap(), "Cash")?;
    let changes = edit.changes.unwrap().into_iter();
    let name = |uri: &Uri| {
        let path = path_key(&uri_to_path(uri).unwrap());
        path.rsplit('/').next().unwrap().to_owned()
    };
    let mut out: Vec<String> = changes
        .map(|(uri, edits)| format!("{}: {}", name(&uri), edits.len()))
        .collect();
    out.sort();
    Ok(out)
}

const TOOLS_ROOT: &str = "[workspace]\nname = \"w\"\nmembers = [\"app\"]\nexclude = [\"tools\"]\n";

/// `x` has the library `shared/common`. The project `w/tools` reads all of `shared` and uses the
/// library under another path. It is excluded from the workspace `w` around it, which has the
/// config `root`. Returns a file of `x` that uses `Money` at [`USE`].
fn with_a_wider_reader(dir: &Path, root: &str) -> PathBuf {
    with_shared_library(dir, "x");
    fs::remove_file(dir.join("shared/money.veld")).unwrap();
    let library = "[library]\nname = \"common\"\ncontracts = \"../../shared/common\"\n";
    let tools = "[service]\nname = \"t\"\ncontracts = \"../../shared\"\n";
    let order = "use common.money.{Money}\nmodel O {\n  m: Money\n}\n";
    write(
        dir,
        &[
            ("x/lib/veld.toml", library),
            ("shared/common/money.veld", MONEY),
            ("shared/orders/o.veld", order),
            ("w/veld.toml", root),
            ("w/app/veld.toml", LIBRARY),
            ("w/tools/veld.toml", tools),
        ],
    );
    dir.join("x/app/a.veld")
}

const USE: Position = Position {
    line: 2,
    character: 6,
};

#[test]
fn an_unsaved_workspace_counts_for_the_projects_inside_it() {
    let unlisted = TOOLS_ROOT.replace("exclude = [\"tools\"]\n", "");
    let mistake = TOOLS_ROOT.replace("name", "nam");
    // `tools` becomes a project of its own when this is typed, before it is saved.
    for saved in [unlisted, mistake] {
        let tmp = tempfile::tempdir().unwrap();
        let user = with_a_wider_reader(tmp.path(), &saved);
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        assert!(cash(&p, &user, USE).is_err());
        p.open(&tmp.path().join("w/veld.toml"), 1, TOOLS_ROOT.to_owned());
        p.refresh();
        let refused = RenameError::Shared {
            name: "Money".into(),
            file: "money.veld".into(),
        };
        assert_eq!(cash(&p, &user, USE), Err(refused));
        let config = |p: &String| p.contains("veld.toml");
        assert!(!problems(&p).iter().any(config), "{:?}", problems(&p));
    }
}

#[test]
fn a_broken_config_does_not_take_a_directory_of_a_healthy_project() {
    let user = "use money.{Money}\nmodel U {\n  m: Money\n}\n";
    // It names a directory below the one that the healthy project reads, or has its default one
    // there.
    for (reads, config, inner) in [
        (
            "shared",
            "[service]\nnam = \"b\"\ncontracts = \"../shared/billing\"\n",
            "shared/billing",
        ),
        ("b", "[service]\nnam = \"b\"\n", "b/contracts"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let healthy = format!("[service]\nname = \"h\"\ncontracts = \"../{reads}\"\n");
        write(
            tmp.path(),
            &[
                ("h/veld.toml", &healthy),
                ("b/veld.toml", config),
                (&format!("{reads}/money.veld"), MONEY),
                (&format!("{inner}/bill.veld"), user),
            ],
        );
        let bill = tmp.path().join(inner).join("bill.veld");
        let mut p = Projects::new(["h", "b"].map(|f| tmp.path().join(f)).to_vec());
        p.refresh();
        // Before the file is opened, and when each reader has its text.
        for _ in 0..2 {
            let found = p.references(&bill, USE, true).unwrap_or_default();
            assert_eq!(found.len(), 3, "{inner}: {:?}", uses(&found));
            assert_eq!(crate::symbols::find(&p, "").len(), 2, "{inner}");
            p.open(&bill, 1, user.to_owned());
            p.refresh();
        }
        // The broken one still reports its own config.
        let config = |p: &String| p.starts_with("b/veld.toml");
        assert!(problems(&p).iter().any(config), "{:?}", problems(&p));
    }
}

#[test]
fn a_second_mistake_does_not_make_the_first_project_forget() {
    let tmp = tempfile::tempdir().unwrap();
    let user = with_a_wider_reader(tmp.path(), TOOLS_ROOT);
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    assert!(cash(&p, &user, USE).is_err(), "two healthy ones read it");
    let tools = tmp.path().join("w/tools/veld.toml");
    p.open(&tools, 1, "[service]\nname = \"t\"\ncontracts =\n".into());
    p.refresh();
    let refused = |at: &str| {
        let mistake = format!("the mistake shown in `{at}/veld.toml`");
        Err(RenameError::Unchecked(mistake))
    };
    assert_eq!(cash(&p, &user, USE), refused("tools"));
    // Now `tools` counts as a part of the workspace, which cannot say that it is excluded.
    let root = tmp.path().join("w/veld.toml");
    p.open(&root, 1, TOOLS_ROOT.replace("name", "nam"));
    p.refresh();
    assert_eq!(cash(&p, &user, USE), refused("w"));
}

#[test]
fn typing_in_a_known_workspace_does_not_stop_the_other_projects() {
    let tmp = tempfile::tempdir().unwrap();
    with_shared_library(tmp.path(), "one");
    let root = "[workspace]\nname = \"w\"\nmembers = [\"app\"]\n";
    write(
        tmp.path(),
        &[("w/veld.toml", root), ("w/app/veld.toml", LIBRARY)],
    );
    let shared = tmp.path().join("shared/money.veld");
    let config = tmp.path().join("w/veld.toml");
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    for typed in ["[workspace]\nnam", "[workspac]\nname", "[workspace\nname"] {
        let text = root.replace("[workspace]\nname", typed);
        fs::write(&config, text).unwrap();
        p.disk_changed(slice::from_ref(&config));
        p.refresh();
        assert_eq!(rename_money(&p, &shared), Ok(3), "{typed}");
    }
    // The header is not finished, and the mistake is not one of the member.
    let shown = problems(&p);
    assert_eq!(shown, ["w/veld.toml: E0700"], "{shown:?}");
}

#[test]
fn a_broken_config_whose_contracts_are_its_own_directory_is_protected() {
    let tmp = tempfile::tempdir().unwrap();
    let inner = "[workspace]\nnam = \"w\"\nmembers = [\"app\"]\n[library]\nname = \"common\"\n";
    let user = "use common:money.{Money}\nmodel A {\n  m: Money\n}\n";
    write(
        tmp.path(),
        &[
            (
                "veld.toml",
                "[service]\nname = \"outer\"\ncontracts = \"lib\"\n",
            ),
            ("lib/veld.toml", &format!("{inner}contracts = \".\"\n")),
            ("lib/money.veld", MONEY),
            (
                "lib/app/veld.toml",
                "[service]\nname = \"app\"\ncontracts = \"../../api\"\n",
            ),
            ("api/a.veld", user),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let refused = RenameError::Unchecked("the mistake shown in `lib/veld.toml`".into());
    let money = tmp.path().join("lib/money.veld");
    assert_eq!(rename_money(&p, &money), Err(refused));
}

#[test]
fn loose_files_that_a_broken_config_mentions_know_each_other() {
    let tmp = tempfile::tempdir().unwrap();
    let server = "[service]\nname = \"s\"\n[server]\nemitter = \"node\"\napp = \"../web\"\n";
    let user = "use web.money.{Money}\nmodel U {\n  m: Money\n}\n";
    write(
        tmp.path(),
        &[
            ("server/veld.toml", server),
            ("web/money.veld", MONEY),
            ("web/u.veld", user),
        ],
    );
    let config = tmp.path().join("server/veld.toml");
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    for (version, text) in [(1, server.to_owned()), (2, server.replace("name", "nam"))] {
        p.open(&config, version, text);
        p.refresh();
        let found = p.references(&tmp.path().join("web/u.veld"), USE, true);
        assert_eq!(found.unwrap_or_default().len(), 3, "version {version}");
    }
}

#[test]
fn a_member_that_is_not_listed_stops_only_the_renames_in_what_it_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let listed = "[workspace]\nname = \"w\"\nmembers = [\"app\", \"tools\"]\n";
    let user = with_a_wider_reader(tmp.path(), listed);
    let other = "[library]\nname = \"o\"\ncontracts = \"../other\"\n";
    write(
        tmp.path(),
        &[
            ("w/app/contracts/money.veld", MONEY),
            ("z/veld.toml", other),
            ("other/money.veld", MONEY),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let root = tmp.path().join("w/veld.toml");
    p.open(&root, 1, listed.replace(", \"tools\"", ""));
    p.refresh();
    let shown = problems(&p);
    assert!(
        shown.contains(&"tools/veld.toml: E0710".into()),
        "{shown:?}"
    );
    let refused = RenameError::Unchecked("the mistake shown in `tools/veld.toml`".into());
    assert_eq!(cash(&p, &user, USE), Err(refused));
    // Its workspace, which had it before, and a project that has nothing to do with it.
    for free in ["w/app/contracts/money.veld", "other/money.veld"] {
        assert_eq!(rename_money(&p, &tmp.path().join(free)), Ok(1), "{free}");
    }
}

#[test]
fn a_contract_that_cannot_be_read_does_not_hide_that_the_others_are_shared() {
    let tmp = tempfile::tempdir().unwrap();
    let user = with_a_wider_reader(tmp.path(), TOOLS_ROOT);
    // Not UTF-8. `veld check` stops at it.
    let latin = tmp.path().join("shared/orders/latin.veld");
    fs::write(&latin, b"// caf\xe9\n").unwrap();
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let shown = p.diagnostics().into_values().flatten();
    let shown: Vec<String> = shown.map(|d| d.message).collect();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown.concat().contains("latin.veld"), "{shown:?}");
    let refused = RenameError::Unchecked("the mistake shown in `tools/veld.toml`".into());
    assert_eq!(cash(&p, &user, USE), Err(refused));
    // In the project itself only the open files are known.
    let order = tmp.path().join("shared/orders/o.veld");
    p.open(&order, 1, fs::read_to_string(&order).unwrap());
    p.refresh();
    let refused = RenameError::Unchecked("the mistake in `veld.toml`".into());
    assert_eq!(cash(&p, &order, Position::new(1, 6)), Err(refused));
    fs::remove_file(&latin).unwrap();
    p.disk_changed(&[latin]);
    p.refresh();
    let shown = problems(&p);
    assert!(!shown.concat().contains("veld.toml"), "{shown:?}");
    assert!(matches!(
        cash(&p, &user, USE),
        Err(RenameError::Shared { .. })
    ));
}

#[test]
fn a_mistake_in_a_member_is_shown_with_the_name_of_its_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = "[workspace]\nname = \"w\"\nmembers = [\"app\", \"lib\"]\n";
    write(
        tmp.path(),
        &[
            ("veld.toml", root),
            ("app/veld.toml", LIBRARY),
            ("lib/veld.toml", "[library]\nname = \"l\"\n"),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    let mut shown = |file: &str, text: &str| {
        let path = tmp.path().join(file);
        p.open(&path, 1, text.to_owned());
        p.refresh();
        let all: Vec<Diagnostic> = p.diagnostics().into_values().flatten().collect();
        p.close(&path);
        assert_eq!(all.len(), 1, "{all:?}");
        all[0].message.clone()
    };
    for text in ["[library]\nnam = \"l\"\n", "[library]\nname =\n"] {
        let message = shown("lib/veld.toml", text);
        assert!(message.ends_with("\nin `lib/veld.toml`"), "{message}");
    }
    // One in the root itself, and one that names the file already.
    let message = shown("veld.toml", &root.replace("name", "nam"));
    assert!(!message.contains("\nin "), "{message}");
    let message = shown("lib/veld.toml", "[hooks]\n");
    assert_eq!(message.matches("lib/veld.toml").count(), 1, "{message}");
}

#[test]
fn the_default_contracts_of_a_member_are_protected_while_its_workspace_is_broken() {
    let tmp = tempfile::tempdir().unwrap();
    let outer = "[service]\nname = \"outer\"\ncontracts = \"svc/app/contracts/common\"\n";
    let order = "use common.money.{Money}\nmodel O {\n  m: Money\n}\n";
    write(
        tmp.path(),
        &[
            ("veld.toml", outer),
            // Neither the pattern nor the file of the member names the directory.
            (
                "svc/veld.toml",
                "[workspace]\nnam = \"w\"\nmembers = [\"*\"]\n",
            ),
            ("svc/app/veld.toml", "[service]\n"),
            ("svc/app/contracts/common/money.veld", MONEY),
            ("svc/app/contracts/o.veld", order),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let refused = RenameError::Unchecked("the mistake shown in `svc/veld.toml`".into());
    let money = tmp.path().join("svc/app/contracts/common/money.veld");
    assert_eq!(rename_money(&p, &money), Err(refused));
}

#[test]
fn a_deleted_workspace_that_is_still_open_does_not_hide_the_mistake_of_a_member() {
    let tmp = tempfile::tempdir().unwrap();
    let root = "[workspace]\nname = \"w\"\nmembers = [\"app\"]\n";
    write(
        tmp.path(),
        &[
            ("w/veld.toml", root),
            ("w/app/veld.toml", "[servic]\nname = \"a\"\n"),
        ],
    );
    let config = tmp.path().join("w/veld.toml");
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.open(&config, 1, root.to_owned());
    p.refresh();
    assert_eq!(problems(&p), ["w/veld.toml: E0701"]);
    fs::remove_file(&config).unwrap();
    p.disk_changed(slice::from_ref(&config));
    p.refresh();
    assert_eq!(problems(&p), ["app/veld.toml: E0701"]);
}

#[test]
fn a_workspace_in_an_inline_table_reports_a_mistake_once() {
    let tmp = tempfile::tempdir().unwrap();
    let root = "workspace = { name = \"w\", members = [\"app\"] }\n";
    write(
        tmp.path(),
        &[
            ("w/veld.toml", root),
            ("w/app/veld.toml", "[service]\nnam = \"a\"\n"),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    assert_eq!(problems(&p), ["w/veld.toml: E0701"]);
}

#[test]
fn a_deleted_config_does_not_speak_for_the_next_one_at_its_place() {
    let tmp = tempfile::tempdir().unwrap();
    with_shared_library(tmp.path(), "one");
    let config = tmp.path().join("tools/veld.toml");
    let shared = tmp.path().join("shared/money.veld");
    let old = "[service]\nname = \"t\"\ncontracts = \"../elsewhere\"\n";
    write(tmp.path(), &[("tools/veld.toml", old)]);
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    fs::remove_file(&config).unwrap();
    p.disk_changed(slice::from_ref(&config));
    p.refresh();
    assert_eq!(rename_money(&p, &shared), Ok(3));
    // Another project is made there, and it is not finished.
    fs::write(&config, "[library]\nname = \"new\"\ncontracts =\n").unwrap();
    p.disk_changed(slice::from_ref(&config));
    p.refresh();
    let mut anew = Projects::new(vec![tmp.path().to_path_buf()]);
    anew.refresh();
    assert_eq!(rename_money(&p, &shared), rename_money(&anew, &shared));
}

#[test]
fn an_unlisted_member_does_not_stop_the_other_projects() {
    // All of these are fine members once they are listed.
    for text in [
        "[service]\n",
        "[service]\nname = \"new\"\nconsumes = [\"app\"]\n",
        "[app]\nname = \"web\"\nuses = [\"app\"]\n",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        with_shared_library(tmp.path(), "one");
        write(
            tmp.path(),
            &[
                (
                    "w/veld.toml",
                    "[workspace]\nname = \"w\"\nmembers = [\"app\"]\n",
                ),
                ("w/app/veld.toml", "[service]\nname = \"app\"\n"),
                ("w/new/veld.toml", text),
            ],
        );
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        let shared = tmp.path().join("shared/money.veld");
        assert_eq!(rename_money(&p, &shared), Ok(3), "{text}");
    }
}

#[test]
fn a_mistake_in_a_config_above_is_shown_with_the_name_of_its_file() {
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        &[
            ("outer/veld.toml", "[service]\nname =\n"),
            ("outer/inner/veld.toml", LIBRARY),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().join("outer/inner")]);
    p.refresh();
    let all: Vec<_> = p.diagnostics().into_iter().collect();
    let shown: Vec<String> = all
        .iter()
        .flat_map(|(uri, found)| {
            found
                .iter()
                .map(|d| format!("{}: {}", uri.as_str(), d.message))
        })
        .collect();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].contains("outer/veld.toml"), "{shown:?}");
}

#[test]
fn the_case_of_a_path_does_not_matter_on_windows() {
    if !cfg!(windows) {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    with_shared_library(tmp.path(), "one");
    let two = "[service]\nname = \"two\"\ncontracts = \"../SHARED\"\n";
    write(tmp.path(), &[("two/veld.toml", two)]);
    let upper = PathBuf::from(tmp.path().to_string_lossy().to_uppercase());
    let mut p = Projects::new(vec![upper]);
    p.refresh();
    let shared = tmp.path().join("Shared/Money.veld");
    assert!(matches!(
        rename_money(&p, &shared),
        Err(RenameError::Shared { .. })
    ));
    let config = tmp.path().join("TWO/veld.toml");
    p.open(&config, 1, two.replace("name", "nam"));
    p.refresh();
    assert!(matches!(
        rename_money(&p, &shared),
        Err(RenameError::Unchecked(_))
    ));
}

#[test]
fn a_loose_file_that_a_guess_may_read_is_not_renamed_in() {
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        &[
            ("notes/money.veld", MONEY),
            ("two/veld.toml", "[library]\nname =\n"),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let refused = rename_money(&p, &tmp.path().join("notes/money.veld"));
    assert!(
        matches!(refused, Err(RenameError::Unchecked(_))),
        "{refused:?}"
    );
}

#[test]
fn a_deleted_config_takes_its_packages_with_it() {
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        &[
            (
                "p/veld.toml",
                "[library]\nname = \"p\"\ncontracts = \"../notes\"\n",
            ),
            ("notes/money.veld", MONEY),
        ],
    );
    let mut p = Projects::new(["p", "notes"].map(|f| tmp.path().join(f)).to_vec());
    p.refresh();
    let config = tmp.path().join("p/veld.toml");
    fs::remove_file(&config).unwrap();
    p.disk_changed(slice::from_ref(&config));
    p.refresh();
    assert_eq!(crate::symbols::find(&p, "").len(), 1);
    assert_eq!(
        rename_money(&p, &tmp.path().join("notes/money.veld")),
        Ok(1)
    );
}

#[test]
fn a_directory_that_is_made_after_its_config_ends_the_mistake() {
    let tmp = tempfile::tempdir().unwrap();
    with_shared_library(tmp.path(), "one");
    let config = "[service]\nname = \"new\"\ncontracts = \"api\"\n";
    write(tmp.path(), &[("new/veld.toml", config)]);
    let shared = tmp.path().join("shared/money.veld");
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let of_configs = |p: &Projects| -> Vec<String> {
        let all = problems(p).into_iter();
        all.filter(|e| e.contains("veld.toml")).collect()
    };
    assert_eq!(of_configs(&p), ["new/veld.toml: E0700"]);
    assert!(rename_money(&p, &shared).is_err());
    write(
        tmp.path(),
        &[("new/api/a.veld", "model A {\n  n: int\n}\n")],
    );
    p.disk_changed(&[tmp.path().join("new/api/a.veld")]);
    p.refresh();
    assert_eq!(of_configs(&p), [""; 0]);
    assert_eq!(rename_money(&p, &shared), Ok(3));
}
