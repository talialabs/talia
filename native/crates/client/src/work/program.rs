//! The program a command is told by while it runs: the first that does something, past what only
//! prepares it (`commandProgramName` of the web app). The web app reads a whole shell for this; what
//! is left out here gives none, and the line then only says "command".

/// No line is so long that its program comes later.
const LONGEST: usize = 4_096;
/// A shell in a shell in a shell.
const DEEPEST: usize = 3;

type Signs<'a> = std::iter::Peekable<std::str::CharIndices<'a>>;

struct Word {
    text: String,
    /// It begins with a quote, so it is no assignment and no keyword.
    quoted: bool,
    /// The shell makes it only when it runs.
    made: bool,
}

/// Reads into `word` what a quote, a backslash or a `$` begins. None where the script ends first.
fn quoted(sign: char, word: &mut Word, signs: &mut Signs) -> Option<()> {
    match sign {
        '\\' => word.text.push(signs.next()?.1),
        '\'' => loop {
            match signs.next()?.1 {
                '\'' => break,
                sign => word.text.push(sign),
            }
        },
        '"' => loop {
            match signs.next()?.1 {
                '"' => break,
                '\\' => word.text.push(signs.next()?.1),
                sign => {
                    word.made |= matches!(sign, '$' | '`');
                    word.text.push(sign);
                }
            }
        },
        '`' => {
            word.made = true;
            while signs.next()?.1 != '`' {}
        }
        '$' => {
            word.made = true;
            let mut depth = i32::from(signs.next_if(|&(_, sign)| sign == '(').is_some());
            while depth > 0 {
                match signs.next()?.1 {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
            }
        }
        sign => word.text.push(sign),
    }
    Some(())
}

/// One simple command of a script and what comes after it. None for what is no simple command.
fn first_command(script: &str) -> Option<(Vec<Word>, &str)> {
    let mut words = Vec::new();
    let mut word: Option<Word> = None;
    let mut signs = script.char_indices().peekable();
    while let Some((at, sign)) = signs.next() {
        let next = signs.peek().map(|&(_, sign)| sign);
        let redirects = { word.as_ref() }.is_some_and(|word| word.text.ends_with(['>', '<']));
        match sign {
            '\n' | ';' | '|' => {
                words.extend(word);
                return Some((words, &script[at + 1..]));
            }
            // "2>&1" and "&>" lead elsewhere; any other ends the command.
            '&' if !redirects && next != Some('>') => {
                words.extend(word);
                return Some((words, &script[at + 1..]));
            }
            _ if sign.is_whitespace() => words.extend(word.take()),
            '#' if word.is_none() => while signs.next_if(|&(_, sign)| sign != '\n').is_some() {},
            '(' | ')' => return None,
            '\\' if next == Some('\n') => {
                signs.next();
            }
            _ => {
                let word = word.get_or_insert_with(|| Word {
                    text: String::new(),
                    quoted: matches!(sign, '\'' | '"'),
                    made: false,
                });
                if quoted(sign, word, &mut signs).is_none() {
                    // Cut off in the middle of a word: those before it are whole.
                    return Some((words, ""));
                }
            }
        }
    }
    words.extend(word);
    Some((words, ""))
}

/// Whether the word leads the command's output or input elsewhere, and if so whether the next word
/// says where.
fn redirection(word: &Word) -> Option<bool> {
    let sign = word
        .text
        .trim_start_matches(|sign: char| sign.is_ascii_digit());
    let is_one = !word.quoted && (sign.starts_with(['>', '<']) || sign.starts_with("&>"));
    is_one.then(|| sign.ends_with(['>', '<', '&']))
}

fn assigns(word: &Word) -> bool {
    let name = word.text.split_once('=').map(|(name, _)| name);
    !word.quoted
        && name.is_some_and(|name| {
            name.starts_with(|sign: char| sign.is_ascii_alphabetic() || sign == '_') && {
                name.chars()
            }
            .all(|sign| sign.is_ascii_alphanumeric() || sign == '_')
        })
}

/// What a shell does itself, which tells nothing (`NON_DESCRIPTIVE_SHELL_PROGRAMS`).
const PREPARES: [&str; 56] = [
    "cd",
    "pushd",
    "popd",
    "dirs",
    "set",
    "setopt",
    "unsetopt",
    "export",
    "unset",
    "source",
    ".",
    ":",
    "[",
    "alias",
    "unalias",
    "autoload",
    "bg",
    "bind",
    "bindkey",
    "break",
    "caller",
    "compgen",
    "complete",
    "compopt",
    "continue",
    "declare",
    "disown",
    "enable",
    "eval",
    "exit",
    "false",
    "fc",
    "fg",
    "getopts",
    "history",
    "jobs",
    "let",
    "local",
    "logout",
    "mapfile",
    "read",
    "readarray",
    "readonly",
    "return",
    "shift",
    "shopt",
    "suspend",
    "test",
    "times",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "wait",
];

/// What a simple command runs.
enum Runs {
    Program(String),
    /// Nothing to tell of: what follows it may.
    Prepares,
    Unknown,
}

fn runs(words: Vec<Word>, depth: usize) -> Runs {
    let mut words = words.into_iter().peekable();
    while let Some(word) = words.next() {
        if assigns(&word) || word.text == "!" {
            continue;
        }
        if let Some(more) = redirection(&word) {
            if more {
                words.next();
            }
            continue;
        }
        if word.made || word.text.starts_with('{') {
            return Runs::Unknown;
        }
        let name = word.text.rsplit('/').next().unwrap_or_default();
        let flag = { words.peek() }.is_some_and(|next| next.text.starts_with('-'));
        match name {
            "" | "for" | "while" | "until" | "if" | "case" | "select" | "function" | "[[" => {
                return Runs::Unknown;
            }
            name if PREPARES.contains(&name) => {
                return Runs::Prepares;
            }
            // Its own flags are not known here.
            "sudo" | "env" | "command" | "exec" | "time" | "nohup" | "timeout" if flag => {
                return Runs::Unknown;
            }
            // Alone it only leads the output of the whole script elsewhere.
            "exec" if { words.peek() }.is_none_or(|next| redirection(next).is_some()) => {
                return Runs::Unknown;
            }
            "sudo" | "env" | "command" | "exec" | "time" | "nohup" => {}
            "timeout" => {
                words.next();
            }
            "sh" | "bash" | "zsh" | "dash" if flag => {
                let script = words.next().filter(|flag| {
                    let letters = flag.text.trim_start_matches('-');
                    !flag.text.starts_with("--") && letters.ends_with('c')
                });
                let script = script.and_then(|_| words.next()).filter(|one| !one.made);
                let name = script.and_then(|script| within(&script.text, depth + 1));
                return name.map_or(Runs::Unknown, Runs::Program);
            }
            name => return Runs::Program(name.to_owned()),
        }
    }
    Runs::Prepares
}

fn within(script: &str, depth: usize) -> Option<String> {
    if depth > DEEPEST {
        return None;
    }
    let mut rest = &script[..script.floor_char_boundary(LONGEST)];
    while !rest.is_empty() {
        let (words, after) = first_command(rest)?;
        match runs(words, depth) {
            Runs::Program(name) => return Some(name),
            Runs::Prepares => rest = after,
            Runs::Unknown => return None,
        }
    }
    None
}

#[must_use]
pub(super) fn name(command: &str) -> Option<String> {
    within(command, 0)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    /// What `step_words.mjs` recorded of the web app's own code.
    #[test]
    fn a_command_is_told_by_the_program_that_the_web_app_names() {
        let cases = include_str!("../../tests/upstream/expected/program_names.json");
        let cases: Vec<Value> = serde_json::from_str(cases).unwrap();
        assert!(cases.len() > 50, "{}", cases.len());
        for case in &cases {
            let command = case["command"].as_str().unwrap();
            let name = super::name(command);
            assert_eq!(name.as_deref(), case["program"].as_str(), "{command}");
        }
        // A script that is longer than what is read of it.
        let long = format!("python3 -c '{}'", "x".repeat(super::LONGEST));
        assert_eq!(super::name(&long).as_deref(), Some("python3"));
    }
}
