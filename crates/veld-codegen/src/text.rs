//! Text inside generated source files: what a literal may show, and lines that are too long.

/// Whether a character would hide in a string literal: a control character, a space that is not the
/// ordinary one, or one that has no shape or changes the direction of the text around it. A
/// generator escapes these and writes every other character as it is, so that a person can read a
/// message in any language and nobody can hide code in one.
#[must_use]
pub fn is_hidden(c: char) -> bool {
    let is_format = matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
        | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}');
    let is_private = matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..);
    c.is_control() || (c.is_whitespace() && c != ' ') || is_format || is_private
}

/// Breaks an expression that is longer than `width` over lines, one argument per line, as deep as
/// it takes. `last` follows the last argument of a broken list: a comma where the language likes
/// one.
#[must_use]
pub fn wrap(expr: &str, width: usize, last: &str) -> String {
    let group = first_group(expr).filter(|_| expr.chars().count() > width);
    let Some((open, close, commas)) = group else {
        return expr.to_string();
    };
    let mut out = format!("{}\n", &expr[..=open]);
    let mut from = open + 1;
    let count = commas.len();
    for (i, to) in commas.into_iter().chain([close]).enumerate() {
        let arg = wrap(expr[from..to].trim(), width.saturating_sub(4), last);
        let end = if i == count { last } else { "," };
        out.push_str(&format!("    {}{end}\n", arg.replace('\n', "\n    ")));
        from = to + 1;
    }
    out + &expr[close..]
}

/// The first pair of round or square brackets that holds something, and the commas between its
/// members. Brackets and commas inside a string literal are text.
fn first_group(expr: &str) -> Option<(usize, usize, Vec<usize>)> {
    let mut stack: Vec<usize> = Vec::new();
    let mut commas = Vec::new();
    let (mut in_text, mut escaped) = (false, false);
    for (i, c) in expr.char_indices() {
        if in_text {
            in_text = c != '"' || escaped;
            escaped = c == '\\' && !escaped;
            continue;
        }
        match c {
            '"' => in_text = true,
            '(' | '[' | '{' => stack.push(i),
            ')' | ']' | '}' => {
                let open = stack.pop()?;
                if stack.is_empty() {
                    if open + 1 < i && c != '}' {
                        return Some((open, i, commas));
                    }
                    commas.clear();
                }
            }
            ',' if stack.len() == 1 => commas.push(i),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{is_hidden, wrap};

    #[test]
    fn a_long_expression_is_broken_at_its_arguments() {
        assert_eq!(wrap("f(a, b)", 7, ","), "f(a, b)");
        assert_eq!(
            wrap("f(a = \"x, (\\\"\", b = g(c, [d]))", 14, ","),
            "f(\n    a = \"x, (\\\"\",\n    b = g(\n        c,\n        [d],\n    ),\n)"
        );
        assert_eq!(
            wrap("now().plus(first, second)", 20, ""),
            "now().plus(\n    first,\n    second\n)"
        );
        assert_eq!(
            wrap("a_long_name_without_arguments()", 5, ""),
            "a_long_name_without_arguments()"
        );
    }

    #[test]
    fn letters_marks_and_signs_of_any_language_are_shown() {
        for c in "aé ñç يجبُ हिन्दी 日本語 한국어 «»…—€😀".chars()
        {
            assert!(!is_hidden(c), "{c:?}");
        }
    }

    #[test]
    fn what_has_no_shape_or_turns_the_text_around_is_hidden() {
        let hidden = "\0\t\n\u{7f}\u{85}\u{a0}\u{ad}\u{200b}\u{200d}\u{200f}\u{2028}\u{202e}\u{2067}\u{3000}\u{feff}\u{e000}\u{e0041}";
        for c in hidden.chars() {
            assert!(is_hidden(c), "{c:?}");
        }
    }
}
