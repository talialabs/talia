//! A file's text in the editor and back on the disk. The editor knows one line break, `\n`; the
//! file keeps its own. A byte order mark is not in what `projects.readFile` answers, and the
//! server puts it back when it writes.

use std::borrow::Cow;

/// The line break a file uses, read from its first one (`lineEndingOf` of the web app's editor).
#[must_use]
pub fn line_break(contents: &str) -> &'static str {
    match contents.find(['\r', '\n']) {
        Some(at) if contents[at..].starts_with("\r\n") => "\r\n",
        Some(at) if contents[at..].starts_with('\r') => "\r",
        _ => "\n",
    }
}

/// The text with every line break as `\n`.
#[must_use]
pub fn for_editor(contents: &str) -> Cow<'_, str> {
    if contents.contains('\r') {
        Cow::Owned(contents.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(contents)
    }
}

/// What is written for the editor's `text` of a file that read `base`. Text that is as it was
/// read is the file as it was, mixed line breaks included; other text gets the file's first line
/// break everywhere, as the web app writes it.
#[must_use]
pub fn for_disk(text: &str, base: &str) -> String {
    let text = for_editor(text);
    if text == for_editor(base) {
        return base.to_owned();
    }
    match line_break(base) {
        "\n" => text.into_owned(),
        other => text.replace('\n', other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_keeps_its_line_breaks_and_its_end() {
        for (base, typed, written) in [
            ("a\nb\n", "a\nbc\n", "a\nbc\n"),
            ("a\r\nb\r\n", "a\nbc\n", "a\r\nbc\r\n"),
            // No break at the end stays so.
            ("a\r\nb", "a\nbc", "a\r\nbc"),
            ("a\rb", "a\nc", "a\rc"),
            ("", "a\n", "a\n"),
            // Pasted with other breaks.
            ("a\nb", "a\r\nb\r\nc", "a\nb\nc"),
        ] {
            assert_eq!(for_disk(typed, base), written, "{base:?} {typed:?}");
        }
    }

    #[test]
    fn text_typed_back_to_what_was_read_is_the_file_as_it_was() {
        let mixed = "a\r\nb\nc\r\n";
        assert_eq!(for_editor(mixed), "a\nb\nc\n");
        assert_eq!(for_disk("a\nb\nc\n", mixed), mixed);
        assert_eq!(for_disk("a\nB\nc\n", mixed), "a\r\nB\r\nc\r\n");
    }
}
