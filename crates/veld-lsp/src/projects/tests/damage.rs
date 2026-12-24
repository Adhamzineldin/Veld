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
