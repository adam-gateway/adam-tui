//! Words from an agent, a file or a server are data: nothing in them may drive the terminal.

/// `text` without what a terminal would obey or what hides the order of the letters.
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| (!c.is_control() || *c == '\n' || *c == '\t') && !reorders(*c))
        .flat_map(|c| if c == '\t' { "    ".chars().collect::<Vec<_>>() } else { vec![c] })
        .collect()
}

/// [`clean`], on one line.
pub fn line(text: &str) -> String {
    clean(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn reorders(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests {
    #[test]
    fn words_cannot_drive_the_terminal() {
        assert_eq!(super::clean("a\u{1b}[2Jb\r\nc\u{9b}d\u{202e}e"), "a[2Jb\ncde");
        assert_eq!(super::line("a\n  b\tc"), "a b c");
    }
}
