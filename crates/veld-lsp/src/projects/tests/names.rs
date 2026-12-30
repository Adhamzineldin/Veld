//! The ways in which a contract uses a name of another one while nobody knows that both are in one
//! project: the `veld.toml` of that project has a mistake since before the window was opened.

use super::sweep::{Changes, apply, errors_after};
use super::*;

const SERVICE: &str = "[service]\nname = \"common\"\ncontracts = \".\"\n";
/// Reads all of `shared`, of which `shared/common` is a service of its own.
const TOOLS: &str = "[service]\nname = \"t\"\ncontracts = \"../shared\"\n";
const TOOLS_LOST: (&str, &str) = ("tools/veld.toml", "[service]\nname = \"t\"\ncontracts =\n");
const ORDER: &str = "use common.money.{Money}\nmodel O {\n  m: Money\n}\n";
const SHOP: &str = "@auth(none)\nservice Shop at \"/s\" {\n  post \"/{id}\" mk(id: uuid)\n}\n";
const WORKSPACE: &str = "[workspace]\nname = \"w\"\nmembers = [\"app\", \"lib\"]\n";
const IMPORT: &str = "use lib:money.{Money}\nmodel B {\n  m: Money\n}\n";
/// The library of the workspace `two` is the project `one`.
const LIB: &str = "[library]\nname = \"lib\"\ncontracts = \"../../one\"\n";
const LIB_LOST: (&str, &str) = ("two/lib/veld.toml", "[library]\nname =\n");

struct Case<'a> {
    about: &'a str,
    /// The window without a mistake.
    files: Vec<(&'a str, &'a str)>,
    mistakes: Vec<(&'a str, &'a str)>,
    /// The file with the declaration, and what stands before its name.
    at: (&'a str, &'a str),
}

fn window(folder: PathBuf) -> Projects {
    let mut p = Projects::new(vec![folder]);
    p.refresh();
    p
}

/// The rename of the name behind the text `before` in `file` to `Renamed`.
fn rename(p: &Projects, root: &Path, (file, before): (&str, &str)) -> Result<Changes, RenameError> {
    let (a, id) = p.locate(&root.join(file)).unwrap();
    let text = a.index.sources.text(id).unwrap();
    let at = text.find(before).unwrap() + before.len();
    let edit = nav::rename(a, id, u32::try_from(at).unwrap(), "Renamed")?;
    let changes = edit.changes.unwrap().into_iter().map(|(uri, edits)| {
        let path = uri_to_path(&uri).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        (path, apply(&text, edits))
    });
    Ok(changes.collect())
}

fn is_unchecked<T>(renamed: &Result<T, RenameError>) -> bool {
    matches!(renamed, Err(RenameError::Unchecked(why)) if why.contains("the mistake shown in"))
}

