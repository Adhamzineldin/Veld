//! Renames that would break a project nobody sees, because its config has a mistake. Each test
//! says what the config is once it is mended: when the rename is offered, it is made, the config
//! is mended, and the test fails with the errors that a new window then shows.

use lsp_types::DiagnosticSeverity;

use super::*;

/// Asserts that the rename of `Money` in `file` is refused. `mend` are the good configs.
fn assert_refused(p: &Projects, root: &Path, file: &Path, mend: &[(&str, &str)]) {
    let Ok(changed) = make_rename(p, file) else {
        return;
    };
    write(root, mend);
    let mut anew = Projects::new(vec![root.to_path_buf()]);
    anew.refresh();
    let all = anew.diagnostics().into_values().flatten();
    let errors = all.filter(|d| d.severity == Some(DiagnosticSeverity::ERROR));
    let errors: Vec<_> = errors.map(|d| d.message).collect();
    panic!("offered with changes in {changed:?}, which cause {errors:#?}");
}

/// Renames `Money` at its declaration to `Cash`, in the files on the disk.
fn make_rename(p: &Projects, file: &Path) -> Result<Vec<PathBuf>, RenameError> {
    let (a, id) = p.locate(file).unwrap();
    let edit = nav::rename(a, id, 6, "Cash")?;
    let changes = edit.changes.unwrap().into_iter();
    let files = changes.map(|(uri, _)| uri_to_path(&uri).unwrap());
    let files: Vec<PathBuf> = files.collect();
    for file in &files {
        // All uses of the name in these files belong to the rename.
        let text = fs::read_to_string(file).unwrap();
        fs::write(file, text.replace("Money", "Cash")).unwrap();
    }
    Ok(files)
}

