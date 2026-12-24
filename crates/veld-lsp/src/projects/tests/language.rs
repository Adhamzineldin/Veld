//! What the editor still knows of a project whose `veld.toml` has a mistake: its names and their
//! uses. The mistake may be older than the window, so that no healthy analysis was ever made.

use super::*;

const USER: &str = "use money.{Money}\nmodel A {\n  m: Money\n}\n";

/// Where the use of `Money` in the file `user` leads, as the uses of the name everywhere.
fn uses_from(p: &Projects, user: &Path) -> Vec<String> {
    uses(&p.references(user, USE, true).unwrap_or_default())
}

#[test]
fn the_contracts_of_a_project_that_was_never_healthy_are_understood() {
    let workspace = "[workspace]\nname = \"w\"\nmembers = [\"app\"]\n";
    let app = "[service]\nname = \"app\"\n";
    let beside = "[service]\nname = \"new\"\ncontracts = \"../../notes\"\n";
    let good = beside.replace("../../", "../");
    let bad = good.replace("name", "nam");
    // The `veld.toml` of the workspace around it, its own one, and an unsaved text of its own.
    let cases: [(&str, &str, &str, Option<&str>, &str); 5] = [
        ("saved mistake", "", &bad, None, "notes"),
        ("unsaved mistake", "", &good, Some(&bad), "notes"),
        (
            "default directory",
            "",
            "[servic]\n",
            None,
            "w/new/contracts",
        ),
        ("not listed", workspace, app, None, "w/new/contracts"),
        ("not listed, beside", workspace, beside, None, "notes"),
    ];
    for (case, around, own, unsaved, contracts) in cases {
        let tmp = tempfile::tempdir().unwrap();
        // Without a workspace the project is one directory higher.
        let dir = if around.is_empty() { "w" } else { "w/new" };
        let contracts = contracts.replace("w/new", dir);
        let config = format!("{dir}/veld.toml");
        write(
            tmp.path(),
            &[
                ("w/app/veld.toml", app),
                (&config, own),
                (&format!("{contracts}/a.veld"), USER),
                (&format!("{contracts}/money.veld"), MONEY),
            ],
        );
        if !around.is_empty() {
            write(tmp.path(), &[("w/veld.toml", around)]);
        }
        let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
        if let Some(text) = unsaved {
            p.open(&tmp.path().join(&config), 1, text.to_owned());
        }
        p.refresh();
        let user = tmp.path().join(&contracts).join("a.veld");
        p.open(&user, 1, USER.to_owned());
        p.refresh();
        let last = contracts.rsplit('/').next().unwrap();
        let expected = ["a.veld:1", "a.veld:3", "money.veld:1"].map(|f| format!("{last}/{f}"));
        assert_eq!(uses_from(&p, &user), expected, "{case}");
        assert_eq!(crate::symbols::find(&p, "").len(), 2, "{case}");
    }
}

#[test]
fn the_packages_of_a_project_that_was_never_healthy_are_not_mixed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = "[workspace]\nname =\nmembers = [\"one\", \"two\"]\n";
    write(tmp.path(), &[("veld.toml", root)]);
    for name in ["one", "two"] {
        let config = format!("[service]\nname = \"{name}\"\ncontracts = \"api\"\n");
        write(
            &tmp.path().join(name),
            &[
                ("veld.toml", &config),
                ("api/a.veld", USER),
                ("api/money.veld", MONEY),
            ],
        );
    }
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    for name in ["one", "two"] {
        let user = tmp.path().join(name).join("api/a.veld");
        let found = p.references(&user, USE, true).unwrap();
        let of_it = |l: &&Location| {
            let path = path_key(&uri_to_path(&l.uri).unwrap());
            path.contains(&format!("/{name}/api/"))
        };
        assert_eq!((found.len(), found.iter().filter(of_it).count()), (3, 3));
    }
}

#[test]
fn a_mistake_takes_no_use_of_a_shared_name_away() {
    let tmp = tempfile::tempdir().unwrap();
    with_shared_library(tmp.path(), "one");
    with_shared_library(tmp.path(), "two");
    let mut p = Projects::new(["one", "two"].map(|f| tmp.path().join(f)).to_vec());
    p.refresh();
    let shared = tmp.path().join("shared/money.veld");
    let user = tmp.path().join("two/app/a.veld");
    let all = |p: &Projects| {
        let from_it = p.references(&shared, Position::new(0, 7), false).unwrap();
        let from_user = p.references(&user, USE, false).unwrap();
        (uses(&from_it), uses(&from_user))
    };
    let before = all(&p);
    assert_eq!((before.0.len(), before.1.len()), (4, 4));
    let config = tmp.path().join("two/app/veld.toml");
    p.open(&config, 1, LIBRARY.replace("name", "nam"));
    p.refresh();
    assert_eq!(all(&p), before);
}

#[test]
fn the_packages_of_a_member_without_a_mistake_are_the_ones_that_it_states() {
    let tmp = tempfile::tempdir().unwrap();
    // The name of the service that it calls is no directory, although there is one.
    let app = "[service]\nname = \"app\"\ncontracts = \".\"\nconsumes = [\"iam\"]\n";
    write(
        tmp.path(),
        &[
            (
                "w/veld.toml",
                "[workspace]\nname = \"w\"\nmembers = [\"app\", \"iam\"]\n",
            ),
            ("w/app/veld.toml", app),
            ("w/app/iam/money.veld", MONEY),
            ("w/app/u.veld", &USER.replace("use ", "use iam.")),
            ("w/iam/veld.toml", "[service]\nnam = 1\n"),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let all = ["app/u.veld:1", "app/u.veld:3", "iam/money.veld:1"];
    assert_eq!(uses_from(&p, &tmp.path().join("w/app/u.veld")), all);
}
