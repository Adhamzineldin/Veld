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
fn a_mistake_in_a_workspace_takes_no_name_from_a_project_that_it_excludes() {
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        &[
            ("w/veld.toml", TOOLS_ROOT),
            ("w/app/veld.toml", LIBRARY),
            ("w/tools/veld.toml", LIBRARY),
            ("w/tools/money.veld", MONEY),
            ("w/tools/u.veld", USER),
        ],
    );
    let user = tmp.path().join("w/tools/u.veld");
    let config = tmp.path().join("w/veld.toml");
    let mistake = TOOLS_ROOT.replace("name", "nam");
    let all = ["tools/money.veld:1", "tools/u.veld:1", "tools/u.veld:3"];
    let mut healthy = Projects::new(vec![tmp.path().to_path_buf()]);
    healthy.refresh();
    let unread = Projects::new(vec![tmp.path().to_path_buf()]);
    for (about, mut p) in [("healthy before", healthy), ("never healthy", unread)] {
        p.open(&config, 1, mistake.clone());
        p.refresh();
        assert_eq!(uses_from(&p, &user), all, "{about}");
    }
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

#[test]
fn a_directory_that_is_not_there_takes_no_name_away() {
    let good = "[service]\nname = \"two\"\ncontracts = \"../notes\"\n";
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        &[
            ("two/veld.toml", good),
            ("notes/money.veld", MONEY),
            ("notes/u.veld", USER),
        ],
    );
    let user = tmp.path().join("notes/u.veld");
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let all = uses_from(&p, &user);
    assert_eq!(all.len(), 3);
    for (version, dir) in (1..).zip(["../note\"", "../note", "../notes"]) {
        let text = good.replace("../notes\"", dir);
        p.open(&tmp.path().join("two/veld.toml"), version, text);
        p.refresh();
        assert_eq!(uses_from(&p, &user), all, "{dir}");
        assert_eq!(problems(&p).len(), 1, "{dir}: {:?}", problems(&p));
    }
}

#[test]
fn a_member_that_is_not_listed_reads_what_it_shares() {
    let tmp = tempfile::tempdir().unwrap();
    with_a_wider_reader(
        tmp.path(),
        &TOOLS_ROOT.replace("exclude = [\"tools\"]\n", ""),
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    assert!(problems(&p).contains(&"tools/veld.toml: E0710".into()));
    let order = tmp.path().join("shared/orders/o.veld");
    let found = uses_from(&p, &order);
    for place in ["common/money.veld:1", "orders/o.veld:1", "orders/o.veld:3"] {
        assert!(found.contains(&place.to_owned()), "{place} in {found:?}");
    }
}

#[test]
fn a_mistake_does_not_bring_contracts_that_the_project_never_read() {
    let good = "[service]\nname = \"two\"\ncontracts = \"api\"\n";
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        &[
            ("two/veld.toml", good),
            ("two/api/money.veld", MONEY),
            ("two/old/money.veld", MONEY),
        ],
    );
    let mut p = Projects::new(vec![tmp.path().to_path_buf()]);
    p.refresh();
    let known = |p: &Projects| crate::symbols::find(p, "").len();
    assert_eq!(known(&p), 1);
    p.open(
        &tmp.path().join("two/veld.toml"),
        1,
        good.replace("name", "nam"),
    );
    p.refresh();
    assert_eq!(known(&p), 1);
}

/// A window is opened on a workspace with one member whose contracts are not made yet.
#[test]
fn missing_contracts_preserve_navigation_in_other_workspace_members() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        &[
            (
                "w/veld.toml",
                "[workspace]\nname = \"w\"\nmembers = [\"app\", \"lib\", \"new\"]\n",
            ),
            ("w/app/veld.toml", LIBRARY),
            (
                "w/app/a.veld",
                "use lib:money.{Money}\nmodel A {\n  m: Money\n}\n",
            ),
            ("w/lib/veld.toml", "[library]\ncontracts = \".\"\n"),
            ("w/lib/money.veld", MONEY),
            (
                "w/new/veld.toml",
                "[service]\nname = \"new\"\ncontracts = \"api\"\n",
            ),
        ],
    );
    let mut p = Projects::new(vec![root.join("w")]);
    p.refresh();
    let user = root.join("w/app/a.veld");
    let check_references = |p: &Projects| {
        let found = uses(&p.references(&user, USE, true).unwrap_or_default());
        assert_eq!(found, ["app/a.veld:1", "app/a.veld:3", "lib/money.veld:1"]);
    };
    assert!(problems(&p).contains(&"w/veld.toml: E0700".to_owned()));
    check_references(&p);

    let contract = root.join("w/new/api/a.veld");
    write(root, &[("w/new/api/a.veld", "model New {\n  n: int\n}\n")]);
    p.disk_changed(&[contract]);
    p.refresh();
    assert!(!problems(&p).contains(&"w/veld.toml: E0700".to_owned()));
    check_references(&p);
}

#[test]
fn a_reused_package_name_does_not_inherit_another_members_source_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        &[
            (
                "w/veld.toml",
                "[workspace]\nname = \"w\"\nmembers = [\"one\", \"two\"]\n",
            ),
            (
                "w/one/veld.toml",
                "[library]\nname = \"shared\"\ncontracts = \".\"\n",
            ),
            (
                "w/two/veld.toml",
                "[library]\nname = \"second\"\ncontracts = \".\"\n",
            ),
            ("w/one/unique.veld", MONEY),
        ],
    );
    let mut workspace = Workspace::new(Some(root.join("w")));
    let original = workspace.analyze(None);
    workspace.open(
        &root.join("w/one/veld.toml"),
        "[library]\nname = \"first\"\ncontracts = \".\"\n".into(),
    );
    workspace.open(
        &root.join("w/two/veld.toml"),
        "[library]\nname = \"shared\"\ncontracts = \"missing\"\n".into(),
    );
    let current = workspace.analyze(Some(&original));
    assert!(current.has_broken_config());
    let packages: Vec<_> = current
        .index
        .files
        .iter()
        .filter(|file| file.rel_path == "unique.veld")
        .map(|file| file.package.as_str())
        .collect();
    assert_eq!(packages, ["first"]);
}
