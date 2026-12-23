//! Text of the contract inside generated source files.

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

#[cfg(test)]
mod tests {
    use super::is_hidden;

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
