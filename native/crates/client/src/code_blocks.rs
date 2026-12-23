//! What a code block and a table offer: wrap, language, other forms: the requests, and what their
//! answers mean.

pub mod table;

/// A fenced block of a Markdown text: its info line, split as the web app splits it, and its code.
#[derive(Debug, PartialEq, Eq)]
pub struct Fence {
    /// The first word of the info line: what the head of the block names.
    pub language: String,
    /// The rest of the info line, which may name a file.
    pub meta: String,
    /// The code, without the indentation of the fence.
    pub code: String,
}

impl Fence {
    /// The file the fence names, as the web app reads it (`extractFenceTitle`).
    #[must_use]
    pub fn title(&self) -> Option<&str> {
        fence_title(&self.meta)
    }
}

/// The fenced blocks of a text, in order. Fences inside quotes and lists are found too.
#[must_use]
pub fn fences(text: &str) -> Vec<Fence> {
    let mut fences = Vec::new();
    let mut open: Option<(Fence, char, usize, usize)> = None;
    for line in text.lines() {
        if let Some((fence, mark, count, depth)) = &mut open {
            let inner = unquoted(line, *depth);
            let closing = inner.trim();
            if closing.len() >= *count && closing.chars().all(|next| next == *mark) {
                fences.extend(open.take().map(|(fence, ..)| fence));
            } else {
                // The indentation the fence itself has is not part of the code.
                fence.code.push_str(inner);
                fence.code.push('\n');
            }
            continue;
        }
        let (depth, inner) = quoted(line);
        let inner = inner.trim_start();
        // A fence may open right after a list marker.
        let inner = after_marker(inner);
        let Some(mark) = inner.chars().next().filter(|c| matches!(c, '`' | '~')) else {
            continue;
        };
        let count = inner.chars().take_while(|next| *next == mark).count();
        let info = inner[count..].trim();
        // Backticks in the info line make it inline code, not a fence.
        if count < 3 || (mark == '`' && info.contains('`')) {
            continue;
        }
        let (language, meta) = info.split_once(char::is_whitespace).unwrap_or((info, ""));
        let fence = Fence {
            language: language.to_owned(),
            meta: meta.trim().to_owned(),
            code: String::new(),
        };
        open = Some((fence, mark, count, depth));
    }
    // One that is still arriving.
    fences.extend(open.map(|(fence, ..)| fence));
    fences
}

/// How many quote marks a line begins with, and what follows them.
fn quoted(line: &str) -> (usize, &str) {
    let mut depth = 0;
    let mut rest = line;
    while let Some(next) = rest.trim_start().strip_prefix('>') {
        rest = next.strip_prefix(' ').unwrap_or(next);
        depth += 1;
    }
    (depth, rest)
}

fn unquoted(line: &str, depth: usize) -> &str {
    let mut rest = line;
    for _ in 0..depth {
        let Some(next) = rest.trim_start().strip_prefix('>') else {
            break;
        };
        rest = next.strip_prefix(' ').unwrap_or(next);
    }
    rest
}

fn after_marker(line: &str) -> &str {
    let rest = if let Some(rest) = line.strip_prefix(['-', '*', '+']) {
        rest
    } else {
        let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        match line[digits..].strip_prefix(['.', ')']) {
            Some(rest) if digits > 0 => rest,
            _ => return line,
        }
    };
    match rest.strip_prefix([' ', '\t']) {
        Some(rest) => rest.trim_start(),
        None => line,
    }
}

/// The file a fence's info line names after its language: `title="a b.ts"`, `filename=a.ts`, or a
/// word that looks like a file name.
#[must_use]
pub fn fence_title(meta: &str) -> Option<&str> {
    if meta.is_empty() {
        return None;
    }
    attribute_title(meta).or_else(|| {
        meta.split_whitespace()
            .find(|word| file_name(word))
            // Only without an ordinary file name, so that `.NET` cannot hide `app.cs`.
            .or_else(|| meta.split_whitespace().find(|word| dot_file(word)))
    })
}

fn attribute_title(meta: &str) -> Option<&str> {
    let mut after_space = true;
    for (at, letter) in meta.char_indices() {
        if after_space && let Some(title) = attribute_at(&meta[at..]) {
            return Some(title);
        }
        after_space = letter.is_whitespace();
    }
    None
}

