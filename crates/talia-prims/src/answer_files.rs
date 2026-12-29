//! The lines that name the files of an answer to a question
//! (`appendUserInputAttachmentPaths`). They stand under what the person chose
//! or typed, so whoever compares an answer with a choice cuts them off first.

/// The line of one file. `text` is where the text of a document was put.
///
/// # Errors
///
/// When a string cannot be written as JSON.
pub fn line(
    kind: &str,
    name: &str,
    path: &str,
    text: Option<&str>,
) -> Result<String, serde_json::Error> {
    let (name, path) = (talia_json::to_string(name)?, talia_json::to_string(path)?);
    let text = match text {
        Some(text) => format!(" (text extracted to: {})", talia_json::to_string(text)?),
        None => String::new(),
    };
    Ok(format!("Attached {kind} {name}: {path}{text}"))
}

/// An answer as it was given, and the [`line`]s under it with the empty line
/// before them; those are empty when there are none.
#[must_use]
pub fn split(answer: &str) -> (&str, &str) {
    match answer.rfind("\n\n") {
        Some(at) if answer[at + 2..].split('\n').all(is_line) => answer.split_at(at),
        _ => (answer, ""),
    }
}

fn is_line(line: &str) -> bool {
    let rest = line
        .strip_prefix("Attached image ")
        .or_else(|| line.strip_prefix("Attached file "))
        .and_then(after_string)
        .and_then(|rest| rest.strip_prefix(": "))
        .and_then(after_string);
    rest.is_some_and(|rest| {
        rest.is_empty()
            || rest
                .strip_prefix(" (text extracted to: ")
                .and_then(after_string)
                == Some(")")
    })
}

/// What follows the JSON string that `text` begins with.
fn after_string(text: &str) -> Option<&str> {
    let text = text.strip_prefix('"')?;
    let mut escaped = false;
    for (at, byte) in text.bytes().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => return Some(&text[at + 1..]),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_lines_of_files_are_cut_off() {
        let image = line("image", "a \"b\"\n.png", "C:\\files\\1.png", None).unwrap();
        let file = line("file", "ü.pdf", "/files/2.pdf", Some("/files/2.txt")).unwrap();
        assert_eq!(
            file,
            r#"Attached file "ü.pdf": "/files/2.pdf" (text extracted to: "/files/2.txt")"#
        );
        for given in ["Red", "Two\n\nparts", "Ends with a line\n", ""] {
            assert_eq!(split(given), (given, ""));
            for lines in [image.clone(), format!("{image}\n{file}")] {
                let under = format!("\n\n{lines}");
                assert_eq!(split(&format!("{given}{under}")), (given, under.as_str()));
            }
        }
        for typed in [
            "Red\n\nAttached file is missing".to_owned(),
            format!("Red\n\n{image} and more"),
            format!("Red\n\n{image}\nmore"),
            format!("Red\n{image}"),
        ] {
            assert_eq!(split(&typed), (typed.as_str(), ""));
        }
    }
}