fn cases() -> Vec<Case<'static>> {
    let wide = |about, files: &[(&'static str, &'static str)], at| Case {
        about,
        files: [
            ("shared/common/veld.toml", SERVICE),
            ("tools/veld.toml", TOOLS),
        ]
        .iter()
        .chain(files)
        .copied()
        .collect(),
        mistakes: vec![TOOLS_LOST],
        at,
    };
    let inside = |about, user, config, at| Case {
        about,
        files: vec![
            ("one/veld.toml", LIBRARY),
            ("one/money.veld", MONEY),
            ("two/veld.toml", WORKSPACE),
            ("two/lib/veld.toml", LIB),
            ("two/app/veld.toml", config),
            (user, IMPORT),
        ],
        mistakes: vec![LIB_LOST],
        at,
    };
    let money = ("shared/common/money.veld", "model ");
    let import = [
        ("shared/common/money.veld", MONEY),
        ("shared/orders/o.veld", ORDER),
    ];
    vec![
        wide("an import", &import, money),
        wide(
            "an import, in a folder with a healthy project around everything",
            &[
                import[0],
                import[1],
                (
                    "veld.toml",
                    "[workspace]\nname = \"w\"\nmembers = [\"shared/common\"]\nexclude = [\"tools\"]\n",
                ),
            ],
            money,
        ),
        wide(
            "the endpoint of an example",
            &[
                ("shared/common/shop.veld", SHOP),
                (
                    "shared/orders/e.veld",
                    "example \"works\" {\n  mk(id: \"5d2b3a0e-1c11-4a52-8d0f-0a4f1b7c9e21\") -> ok\n}\n",
                ),
            ],
            ("shared/common/shop.veld", "post \"/{id}\" "),
        ),
        wide(
            "a field of the principal",
            &[
                (
                    "shared/common/user.veld",
                    "model User {\n  id: uuid\n  role: string\n}\nprincipal User\n",
                ),
                (
                    "shared/orders/s.veld",
                    "@auth(bearer)\nservice Shop at \"/s\" {\n  post \"/{id}\" mk(id: uuid) {\n    require user.role == \"x\"\n  }\n}\n",
                ),
            ],
            ("shared/common/user.veld", "uuid\n  "),
        ),
        wide(
            "the key of a translation",
            &[
                (
                    "shared/common/order.veld",
                    "model Order {\n  n: int\n  rule some: n > 0 message \"none\"\n}\n",
                ),
                ("tools/messages/ar.toml", "\"t/Order.some\" = \"x\"\n"),
            ],
            ("shared/common/order.veld", "model "),
        ),
        inside(
            "an import from a package",
            "two/app/b.veld",
            LIBRARY,
            ("one/money.veld", "model "),
        ),
        inside(
            "an import far below",
            "two/app/a/b/c/d/e/f/g/h/i/b.veld",
            LIBRARY,
            ("one/money.veld", "model "),
        ),
        inside(
            "an import where no loose files are looked for",
            "two/app/build/b.veld",
            LIBRARY,
            ("one/money.veld", "model "),
        ),
        Case {
            about: "a field of what the step of a saga answers",
            files: vec![
                ("one/veld.toml", LIBRARY),
                (
                    "one/holds.veld",
                    "model Hold {\n  id: uuid\n  ref: uuid\n}\n",
                ),
                (
                    "one/iam.veld",
                    "use holds.{Hold}\n@auth(none)\nservice Iam at \"/iam\" {\n  @idempotent\n  post \"/{id}\" mk(id: uuid) -> Hold\n}\n",
                ),
                ("two/veld.toml", WORKSPACE),
                (
                    "two/lib/veld.toml",
                    "[service]\nname = \"iam\"\ncontracts = \"../../one\"\n",
                ),
                (
                    "two/app/veld.toml",
                    "[service]\nname = \"app\"\ncontracts = \".\"\nconsumes = [\"iam\"]\n",
                ),
                (
                    "two/app/b.veld",
                    "@auth(none)\nservice App at \"/app\" {\n  @idempotent\n  saga post \"/{id}\" s(id: uuid) {\n    step x = Iam.mk(id: id)\n    step y = Pay.take(id: x.ref)\n    timeout minutes(1)\n  }\n}\n@auth(none)\nservice Pay at \"/pay\" {\n  @idempotent\n  post \"/{id}\" take(id: uuid)\n}\n",
                ),
            ],
            mistakes: vec![(
                "two/lib/veld.toml",
                "[service]\nname = \"iam\"\ncontracts =\n",
            )],
            at: ("one/holds.veld", "uuid\n  "),
        },
        Case {
            about: "a contract of two projects that each have their own library",
            files: vec![
                ("one/veld.toml", WORKSPACE),
                ("one/app/veld.toml", LIBRARY),
                ("one/app/b.veld", IMPORT),
                ("one/lib/veld.toml", "[library]\ncontracts = \".\"\n"),
                ("one/lib/money.veld", MONEY),
                ("two/veld.toml", WORKSPACE),
                (
                    "two/app/veld.toml",
                    "[service]\nname = \"app\"\ncontracts = \"../../one/app\"\n",
                ),
                ("two/lib/veld.toml", "[library]\ncontracts = \".\"\n"),
                ("two/lib/money.veld", MONEY),
            ],
            mistakes: vec![(
                "two/app/veld.toml",
                "[service]\nname = \"app\"\ncontracts =\n",
            )],
            at: ("one/lib/money.veld", "model "),
        },
        Case {
            about: "two lost directories, one of them with contracts that nobody else reads",
            files: vec![
                ("one/veld.toml", LIBRARY),
                ("one/money.veld", MONEY),
                ("two/veld.toml", WORKSPACE),
                ("two/lib/veld.toml", LIB),
                (
                    "two/app/veld.toml",
                    "[service]\nname = \"app\"\ncontracts = \"../../api\"\n",
                ),
                ("api/b.veld", IMPORT),
            ],
            mistakes: vec![LIB_LOST, ("two/app/veld.toml", "[service]\nname =\n")],
            at: ("one/money.veld", "model "),
        },
        Case {
            about: "two mistakes, one of them the name of the directory",
            files: vec![
                ("shared/common/veld.toml", SERVICE),
                ("shared/common/money.veld", MONEY),
                ("shared/orders/o.veld", ORDER),
                (
                    "w/veld.toml",
                    "[workspace]\nname = \"w\"\nmembers = [\"tools\"]\n",
                ),
                (
                    "w/tools/veld.toml",
                    "[service]\nname = \"t\"\ncontracts = \"../../shared\"\n",
                ),
            ],
            mistakes: vec![
                ("w/veld.toml", "[workspace]\nname = \"w\"\nmembers = []\n"),
                (
                    "w/tools/veld.toml",
                    "[service]\nname = \"t\"\ncontracts = \"../../shraed\"\n",
                ),
            ],
            at: money,
        },
    ]
}