#[test]
fn two_keys_on_one_line_do_not_hide_the_contracts() {
    let tmp = tempfile::tempdir().unwrap();
    let lib =
        |space: &str| format!("[library]\nname = \"lib\"{space}contracts = \"../../one/shared\"\n");
    let root = "[workspace]\nname = \"two\"\nmembers = [\"app\", \"lib\"]\n";
    let user = "use lib:money.{Money}\nmodel B {\n  m: Money\n}\n";
    write(
        tmp.path(),
        &[
            ("one/veld.toml", LIBRARY),
            ("one/shared/money.veld", MONEY),
            ("two/veld.toml", root),
            ("two/lib/veld.toml", &lib(" ")),
            ("two/app/veld.toml", LIBRARY),
            ("two/app/b.veld", user),
            // An old copy in the default directory has what the import names.
            ("two/lib/contracts/money.veld", MONEY),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let money = tmp.path().join("one/shared/money.veld");
    let mended = lib("\n");
    assert_refused(&p, tmp.path(), &money, &[("two/lib/veld.toml", &mended)]);
}

#[test]
fn the_saved_config_counts_after_a_passing_valid_text() {
    let tmp = tempfile::tempdir().unwrap();
    with_library_inside_another(tmp.path());
    let money = tmp.path().join("one/money.veld");
    let library = tmp.path().join("two/lib/veld.toml");
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    for (version, line) in [(1, "contracts = \"\""), (2, "contracts = ")] {
        p.open(&library, version, format!("[library]\n{line}\n"));
        p.refresh();
    }
    // The edit is undone: the saved file was fine all the time.
    assert_refused(&p, tmp.path(), &money, &[]);
}

#[test]
fn a_mistyped_key_does_not_hide_the_directory_of_the_config() {
    let user = "use common:money.{Money}\nmodel A {\n  m: Money\n}\n";
    let inner = |key: &str| {
        let head = "[workspace]\nname = \"w\"\nmembers = [\"app\"]\n[library]\nname = \"common\"\n";
        format!("{head}{key} = \".\"\n")
    };
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        &[
            (
                "veld.toml",
                "[service]\nname = \"outer\"\ncontracts = \"lib\"\n",
            ),
            ("lib/veld.toml", &inner("contacts")),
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
    let money = tmp.path().join("lib/money.veld");
    assert_refused(
        &p,
        tmp.path(),
        &money,
        &[("lib/veld.toml", &inner("contracts"))],
    );
}

#[test]
fn a_member_that_leaves_the_list_still_imports_from_the_others() {
    let tmp = tempfile::tempdir().unwrap();
    let root = "[workspace]\nname = \"w\"\nmembers = [\"app\", \"tools\"]\n";
    let user = "use app:money.{Money}\nmodel T {\n  m: Money\n}\n";
    write(
        tmp.path(),
        &[
            ("w/veld.toml", root),
            ("w/app/veld.toml", "[library]\nname = \"app\"\n"),
            ("w/app/contracts/money.veld", MONEY),
            ("w/tools/veld.toml", "[service]\nname = \"tools\"\n"),
            ("w/tools/contracts/t.veld", user),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let money = tmp.path().join("w/app/contracts/money.veld");
    assert_eq!(rename_money(&p, &money), Ok(3));
    // The saved file still lists it.
    let typed = root.replace(", \"tools\"", "");
    p.open(&tmp.path().join("w/veld.toml"), 1, typed);
    p.refresh();
    assert_refused(&p, tmp.path(), &money, &[]);
}

#[test]
fn a_broken_project_that_reads_a_wider_directory_is_seen_by_its_loose_contracts() {
    let tmp = tempfile::tempdir().unwrap();
    let order = "use common.money.{Money}\nmodel O {\n  m: Money\n}\n";
    write(
        tmp.path(),
        &[
            ("shared/common/veld.toml", LIBRARY),
            ("shared/common/money.veld", MONEY),
            ("shared/orders/o.veld", order),
            ("tools/veld.toml", "[service]\nname = \"t\"\ncontracts =\n"),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let money = tmp.path().join("shared/common/money.veld");
    let mended = "[service]\nname = \"t\"\ncontracts = \"../shared\"\n";
    assert_refused(&p, tmp.path(), &money, &[("tools/veld.toml", mended)]);
}

#[test]
fn a_project_with_more_contracts_than_are_read_may_need_any_other() {
    let many = |i: usize| format!("app/f/f{i}.veld");
    let few = (0..3).map(many).collect::<Vec<_>>();
    for (user, others, is_offered) in [
        ("app/z/b.veld", (0..500).map(many).collect(), false),
        ("app/1/2/3/4/5/6/b.veld", few.clone(), false),
        // These are read, and need nothing of the other project.
        ("app/1/b.veld", few, true),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        with_library_inside_another(tmp.path());
        let two = tmp.path().join("two");
        fs::remove_file(two.join("app/b.veld")).unwrap();
        let text = if is_offered {
            "model B {\n  n: int\n}\n"
        } else {
            "use lib:money.{Money}\nmodel B {\n  m: Money\n}\n"
        };
        write(&two, &[(user, text)]);
        for (i, file) in others.iter().enumerate() {
            write(&two, &[(file, &format!("model F{i} {{\n  n: int\n}}\n"))]);
        }
        let good = fs::read_to_string(two.join("lib/veld.toml")).unwrap();
        write(&two, &[("lib/veld.toml", "[library]\nname =\n")]);
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        p.refresh();
        let money = tmp.path().join("one/money.veld");
        if is_offered {
            assert_eq!(rename_money(&p, &money), Ok(1), "{user}");
        } else {
            assert_refused(&p, tmp.path(), &money, &[("two/lib/veld.toml", &good)]);
        }
    }
}

#[test]
fn the_members_of_a_workspace_with_a_mistyped_header_still_belong_to_it() {
    let tmp = tempfile::tempdir().unwrap();
    with_library_inside_another(tmp.path());
    let two = tmp.path().join("two");
    let good = fs::read_to_string(two.join("veld.toml")).unwrap();
    let good = good.replace("[\"app\", \"lib\"]", "[\"*\"]");
    let library = fs::read_to_string(two.join("lib/veld.toml")).unwrap();
    // Each member is a project of its own now, and the one with the library names a directory
    // that does not exist.
    let header = good.replace("workspace", "worksace");
    let directory = library.replace("one", "oen");
    write(
        &two,
        &[("veld.toml", &header), ("lib/veld.toml", &directory)],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let money = tmp.path().join("one/money.veld");
    let mend = [
        ("two/veld.toml", good.as_str()),
        ("two/lib/veld.toml", library.as_str()),
    ];
    assert_refused(&p, tmp.path(), &money, &mend);
}
