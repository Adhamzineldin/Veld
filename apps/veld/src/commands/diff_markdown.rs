//! `veld diff --format markdown`: the contract changes as a pull request comment, breaking ones
//! first, with the teams that own what is affected.

use std::fmt::Write as _;

use veld_tools::{Change, Severity};

use super::consumers::{Affected, AffectedChange, Consumer};
use crate::pipeline::plural;

/// The whole comment.
pub fn summary(against: &str, changes: &[Change], affected: &Affected) -> String {
    let mut out = String::from("## Contract changes\n\n");
    if changes.is_empty() {
        let _ = writeln!(out, "No contract changes against {against}.");
        return out;
    }
    let count = |s: Severity| changes.iter().filter(|c| c.severity == s).count();
    let mut parts = vec![format!("**{} breaking**", count(Severity::Breaking))];
    if count(Severity::PossiblyBreaking) > 0 {
        let n = count(Severity::PossiblyBreaking);
        parts.push(format!("{n} possibly breaking"));
    }
    parts.push(format!("{} non-breaking", count(Severity::NonBreaking)));
    let _ = writeln!(out, "{}, against {against}.", parts.join(", "));
    for (severity, title) in [
        (Severity::Breaking, "Breaking"),
        (Severity::PossiblyBreaking, "Possibly breaking"),
    ] {
        let _ = section(&mut out, severity, title, changes, affected);
    }
    out.push_str(&teams(changes, affected));
    let safe = count(Severity::NonBreaking);
    if safe > 0 {
        let title = plural(safe, "non-breaking change");
        let _ = writeln!(out, "\n<details><summary>{title}</summary>\n");
        for c in changes
            .iter()
            .filter(|c| c.severity == Severity::NonBreaking)
        {
            let _ = writeln!(out, "- `{}`: {}", c.subject, escape(&c.message));
        }
        out.push_str("\n</details>\n");
    }
    out
}

fn section(
    out: &mut String,
    severity: Severity,
    title: &str,
    changes: &[Change],
    affected: &Affected,
) -> std::fmt::Result {
    let group: Vec<(&Change, &AffectedChange)> = changes
        .iter()
        .zip(&affected.changes)
        .filter(|(c, _)| c.severity == severity)
        .collect();
    if group.is_empty() {
        return Ok(());
    }
    writeln!(out, "\n### {title}\n")?;
    for (c, a) in group {
        writeln!(out, "- `{}`: {}", c.subject, escape(&c.message))?;
        for x in &a.consumers {
            writeln!(out, "  - **{}** {}{}", x.member, how(x), owners(&x.owners))?;
        }
    }
    Ok(())
}

/// `uses `getBooking`, `listBookings``.
fn how(c: &Consumer) -> String {
    let what: Vec<String> = c.what.iter().map(|w| format!("`{w}`")).collect();
    format!("{} {}", c.relation, what.join(", "))
}

fn owners(list: &[String]) -> String {
    match list.is_empty() {
        true => String::new(),
        false => format!(" ({})", list.join(", ")),
    }
}

/// The owners of every member that a breaking or possibly breaking change affects.
fn teams(changes: &[Change], affected: &Affected) -> String {
    let names: std::collections::BTreeSet<&str> = changes
        .iter()
        .zip(&affected.changes)
        .filter(|(c, _)| c.severity != Severity::NonBreaking)
        .flat_map(|(_, a)| &a.consumers)
        .flat_map(|c| &c.owners)
        .map(String::as_str)
        .collect();
    if names.is_empty() {
        return String::new();
    }
    let list: Vec<&str> = names.into_iter().collect();
    format!("\n**Teams to ask:** {}\n", list.join(", "))
}

/// A message on one line that cannot open an HTML tag.
fn escape(text: &str) -> String {
    text.replace('\n', " ").replace('<', "&lt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use veld_tools::ChangeKind;

    fn change(severity: Severity, subject: &str, message: &str) -> Change {
        Change {
            kind: ChangeKind::FieldRemoved,
            severity,
            subject: subject.into(),
            message: message.into(),
        }
    }

    #[test]
    fn breaking_changes_come_first_with_their_consumers_and_teams() {
        let changes = [
            change(Severity::NonBreaking, "b:m.A", "field `x` was added"),
            change(Severity::Breaking, "b:m.B", "field `y` was removed"),
        ];
        let web = Consumer {
            member: "web".into(),
            dir: "apps/web".into(),
            relation: "uses",
            what: vec!["getBooking".into()],
            owners: vec!["team-web".into()],
        };
        let affected = Affected {
            changes: vec![
                AffectedChange::default(),
                AffectedChange {
                    consumers: vec![web],
                    ..AffectedChange::default()
                },
            ],
        };
        assert_eq!(
            summary("`main`", &changes, &affected),
            "## Contract changes\n\n**1 breaking**, 1 non-breaking, against `main`.\n\n\
             ### Breaking\n\n- `b:m.B`: field `y` was removed\n  \
             - **web** uses `getBooking` (team-web)\n\n**Teams to ask:** team-web\n\n\
             <details><summary>1 non-breaking change</summary>\n\n\
             - `b:m.A`: field `x` was added\n\n</details>\n"
        );
    }

    #[test]
    fn no_change_is_one_sentence() {
        let none = Affected { changes: vec![] };
        assert_eq!(
            summary("`main`", &[], &none),
            "## Contract changes\n\nNo contract changes against `main`.\n"
        );
    }
}