fn attribute_at(text: &str) -> Option<&str> {
    let value = ["title=", "filename=", "file="].iter().find_map(|name| {
        let head = text.get(..name.len())?;
        head.eq_ignore_ascii_case(name).then(|| &text[name.len()..])
    })?;
    let mark = value.chars().next()?;
    if matches!(mark, '"' | '\'') {
        let (inside, _) = value[1..].split_once(mark)?;
        return (!inside.trim_start().is_empty()).then_some(inside);
    }
    let word = value.split(char::is_whitespace).next().unwrap_or_default();
    (!word.is_empty()).then_some(word)
}

/// Past `/`, or any number of `./` and `../`.
fn rooted(word: &str) -> &str {
    if let Some(rest) = word.strip_prefix('/') {
        return rest;
    }
    let mut rest = word;
    while let Some(next) = rest.strip_prefix("./").or_else(|| rest.strip_prefix("../")) {
        rest = next;
    }
    rest
}

/// A letter, a digit, or a mark that joins one.
fn lettered(letter: char) -> bool {
    letter.is_alphanumeric() || matches!(letter, '\u{300}'..='\u{36f}')
}

fn file_name(word: &str) -> bool {
    let rest = rooted(word);
    let mut letters = rest.chars();
    if !letters
        .next()
        .is_some_and(|first| lettered(first) || matches!(first, '_' | '@'))
    {
        return false;
    }
    let Some((stem, ending)) = rest.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && !ending.is_empty()
        && ending.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && letters.all(|next| lettered(next) || "_@./-".contains(next))
}

fn dot_file(word: &str) -> bool {
    let Some(name) = rooted(word).strip_prefix('.') else {
        return false;
    };
    let mut letters = name.chars();
    letters.next().is_some_and(char::is_alphabetic)
        && letters.all(|next| lettered(next) || "_.-".contains(next))
}

/// The command a block offers to run in a terminal, as the web app's `canRun` decides it: one
/// line of a shell, written to its end, with nothing in it that would show otherwise than it runs.
#[must_use]
pub fn runnable<'a>(language: &str, code: &'a str) -> Option<&'a str> {
    let shell = matches!(
        language,
        "sh" | "bash" | "zsh" | "fish" | "shell" | "powershell" | "pwsh"
    );
    let line = code.strip_suffix('\n')?;
    let command = code.trim();
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}'
                | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}'
                | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}'
                | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}')
    };
    let can = shell && !command.is_empty() && !command.ends_with('\\') && !line.chars().any(hidden);
    can.then_some(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_upstreams() {
        let cases: Vec<(String, Option<String>)> =
            serde_json::from_str(include_str!("../tests/upstream/expected/fence-titles.json"))
                .expect("the expectations are read");
        assert!(cases.len() > 30);
        for (meta, title) in cases {
            assert_eq!(fence_title(&meta), title.as_deref(), "{meta:?}");
        }
    }

    #[test]
    fn fences_are_found_with_their_info_and_code() {
        let text = "a\n```rust title=\"a b.rs\"\nfn a() {}\n```\n> ```ts x.ts\n> let a;\n> ```\n\
                    - ```sh\n  ls\n  ```\n~~~\nraw\n";
        let found = fences(text);
        let seen: Vec<_> = found
            .iter()
            .map(|fence| (fence.language.as_str(), fence.title(), fence.code.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("rust", Some("a b.rs"), "fn a() {}\n"),
                ("ts", Some("x.ts"), "let a;\n"),
                ("sh", None, "  ls\n"),
                ("", None, "raw\n"),
            ]
        );
    }

    #[test]
    fn inline_code_is_no_fence() {
        assert!(fences("```a` b\ntext\n").is_empty());
    }

    #[test]
    fn only_a_whole_line_of_a_shell_can_be_run() {
        assert_eq!(runnable("sh", "  cargo test -q\n"), Some("cargo test -q"));
        for (language, code) in [
            ("rust", "cargo test\n"),
            ("sh", "cargo test"),
            ("sh", "cd a\nmake\n"),
            ("sh", "make \\\n"),
            ("sh", "\n"),
            ("bash", "echo \u{202e}txt\n"),
            ("bash", "a\tb\n"),
        ] {
            assert_eq!(runnable(language, code), None, "{language} {code:?}");
        }
    }
}
