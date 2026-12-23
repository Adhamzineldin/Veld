//! The rule expression as Veld text: `veld_codegen::expr_text`, with its tests, which need the
//! compiler.

pub use veld_codegen::expr_text::{expr_text, expr_text_as};

#[cfg(test)]
mod tests {
    use super::expr_text;
    use crate::testutil::ir;

    const HEAD: &str = "enum St { open, paid }\nmodel Line { qty: int }\nmodel M {\n a: int\n b: int\n c: int\n s: string\n ok: bool\n d: decimal\n st: St\n xs: int[]\n lines: Line[]\n from: datetime\n until: datetime\n opt?: Line\n";

    fn compiled(rule: &str) -> (String, String) {
        let src =
            format!("{HEAD} rule r: {rule}\n}}\nservice S at \"/s\" {{ get \"/\" f() -> M }}");
        let ir = ir(&src);
        let m = ir.decls.iter().find(|d| d.name == "M");
        match m.and_then(|m| m.rules().first()) {
            Some(r) => (expr_text(&r.expr), r.id.clone()),
            None => panic!("no rule"),
        }
    }

    /// Prints the rule, checks the text, and checks that the text means the same rule.
    fn check(rule: &str, want: &str) {
        let (text, id) = compiled(rule);
        assert_eq!(text, want, "printing `{rule}`");
        let (_, again) = compiled(&text);
        assert_eq!(id, again, "`{text}` must mean the same rule as `{rule}`");
    }

    #[test]
    fn comparisons_literals_and_paths() {
        check("a > 0", "a > 0");
        check(r#"s == "x\"y""#, r#"s == "x\"y""#);
        check("d >= 1.50", "d >= 1.50");
        check("ok == true", "ok == true");
        check("!has(opt) || opt.qty > 1", "not has(opt) || opt.qty > 1");
    }

    #[test]
    fn precedence_and_parentheses() {
        check("(a + b) * c > 0", "(a + b) * c > 0");
        check("a + b * c > 0", "a + b * c > 0");
        check("a - (b - c) > 0", "a - (b - c) > 0");
        check("a - b - c > 0", "a - b - c > 0");
        check("a / (b * c) > 0", "a / (b * c) > 0");
        check("(a > 0 || b > 0) && c > 0", "(a > 0 || b > 0) && c > 0");
        check("a > 0 || b > 0 && c > 0", "a > 0 || b > 0 && c > 0");
        check("a > 0 && (b > 0 || c > 0)", "a > 0 && (b > 0 || c > 0)");
        check("!(a > 0 && b > 0)", "not (a > 0 && b > 0)");
        check(
            "(a > 0 implies b > 0) implies c > 0",
            "(a > 0 implies b > 0) implies c > 0",
        );
        check(
            "a > 0 implies b > 0 implies c > 0",
            "a > 0 implies b > 0 implies c > 0",
        );
        check(
            "(a > 0 || b > 0) implies c > 0",
            "a > 0 || b > 0 implies c > 0",
        );
        check("-(a + b) < 0", "-(a + b) < 0");
    }

    #[test]
    fn calls_lists_enums_and_durations() {
        check(
            r#"len(s) <= 3 && matches(s, "^a")"#,
            r#"len(s) <= 3 && matches(s, "^a")"#,
        );
        check(
            r#"startsWith(s, "a") || contains(s, "b")"#,
            r#"startsWith(s, "a") || contains(s, "b")"#,
        );
        check("st in [.open, .paid]", "st in [.open, .paid]");
        check(
            "st == .paid implies from < until",
            "st == .paid implies from < until",
        );
        check("until - from <= days(30)", "until - from <= days(30)");
        check("len(xs) >= 0", "len(xs) >= 0");
    }

    #[test]
    fn comprehensions() {
        check("all(lines, l => l.qty > 0)", "all(lines, l => l.qty > 0)");
        check(
            "sum(lines, l => l.qty) <= 10",
            "sum(lines, l => l.qty) <= 10",
        );
        check("count(xs, x => x > a) == 1", "count(xs, x => x > a) == 1");
        check(
            "any(xs, x => x > 0 && x < 9)",
            "any(xs, x => x > 0 && x < 9)",
        );
    }

    #[test]
    fn widening_is_invisible() {
        check("d > a", "d > a");
    }
}
