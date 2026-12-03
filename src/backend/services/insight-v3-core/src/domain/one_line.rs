pub(crate) fn one_line(given: &str, most_chars: usize) -> Option<&str> {
    let text = given.trim();
    let breaks = text
        .chars()
        .any(|character| character.is_control() || matches!(character, '\u{2028}' | '\u{2029}'));

    let fits = !text.is_empty() && text.chars().count() <= most_chars && !breaks;
    fits.then_some(text)
}

#[cfg(test)]
mod tests {
    use super::one_line;

    #[test]
    fn one_line_is_trimmed_text_of_at_most_the_given_characters_with_no_break() {
        let cases = [
            ("Code sessions", Some("Code sessions")),
            ("  Code sessions ", Some("Code sessions")),
            ("ééééééééééééé", Some("ééééééééééééé")),
            ("Code sessions!", None),
            ("", None),
            ("   ", None),
            ("Code\nsessions", None),
            ("Code\tsessions", None),
            ("Code\u{2028}sessions", None),
            ("Code\u{2029}sessions", None),
        ];

        for (given, kept) in cases {
            assert_eq!(one_line(given, 13), kept, "{given:?}");
        }
    }
}
