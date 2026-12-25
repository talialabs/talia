//! The script a command hands to another program, as in `bash -c '…'`, `python3 <<EOF` or
//! `psql <<< …`, so that it can be coloured in its own language (`embeddedScripts.ts`).
//!
//! The commands of substitutions have their scripts too. The web app parses the shell; this reads
//! words, quotes, substitutions, redirections and heredocs, and does not notice most syntax errors.

mod programs;
mod words;

use std::ops::Range;

use words::{Command, Mapped, Redirect};

/// How far a script inside a script is followed.
const DEPTH: usize = 4;

/// A longer command is not looked at.
const COMMAND: usize = 256 << 10;

/// How much script is found before the rest of a command is left alone. A script inside a
/// substitution is found once for each script around it, so a made-up command could have millions.
const FOUND: usize = 1 << 20;

/// A script a command hands to a program.
#[derive(Debug)]
pub struct Script {
    /// The language, as the web app names it.
    pub language: &'static str,
    read: Mapped,
}

impl Script {
    /// What the program gets: without the quotes and escapes of the command.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.read.text
    }

    /// Where a stretch of the text, which is not empty, stands in the command.
    #[must_use]
    pub fn place(&self, range: Range<usize>) -> Range<usize> {
        self.read.place(range)
    }

    /// Where all of it stands.
    #[must_use]
    pub fn covers(&self) -> Range<usize> {
        self.read.place(0..self.read.text.len())
    }
}

/// The scripts of a command. A script inside another comes after it.
#[must_use]
pub fn inline_scripts(command: &str) -> Vec<Script> {
    let mut found = Found {
        scripts: Vec::new(),
        left: FOUND,
    };
    if command.len() > COMMAND {
        return found.scripts;
    }
    if !command.contains("\r\n") {
        scan(command, None, 0, &mut found);
        return found.scripts;
    }
    // The lines are read as if they ended in `\n`; each stands for its `\r\n`.
    let mut lines = Mapped::default();
    for (at, c) in command.char_indices() {
        if c == '\r' && command[at + 1..].starts_with('\n') {
            continue;
        }
        lines.raw(c, at);
        if c == '\n'
            && command[..at].ends_with('\r')
            && let Some(span) = lines.spans.last_mut()
        {
            span.start -= 1;
        }
    }
    scan(&lines.text, Some(&lines), 0, &mut found);
    found.scripts
}

/// The script of a command that only hands it to a shell, as Codex writes all of its own:
/// `/bin/zsh -lc '…'`. None where the script is given arguments, which it may depend on
/// (`withoutShellWrapper`).
#[must_use]
pub fn wrapped(command: &str) -> Option<String> {
    let program = |word: &str| word.rsplit(['/', '\\']).next().unwrap_or(word).to_owned();
    // Most commands are not that, and are not read whole to learn it.
    let start = program(command.split_whitespace().next()?);
    if command.len() > COMMAND
        || !matches!(&*start, "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish")
    {
        return None;
    }
    let commands = words::commands(command)?;
    let only = commands.first()?;
    let (first, args) = only.words.split_first()?;
    let last = args.last()?;
    // Another command would stand after its last word.
    let whole = command[last.written.end..].trim().is_empty();
    if !whole || !only.redirects.is_empty() || only.written.is_some() {
        return None;
    }
    let name = program(first.value());
    let shell = programs::for_arguments(&name, args)?;
    let (given, _) = programs::arguments(&shell, &name, args);
    let [(word, start)] = given.as_slice() else {
        return None;
    };
    let script = word.value()[*start..].trim();
    (word.written == last.written && !script.is_empty()).then(|| script.to_owned())
}

struct Found {
    scripts: Vec<Script>,
    /// See [`FOUND`].
    left: usize,
}

fn scan(source: &str, outer: Option<&Mapped>, depth: usize, found: &mut Found) {
    for command in words::commands(source).unwrap_or_default() {
        for (language, read) in scripts(&command, source) {
            if read.text.trim().is_empty() {
                continue;
            }
            let read = match outer {
                Some(outer) => read.within(outer),
                None => read,
            };
            let inner = (language == "shellscript" && depth + 1 < DEPTH).then(|| read.clone());
            let Some(left) = found.left.checked_sub(read.text.len()) else {
                found.left = 0;
                return;
            };
            found.left = left;
            found.scripts.push(Script { language, read });
            if let Some(inner) = inner {
                scan(&inner.text, Some(&inner), depth + 1, found);
            }
        }
    }
}