#[test]
fn a_name_that_a_broken_project_may_use_is_not_renamed() {
    for case in cases() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(root, &case.files);
        let healthy = problems(&window(root.to_owned()));
        let is_error = |e: &String| e.contains(": E");
        assert!(!healthy.iter().any(is_error), "{}: {healthy:?}", case.about);
        // The project alone does not know of the other one, and the rename does harm.
        let alone = window(root.join(case.at.0).parent().unwrap().to_owned());
        let changes = rename(&alone, root, case.at).unwrap();
        let errors = errors_after(root, &changes);
        let mut lost = healthy.clone();
        if errors.is_empty() {
            for (file, text) in &changes {
                fs::write(file, text).unwrap();
            }
            lost = problems(&window(root.to_owned()));
            write(root, &case.files);
        }
        assert!(!errors.is_empty() || lost != healthy, "{}", case.about);

        write(root, &case.mistakes);
        let renamed = rename(&window(root.to_owned()), root, case.at);
        assert!(is_unchecked(&renamed), "{}: {renamed:?}", case.about);
    }
}

#[test]
fn a_new_name_that_a_broken_project_may_use_is_not_given() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        &[
            ("shared/common/veld.toml", SERVICE),
            ("shared/common/shop.veld", SHOP),
            ("shared/orders/o.veld", "model Renamed {\n  n: int\n}\n"),
            TOOLS_LOST,
        ],
    );
    let at = ("shared/common/shop.veld", "service ");
    assert!(is_unchecked(&rename(&window(root.to_owned()), root, at)));
    fs::remove_file(root.join("shared/orders/o.veld")).unwrap();
    assert!(rename(&window(root.to_owned()), root, at).is_ok());
}

/// Whether the rename of `Money` in `one` is offered in a window with these files, which are not
/// its own.
fn is_offered(files: &[(&str, &str)]) -> bool {
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        &[("one/veld.toml", LIBRARY), ("one/money.veld", MONEY)],
    );
    write(tmp.path(), files);
    let renamed = rename(
        &window(tmp.path().to_owned()),
        tmp.path(),
        ("one/money.veld", "model "),
    );
    assert!(renamed.is_ok() || is_unchecked(&renamed), "{renamed:?}");
    renamed.is_ok()
}

#[test]
fn a_name_that_no_broken_project_can_use_is_renamed() {
    let bad = ("tests/bad/veld.toml", "[service]\nname =\n");
    let import = "use money.{Money}\nmodel A {\n  m: Money\n}\n";
    for (about, files) in [
        (
            "the project uses other names",
            vec![("tests/bad/a.veld", "model Moneys {\n  money: int\n}\n")],
        ),
        (
            "a directory around both would be around the config",
            vec![("archive/a.veld", import)],
        ),
        (
            "another project has it",
            vec![
                ("tests/good/veld.toml", LIBRARY),
                ("tests/good/money.veld", MONEY),
                ("tests/good/a.veld", import),
            ],
        ),
        (
            "it is imported from another module",
            vec![(
                "tests/bad/a.veld",
                "use cash.{Money}\nmodel A {\n  m: Money\n}\n",
            )],
        ),
    ] {
        let files: Vec<_> = files.into_iter().chain([bad]).collect();
        assert!(is_offered(&files), "{about}");
    }
    assert!(!is_offered(&[bad, ("tests/bad/a.veld", import)]));
    // A member that its workspace does not list says what it reads. It asks when it needs more.
    let workspace = (
        "w/veld.toml",
        "[workspace]\nname = \"w\"\nmembers = [\"app\"]\n",
    );
    let app = ("w/app/veld.toml", LIBRARY);
    let new = ("w/new/veld.toml", LIBRARY);
    let user = ("w/new/a.veld", import);
    assert!(is_offered(&[
        workspace,
        app,
        new,
        user,
        ("w/new/money.veld", MONEY)
    ]));
    assert!(!is_offered(&[workspace, app, new, user]));
}

