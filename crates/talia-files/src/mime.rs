//! `workspace/fileHeaderMimeType.ts` and the image signatures of
//! `shared/image.ts`: what a file without an extension holds.

use std::sync::LazyLock;

use regex::Regex;

fn image(bytes: &[u8]) -> Option<&'static str> {
    let at = |offset: usize, signature: &[u8]| {
        bytes
            .get(offset..)
            .is_some_and(|rest| rest.starts_with(signature))
    };
    if at(0, b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if at(0, b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if at(0, b"GIF87a") || at(0, b"GIF89a") {
        Some("image/gif")
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

/// A pattern of upstream's; all of them are fixed, so a failure to compile is
/// a mistake the tests show.
fn pattern(source: &str) -> Option<Regex> {
    Regex::new(source).ok()
}

static SHEBANG: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"(?s)^#![ \t]*([^ \t]+)(.*)"));
static WORDS: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r#"(?:[^\s"']+|"[^"]*"|'[^']*')+"#));
static SPLIT: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"^(?:-S|--split-string=)(.+)$"));
static TAKES_VALUE: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^(?:-[iv0]*[uaCP]|--argv0|--unset|--chdir)$"));
/// The interpreters, in the order upstream asks. JavaScript's `\b` and `\d`
/// are ASCII.
static INTERPRETERS: LazyLock<Vec<(Option<Regex>, &str)>> = LazyLock::new(|| {
    vec![
        (pattern(r"(?-u:\b)python[0-9.]*(?-u:\b)"), "text/x-python"),
        (
            pattern(r"(?-u:\b)(?:node|nodejs)(?-u:\b)"),
            "text/javascript",
        ),
        (pattern(r"(?-u:\b)ruby[0-9.]*(?-u:\b)"), "text/x-ruby"),
        (
            pattern(r"(?-u:\b)(?:sh|bash|zsh|fish)(?-u:\b)|^(?:ash|dash|ksh(?:88|93)?|mksh)$"),
            "text/x-shellscript",
        ),
    ]
});

fn matches(regex: &Option<Regex>, text: &str) -> bool {
    regex.as_ref().is_some_and(|regex| regex.is_match(text))
}

/// The part after the last `/`.
fn file_name(command: &str) -> &str {
    command.rsplit('/').next().unwrap_or(command)
}

/// The program `env` would run: its first operand after options, some with a
/// value of their own, and `NAME=value`.
fn env_program(args: &str) -> String {
    let Some(words) = WORDS.as_ref() else {
        return String::new();
    };
    let mut words: Vec<String> = words
        .find_iter(args)
        .map(|word| word.as_str().replace(['"', '\''], ""))
        .collect();
    let mut index = 0;
    while let Some(word) = words.get(index).cloned() {
        let split = SPLIT
            .as_ref()
            .and_then(|split| split.captures(&word))
            .and_then(|found| found.get(1))
            .map(|value| value.as_str().to_owned());
        if let Some(split) = split {
            words[index] = split;
        } else if word.starts_with('-') || word.contains('=') {
            index += if matches(&TAKES_VALUE, &word) { 2 } else { 1 };
        } else {
            break;
        }
    }
    words.get(index).cloned().unwrap_or_default()
}

fn script(header: &str) -> Option<&'static str> {
    let first = header.split('\n').next().unwrap_or("");
    let first = if first.len() < header.len() {
        first.strip_suffix('\r').unwrap_or(first)
    } else {
        first
    };
    let found = SHEBANG.as_ref()?.captures(first)?;
    let executable = file_name(found.get(1)?.as_str());
    let interpreter = if executable == "env" {
        let program = env_program(found.get(2).map_or("", |args| args.as_str()));
        file_name(&program).to_owned()
    } else {
        executable.to_owned()
    };
    INTERPRETERS
        .iter()
        .find(|(regex, _)| matches(regex, &interpreter))
        .map(|(_, mime)| *mime)
}

pub(crate) fn of_header(bytes: &[u8]) -> Option<&'static str> {
    if let Some(found) = image(bytes) {
        return Some(found);
    }
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return Some("application/zip");
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let header = String::from_utf8_lossy(bytes);
    if header.starts_with("%PDF-") {
        Some("application/pdf")
    } else if header.starts_with("SQLite format 3\0") {
        Some("application/vnd.sqlite3")
    } else {
        script(&header)
    }
}
