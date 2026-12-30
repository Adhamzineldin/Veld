use super::*;

fn u_errors(root: &Path) -> Vec<String> {
    let mut anew = Projects::new(vec![root.to_path_buf()]);
    anew.refresh();
    let all = anew.diagnostics().into_iter();
    let errors = all.flat_map(|(uri, found)| {
        let found = found.into_iter();
        let found = found.filter(|d| d.severity == Some(lsp_types::DiagnosticSeverity::ERROR));
        let file = uri.as_str().rsplit('/').next().unwrap().to_owned();
        found.map(move |d| format!("{file}: {}", d.message.replace('\n', " | ")))
    });
    errors.collect()
}

fn u_window(files: &[(&str, &str)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), files);
    assert_eq!(
        u_errors(tmp.path()),
        [""; 0],
        "the healthy window has errors"
    );
    tmp
}

fn u_open(root: &Path, folders: &[&str]) -> Projects {
    let mut p = Projects::new(folders.iter().map(|f| root.join(f)).collect());
    p.refresh();
    p
}

/// Renames in the window `p`, writes the edits and mends the configs. The errors of a new window on
/// all of `root`, or why it was refused.
fn u_rename(
    p: &Projects,
    root: &Path,
    (file, before): (&str, &str),
    new: &str,
    mend: &[(&str, &str)],
) -> Result<Vec<String>, RenameError> {
    let (a, id) = p.locate(&root.join(file)).expect("the file is known");
    let text = a.index.sources.text(id).unwrap();
    let at = text.find(before).expect("the place is there") + before.len();
    let edit = nav::rename(a, id, u32::try_from(at).unwrap(), new)?;
    for (uri, edits) in edit.changes.unwrap() {
        let path = uri_to_path(&uri).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, sweep::apply(&text, edits)).unwrap();
    }
    write(root, mend);
    Ok(u_errors(root))
}

const U_SERVICE: &str = "[service]\nname = \"common\"\ncontracts = \".\"\n";
const U_TOOLS: &str = "[service]\nname = \"t\"\ncontracts = \"../shared\"\n";
const U_TOOLS_LOST: &str = "[service]\nname = \"t\"\ncontracts =\n";
const U_PRICE: &str = "model Price {\n  n: int\n}\n";

/// The other contracts of the lost directory are in a healthy project of their own.
#[test]
fn u1_a_new_name_that_a_healthy_neighbour_in_the_lost_directory_has() {
    let tmp = u_window(&[
        ("shared/common/veld.toml", U_SERVICE),
        ("shared/common/money.veld", MONEY),
        (
            "shared/orders/veld.toml",
            &U_SERVICE.replace("common", "orders"),
        ),
        ("shared/orders/price.veld", U_PRICE),
        ("tools/veld.toml", U_TOOLS),
    ]);
    let root = tmp.path();
    write(root, &[("tools/veld.toml", U_TOOLS_LOST)]);
    let p = u_open(root, &[""]);
    let mend = [("tools/veld.toml", U_TOOLS)];
    let target = ("shared/common/money.veld", "model ");
    let (analysis, file) = p.locate(&root.join(target.0)).unwrap();
    assert!(nav::prepare_rename(analysis, file, 6).is_ok());
    assert!(matches!(
        u_rename(&p, root, target, "Price", &mend),
        Err(RenameError::Unchecked(_))
    ));
    assert!(
        u_rename(&p, root, target, "Dollars", &mend)
            .unwrap()
            .is_empty()
    );
}