#[test]
fn an_open_contract_uses_the_names_in_its_unsaved_text() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let saved = "model B {\n  n: int\n}\n";
    write(
        root,
        &[
            ("one/veld.toml", LIBRARY),
            ("one/money.veld", MONEY),
            ("two/veld.toml", &WORKSPACE.replace("workspace", "worksace")),
            LIB_LOST,
            ("two/app/veld.toml", "[service]\ncontracts = \"../api\"\n"),
            ("two/api/b.veld", saved),
        ],
    );
    let user = root.join("two/api/b.veld");
    let at = ("one/money.veld", "model ");
    let mut p = window(root.to_owned());
    assert!(rename(&p, root, at).is_ok());
    p.open(&user, 1, IMPORT.into());
    p.refresh();
    assert!(is_unchecked(&rename(&p, root, at)));
    // And the other way round.
    write(root, &[("two/api/b.veld", IMPORT)]);
    p.disk_changed(slice::from_ref(&user));
    p.open(&user, 2, saved.into());
    p.refresh();
    assert!(rename(&p, root, at).is_ok());
    p.close(&user);
    p.refresh();
    assert!(is_unchecked(&rename(&p, root, at)));
}

#[test]
fn a_contract_that_is_not_utf_8_uses_names_as_well() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        &[
            ("one/veld.toml", LIBRARY),
            ("one/money.veld", MONEY),
            ("two/veld.toml", WORKSPACE),
            ("two/app/veld.toml", LIBRARY),
            LIB_LOST,
        ],
    );
    let text = [b"// caf\xe9\n", IMPORT.as_bytes()].concat();
    fs::write(root.join("two/app/b.veld"), text).unwrap();
    let p = window(root.to_owned());
    assert!(is_unchecked(&rename(
        &p,
        root,
        ("one/money.veld", "model ")
    )));
}

/// Two members of `two` lost their contracts, and each has them inside another project. Neither
/// `one` nor `three` tells that a contract of `three` uses one of `one`.
#[test]
fn the_snapshot_tells_the_names_when_two_directories_are_lost() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let app = "[service]\nname = \"app\"\ncontracts = \"../../three/app\"\n";
    let configs = [("two/lib/veld.toml", LIB), ("two/app/veld.toml", app)];
    write(
        root,
        &[
            ("one/veld.toml", LIBRARY),
            ("one/money.veld", MONEY),
            ("two/veld.toml", WORKSPACE),
            ("three/veld.toml", WORKSPACE),
            ("three/app/veld.toml", LIBRARY),
            ("three/app/b.veld", IMPORT),
            ("three/lib/veld.toml", "[library]\ncontracts = \".\"\n"),
            ("three/lib/money.veld", MONEY),
        ],
    );
    write(root, &configs);
    let p = window(root.join("two"));
    assert_eq!(problems(&p).iter().filter(|e| e.contains(": E")).count(), 0);
    let ir = p.projects[0]
        .analysis
        .as_ref()
        .and_then(|a| a.index.ir.as_ref());
    let snapshot = serde_json::to_string(ir.unwrap()).unwrap();
    let at = ("one/money.veld", "model ");
    let harm = rename(&window(root.join("one")), root, at).unwrap();
    assert!(!errors_after(root, &harm).is_empty());

    write(root, &[("two/veld.lock.ir.json", &snapshot)]);
    write(
        root,
        &[LIB_LOST, ("two/app/veld.toml", "[service]\nname =\n")],
    );
    assert!(is_unchecked(&rename(&window(root.to_owned()), root, at)));
    // With one of them it is known what is in the other package, and that nothing there uses it.
    write(
        root,
        &[("three/app/b.veld", "model B {\n  n: int\n}\n"), configs[1]],
    );
    assert!(rename(&window(root.to_owned()), root, at).is_ok());
}

#[test]
fn a_new_directory_with_a_mistake_in_its_name_is_not_what_the_project_read_before() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        &[
            ("shared/common/veld.toml", SERVICE),
            ("shared/common/money.veld", MONEY),
            ("shared/orders/o.veld", ORDER),
            // It has no contracts yet.
            ("tools/veld.toml", "[service]\nname = \"t\"\n"),
        ],
    );
    let at = ("shared/common/money.veld", "model ");
    let mut p = window(root.to_owned());
    assert!(rename(&p, root, at).is_ok());
    let config = root.join("tools/veld.toml");
    for (version, dir) in (1..).zip(["../shraed\"", "../shraed"]) {
        p.open(&config, version, TOOLS.replace("../shared\"", dir));
        p.refresh();
        assert!(is_unchecked(&rename(&p, root, at)), "{dir}");
    }
}