fn scripts(command: &Command, source: &str) -> Vec<(&'static str, Mapped)> {
    let mut found = Vec::new();
    let Some((name, args)) = programs::called(source, &command.words) else {
        return found;
    };
    let mut input = None;
    if let Some(interpreter) = programs::for_arguments(&name, args) {
        let (given, reads) = programs::arguments(&interpreter, &name, args);
        for (word, start) in given {
            if word.mapped {
                let read = Mapped {
                    text: word.read.text[start..].to_owned(),
                    spans: word.read.spans[start..].to_vec(),
                };
                found.push((interpreter.language, read));
            }
        }
        input = reads.then_some(interpreter.language);
    }
    let file = match name.as_str() {
        "cat" => command.written.as_deref(),
        "tee" => (args.iter())
            .map(words::Word::value)
            .find(|word| !word.starts_with('-')),
        _ => None,
    };
    let written = file.and_then(language_of_file);
    for redirect in &command.redirects {
        match redirect {
            Redirect::Line { input: true, word } => {
                if let Some(language) = input.filter(|_| word.mapped) {
                    found.push((language, word.read.clone()));
                }
            }
            Redirect::Line { .. } => {}
            Redirect::Heredoc(heredoc) => {
                let piped = heredoc.input.then(|| input.or(written)).flatten();
                if let Some(language) = piped.or_else(|| language_of(&heredoc.delimiter)) {
                    // The line break before the delimiter is the body's.
                    found.push((language, Mapped::slice(source, heredoc.body.clone())));
                }
            }
        }
    }
    found
}

/// The language a heredoc's delimiter names.
fn language_of(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "py" | "python" => "python",
        "js" | "javascript" => "javascript",
        "ts" | "typescript" => "typescript",
        "sql" => "sql",
        "json" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "sh" | "bash" | "shell" => "shellscript",
        "rb" | "ruby" => "ruby",
        "html" => "html",
        "css" => "css",
        "md" | "markdown" => "markdown",
        "xml" => "xml",
        "diff" | "patch" => "diff",
        _ => return None,
    })
}

/// The language of a file, as the web app's `getFiletypeFromFileName` names it: the table is its
/// own, written by `tests/upstream/inline-scripts.mjs`.
fn language_of_file(path: &str) -> Option<&'static str> {
    let named = |name: &str| {
        let table = include_str!("inline_scripts/endings.txt");
        let of = |key: &str| {
            (table.lines())
                .filter_map(|line| line.split_once(' '))
                .find_map(|(ending, language)| (ending == key).then_some(language))
        };
        // Two endings (`blade.php`), from the first dot that leaves two; else the last one.
        let two = (name.match_indices('.'))
            .map(|(at, _)| &name[at + 1..])
            .find(|rest| {
                !rest.contains(['/', '\\'])
                    && (rest.match_indices('.')).any(|(at, _)| at > 0 && at + 1 < rest.len())
            });
        of(name)
            .or_else(|| two.and_then(of))
            .or_else(|| name.rsplit_once('.').and_then(|(_, last)| of(last)))
    };
    named(path).or_else(|| named(path.rsplit(['/', '\\']).next()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn scripts_are_found_where_the_web_app_finds_them() {
        let expected = include_str!("../tests/upstream/expected/inline-scripts.json");
        let expected: Value = serde_json::from_str(expected).unwrap();
        let cases = expected["same"].as_array().unwrap();
        assert!(cases.len() > 100);
        let mut wrong = Vec::new();
        for case in cases {
            let command = case["command"].as_str().unwrap();
            let found: Vec<Value> = (inline_scripts(command).iter())
                .map(|script| {
                    let at: Vec<Range<usize>> = (script.text().char_indices())
                        .map(|(at, c)| script.place(at..at + c.len_utf8()))
                        .collect();
                    let at: Vec<_> = at.iter().map(|at| [at.start, at.end]).collect();
                    json!([script.language, script.text(), at])
                })
                .collect();
            if Value::Array(found.clone()) != case["scripts"] {
                let texts = |of: &[Value]| of.iter().map(|s| s[1].clone()).collect::<Vec<_>>();
                wrong.push(format!(
                    "{command:?}: {:?} for {:?}",
                    texts(&found),
                    texts(case["scripts"].as_array().unwrap())
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        for command in expected["plain"].as_array().unwrap() {
            let command = command.as_str().unwrap();
            assert!(inline_scripts(command).is_empty(), "{command:?}");
        }
    }

    /// Made-up commands that nest or go on without end. Each is answered, and what is found has a
    /// bounded size.
    #[test]
    fn a_broken_or_huge_command_is_answered() {
        let shell = "bash -c 'ls'; ";
        for open in [
            "$(",
            "<(",
            "`",
            "\"$(",
            "$((",
            "$((\"",
            "${x:-",
            "(",
            "$(case x in ",
            "#",
        ] {
            for command in [open.repeat(100_000), format!("{shell}echo {open}")] {
                let _ = inline_scripts(&command);
            }
        }
        let deep = |levels: usize| {
            let (open, close) = ("echo $(".repeat(levels), ")".repeat(levels));
            inline_scripts(&format!("{open}{shell}{close}")).len()
        };
        assert_eq!((deep(200), deep(100_000)), (1, 0));
        let long = format!("{}{}", "do ".repeat(20_000), "case ".repeat(20_000));
        assert!(inline_scripts(&long).is_empty());
        let many = "echo $(bash -c 'bash -c \"bash -c x\"')\n".repeat(5_000);
        assert_eq!(inline_scripts(&many).len(), 15_000);
        assert!(inline_scripts(&shell.repeat(30_000)).is_empty());
    }
}