/// The first of two projects that may have a text asks for nothing, so the second is not asked.
#[test]
fn u2_a_text_of_a_member_that_is_not_listed_is_also_one_of_the_broken_project() {
    let around = "[workspace]\nname = \"w\"\nmembers = [\"common\"]\n";
    let listed = around.replace("[\"common\"]", "[\"common\", \"orders\"]");
    let tmp = u_window(&[
        ("shared/veld.toml", &listed),
        ("shared/common/veld.toml", U_SERVICE),
        ("shared/common/money.veld", MONEY),
        (
            "shared/orders/veld.toml",
            &U_SERVICE.replace("common", "orders"),
        ),
        ("shared/orders/price.veld", U_PRICE),
        ("tools/veld.toml", U_TOOLS),
    ]);
    let root = tmp.path();
    // `orders` is new and not in `members` yet.
    write(
        root,
        &[
            ("tools/veld.toml", U_TOOLS_LOST),
            ("shared/veld.toml", around),
        ],
    );
    let p = u_open(root, &[""]);
    let mend = [("tools/veld.toml", U_TOOLS), ("shared/veld.toml", &listed)];
    let target = ("shared/common/money.veld", "model ");
    let (analysis, file) = p.locate(&root.join(target.0)).unwrap();
    assert!(nav::prepare_rename(analysis, file, 6).is_ok());
    assert!(matches!(
        u_rename(&p, root, target, "Price", &mend),
        Err(RenameError::Unchecked(_))
    ));
    assert!(
        u_rename(&p, root, target, "Dollars", &mend)
            .unwrap()
            .is_empty()
    );
}

/// A module of the project is called `build`, as in a product about builds.
#[test]
fn u3_a_contract_in_a_directory_called_build_beside_a_lost_config() {
    for dir in ["build", "target", "dist", "node_modules"] {
        let jobs = "use lib:money.{Money}\nmodel Job {\n  m: Money\n}\n";
        let app = "[service]\nname = \"app\"\ncontracts = \"api\"\n";
        let lib = "[library]\nname = \"lib\"\ncontracts = \"../../one\"\n";
        let tmp = u_window(&[
            ("one/veld.toml", LIBRARY),
            ("one/money.veld", MONEY),
            (
                "two/veld.toml",
                "[workspace]\nname = \"w\"\nmembers = [\"app\", \"lib\"]\n",
            ),
            ("two/app/veld.toml", app),
            (&format!("two/app/api/{dir}/jobs.veld"), jobs),
            ("two/lib/veld.toml", lib),
        ]);
        let root = tmp.path();
        write(
            root,
            &[
                ("two/app/veld.toml", "[service]\nname =\n"),
                ("two/lib/veld.toml", "[library]\nname =\n"),
            ],
        );
        let p = u_open(root, &[""]);
        let mend = [("two/app/veld.toml", app), ("two/lib/veld.toml", lib)];
        let path = "one/money.veld";
        let (analysis, file) = p.locate(&root.join(path)).unwrap();
        assert!(nav::prepare_rename(analysis, file, 6).is_err(), "{dir}");
        assert!(
            matches!(
                u_rename(&p, root, (path, "model "), "Renamed", &mend),
                Err(RenameError::Unchecked(_))
            ),
            "{dir}"
        );
    }
}

/// The same in one service: its lost directory has a module `build`.
#[test]
fn u3b_a_module_called_build_in_the_lost_directory() {
    for dir in ["build", "target", "dist", "node_modules"] {
        let jobs = "use common.money.{Money}\nmodel Job {\n  m: Money\n}\n";
        let tmp = u_window(&[
            ("shared/common/veld.toml", U_SERVICE),
            ("shared/common/money.veld", MONEY),
            (&format!("shared/{dir}/jobs.veld"), jobs),
            ("tools/veld.toml", U_TOOLS),
        ]);
        let root = tmp.path();
        write(root, &[("tools/veld.toml", U_TOOLS_LOST)]);
        let p = u_open(root, &[""]);
        let mend = [("tools/veld.toml", U_TOOLS)];
        let path = "shared/common/money.veld";
        let (analysis, file) = p.locate(&root.join(path)).unwrap();
        assert!(nav::prepare_rename(analysis, file, 6).is_err(), "{dir}");
        assert!(
            matches!(
                u_rename(&p, root, (path, "model "), "Renamed", &mend),
                Err(RenameError::Unchecked(_))
            ),
            "{dir}"
        );
    }
}

/// The declarations of a project and its translations can live in separate directories.
#[test]
fn u4_custom_catalog_bindings_survive_broken_project_config() {
    let order = "model Order {\n  n: int\n  rule some: n > 0 message \"none\"\n}\n";
    let tools = "[service]\nname = \"t\"\ncontracts = \"../shared\"\nmessages = \"i18n\"\n";
    for catalog in [
        r#""t/Order.some" = "Unrelated""#,
        r#""t/\u004Frder.some" = "Unrelated""#,
    ] {
        let tmp = u_window(&[
            ("shared/common/veld.toml", U_SERVICE),
            ("shared/common/order.veld", order),
            (
                "shared/common/unrelated.veld",
                "model Unrelated {\n  n: int\n}\n",
            ),
            ("tools/veld.toml", tools),
            ("tools/i18n/ar.toml", catalog),
        ]);
        let root = tmp.path();
        write(root, &[("tools/veld.toml", "[service]\nname = \"t\"\n[")]);
        let p = u_open(root, &[""]);
        let mend = [("tools/veld.toml", tools)];
        let target = "shared/common/order.veld";
        let (analysis, file) = p.locate(&root.join(target)).unwrap();
        assert!(matches!(
            nav::prepare_rename(analysis, file, 6),
            Err(RenameError::Unchecked(_))
        ));
        assert!(matches!(
            u_rename(&p, root, (target, "model "), "Renamed", &mend),
            Err(RenameError::Unchecked(_))
        ));
        assert!(
            u_rename(
                &p,
                root,
                ("shared/common/unrelated.veld", "model "),
                "Plain",
                &mend
            )
            .unwrap()
            .is_empty()
        );
    }
}

/// Only one member and the shared contracts are open. The member with the mistake is outside.
#[test]
fn u5_the_lost_config_is_a_member_outside_of_the_folders() {
    let lib = "[library]\nname = \"lib\"\ncontracts = \"../../shared\"\n";
    let order = "use common.money.{Money}\nmodel O {\n  m: Money\n}\n";
    let tmp = u_window(&[
        ("shared/common/veld.toml", U_SERVICE),
        ("shared/common/money.veld", MONEY),
        ("shared/orders/o.veld", order),
        (
            "two/veld.toml",
            "[workspace]\nname = \"w\"\nmembers = [\"app\", \"lib\"]\n",
        ),
        ("two/app/veld.toml", LIBRARY),
        (
            "two/app/a.veld",
            "use lib:orders.o.{O}\nmodel A {\n  o: O\n}\n",
        ),
        ("two/lib/veld.toml", lib),
    ]);
    let root = tmp.path();
    write(root, &[("two/lib/veld.toml", "[library]\nname =\n")]);
    let mend = [("two/lib/veld.toml", lib)];
    let at = ("shared/common/money.veld", "model ");
    // With the whole of `two` open it is refused.
    let all = u_open(root, &["two", "shared"]);
    assert!(u_rename(&all, root, at, "Renamed", &mend).is_err());
    let p = u_open(root, &["two/app", "shared"]);
    assert!(
        problems(&p).iter().any(|e| e.contains("veld.toml")),
        "{:?}",
        problems(&p)
    );
    let (analysis, file) = p.locate(&root.join(at.0)).unwrap();
    assert!(matches!(
        nav::prepare_rename(analysis, file, 6),
        Err(RenameError::Unchecked(_))
    ));
    assert!(matches!(
        u_rename(&p, root, at, "Renamed", &mend),
        Err(RenameError::Unchecked(_))
    ));

    write(root, &mend);
    let repaired = u_open(root, &["two/app", "shared"]);
    let uses = repaired
        .references(&root.join(at.0), Position::new(0, 6), true)
        .unwrap();
    assert_eq!(uses.len(), 3);
}
