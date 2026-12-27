//! How a command line is read, and what `--help` and a wrong line print: as
//! upstream's `effect/cli` does, for the parts its commands use.

use std::fmt::Write as _;

use crate::completions::{SHELLS, Shell};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    /// An integer of 0 or more.
    Count,
    /// An integer of 1 or more.
    Positive,
    /// `30m` or `15 minutes`.
    Duration,
    /// A calendar day, `2026-02-28`.
    Day,
    /// What a link's agents may do: `AuthMcpClientAccess`.
    Access,
    Switch,
    /// An integer from 1 to 500, the size of a page.
    Page,
    /// One of these words.
    Choice(&'static [&'static str]),
}

impl Kind {
    fn shown(self) -> &'static str {
        match self {
            Self::Text | Self::Duration | Self::Day => " string",
            Self::Count | Self::Positive | Self::Page => " integer",
            Self::Access | Self::Choice(_) => " choice",
            Self::Switch => "",
        }
    }
}

#[derive(Debug)]
pub(crate) struct Flag {
    pub name: &'static str,
    pub kind: Kind,
    pub description: &'static str,
}

#[derive(Debug)]
pub(crate) struct Positional {
    pub name: &'static str,
    pub description: &'static str,
    pub optional: bool,
}

/// A command: a group of commands, or one that runs.
#[derive(Debug)]
pub(crate) struct Spec {
    pub name: &'static str,
    pub description: &'static str,
    pub arguments: &'static [Positional],
    pub flags: &'static [Flag],
    pub commands: &'static [Spec],
    /// Flags that must be given.
    pub required: &'static [&'static str],
}

/// What a line that runs a command said.
#[derive(Debug)]
pub(crate) struct Line {
    /// The command's names, without the program's.
    pub path: Vec<&'static str>,
    /// Flags in the order given; a switch has `true` or `false`.
    values: Vec<(&'static str, String)>,
    pub arguments: Vec<String>,
    pub log_level: Option<String>,
}

impl Line {
    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .rfind(|(known, _)| *known == name)
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.values
            .iter()
            .filter(move |(known, _)| *known == name)
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn switch(&self, name: &str) -> bool {
        self.get(name) == Some("true")
    }

    /// An argument by its place. The parser has checked that it is there.
    pub(crate) fn argument(&self, index: usize) -> &str {
        self.arguments.get(index).map_or("", String::as_str)
    }
}

#[derive(Debug)]
pub(crate) enum Read {
    Run(Line),
    /// Print the completion script of a shell (`--completions`).
    Completions(Shell),
    /// Print this and succeed.
    Help(String),
    /// Print the help to stdout and the error to stderr, and fail.
    Wrong {
        help: String,
        error: String,
    },
}

const GLOBAL_FLAGS: &[(&str, &str)] = &[
    ("--help, -h", "Show help information"),
    ("--version, -v", "Show version information"),
    ("--wizard", "Start wizard mode for a command"),
    (
        "--completions <bash|zsh|fish|powershell|sh|pwsh>",
        "Print shell completion script (choices: bash, zsh, fish, powershell, sh, pwsh)",
    ),
    (
        "--log-level <all|trace|debug|info|warn|warning|error|fatal|none>",
        "Sets the minimum log level (choices: all, trace, debug, info, warn, warning, error, fatal, none)",
    ),
];

pub(crate) const ACCESS: &[&str] = &[
    "read-only",
    "approval-required",
    "auto-accept-edits",
    "auto",
    "full-access",
];

const LEVELS: &[&str] = &[
    "all", "trace", "debug", "info", "warn", "warning", "error", "fatal", "none",
];

/// Rows of two columns, the second four after the longest of the first.
fn columns<T: std::fmt::Display>(out: &mut String, title: &str, rows: &[(String, T)]) {
    let width = rows.iter().map(|(left, _)| left.len()).max().unwrap_or(0) + 4;
    let _ = writeln!(out, "\n{title}");
    for (left, right) in rows {
        let _ = writeln!(out, "  {left:<width$}{right}");
    }
}

/// The `--help` of the last of `path`.
fn help(program: &str, path: &[&Spec]) -> String {
    let Some(spec) = path.last() else {
        return String::new();
    };
    let mut usage = program.to_owned();
    for part in path.iter().skip(1) {
        usage.push(' ');
        usage.push_str(part.name);
    }
    if spec.commands.is_empty() {
        usage.push_str(" [flags]");
        for argument in spec.arguments {
            let _ = if argument.optional {
                write!(usage, " [<{}>]", argument.name)
            } else {
                write!(usage, " <{}>", argument.name)
            };
        }
    } else {
        usage.push_str(" <subcommand> [flags]");
    }
    let mut out = format!("DESCRIPTION\n  {}\n\nUSAGE\n  {usage}\n", spec.description);
    if !spec.arguments.is_empty() {
        let rows: Vec<_> = spec
            .arguments
            .iter()
            .map(|argument| {
                let optional = if argument.optional { " (optional)" } else { "" };
                (
                    format!("{} string", argument.name),
                    format!("{}{optional}", argument.description),
                )
            })
            .collect();
        columns(&mut out, "ARGUMENTS", &rows);
    }
    if !spec.flags.is_empty() {
        let rows: Vec<_> = spec
            .flags
            .iter()
            .map(|flag| {
                // The words of `Kind::Access` are in its description.
                let choices = match flag.kind {
                    Kind::Choice(words) => format!(" (choices: {})", words.join(", ")),
                    _ => String::new(),
                };
                (
                    format!("--{}{}", flag.name, flag.kind.shown()),
                    format!("{}{choices}", flag.description),
                )
            })
            .collect();
        columns(&mut out, "FLAGS", &rows);
    }
    let rows: Vec<_> = GLOBAL_FLAGS
        .iter()
        .map(|(name, about)| ((*name).to_owned(), *about))
        .collect();
    columns(&mut out, "GLOBAL FLAGS", &rows);
    if !spec.commands.is_empty() {
        let rows: Vec<_> = spec
            .commands
            .iter()
            .map(|command| (command.name.to_owned(), command.description))
            .collect();
        columns(&mut out, "SUBCOMMANDS", &rows);
    }
    out
}

/// How many single-letter changes make `a` into `b`.
pub(crate) fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, left) in a.chars().enumerate() {
        let mut previous = row.first().copied().unwrap_or(0);
        if let Some(first) = row.first_mut() {
            *first = i + 1;
        }
        for (j, right) in b.iter().enumerate() {
            let above = row.get(j + 1).copied().unwrap_or(usize::MAX);
            let before = row.get(j).copied().unwrap_or(usize::MAX);
            let cost = usize::from(left != *right);
            let next = (previous + cost).min(above + 1).min(before + 1);
            previous = above;
            if let Some(cell) = row.get_mut(j + 1) {
                *cell = next;
            }
        }
    }
    row.last().copied().unwrap_or(0)
}

fn suggestion(wrong: &str, known: impl Iterator<Item = String>) -> String {
    let near: Vec<String> = known
        .filter(|name| distance(wrong, name) <= 2)
        .map(|name| format!("    {name}\n"))
        .collect();
    if near.is_empty() {
        return String::new();
    }
    format!("\n\n  Did you mean this?\n{}", near.concat().trim_end())
}

/// The flags that may be given more than once. Upstream takes each other once.
const REPEATED: &[&str] = &["scope", "option", "track", "url"];

pub(crate) fn repeatable(name: &str) -> bool {
    REPEATED.contains(&name)
}

/// The other names of a flag.
pub(crate) fn aliases(name: &str) -> impl Iterator<Item = &'static str> {
    let other = (name == "log-websocket-events").then_some("log-ws-events");
    other.into_iter()
}

/// Effect's words for booleans.
pub(crate) fn boolean(value: &str) -> Option<&'static str> {
    match value {
        "true" | "yes" | "on" | "1" | "y" => Some("true"),
        "false" | "no" | "off" | "0" | "n" => Some("false"),
        _ => None,
    }
}

pub(crate) fn check(flag: &Flag, value: String) -> Result<String, String> {
    let wrong = |expected: &str| {
        Err(format!(
            "Invalid value for flag --{}: \"{value}\". {expected}",
            flag.name
        ))
    };
    match flag.kind {
        Kind::Text => Ok(value),
        Kind::Access => match ACCESS.contains(&value.as_str()) {
            true => Ok(value),
            false => wrong(&format!("Expected: \"{}\"", ACCESS.join("\" | \""))),
        },
        Kind::Day => {
            let shaped = value.len() == 10
                && value.bytes().enumerate().all(|(at, byte)| match at {
                    4 | 7 => byte == b'-',
                    _ => byte.is_ascii_digit(),
                });
            if !shaped {
                return wrong(
                    "Expected: Schema validation failed: Expected a string matching the RegExp \
                     ^\\d{4}-\\d{2}-\\d{2}$",
                );
            }
            let midnight = format!("{value}T00:00:00Z");
            match talia_prims::DateTimeUtc::parse(&midnight) {
                Some(day) if day.format_iso_date() == value => Ok(value),
                _ => wrong(
                    "Expected: Schema validation failed: Expected a valid calendar date \
                     (YYYY-MM-DD).",
                ),
            }
        }
        Kind::Duration => match crate::trace::duration(&value) {
            Some(_) => Ok(value),
            None => wrong(
                "Expected: Schema validation failed: Invalid duration. Use values like 5m, 1h, \
                 30d, or 15 minutes.",
            ),
        },
        Kind::Positive => match value.trim().parse::<i64>() {
            Ok(number) if number > 0 => Ok(value),
            Ok(_) => wrong(
                "Expected: Schema validation failed: Expected a value greater than or equal to 1",
            ),
            Err(_) => wrong("Expected a string representing a finite number"),
        },
        Kind::Page => match value.trim().parse::<i64>() {
            Ok(1..=500) => Ok(value),
            Ok(_) => {
                wrong("Expected: Schema validation failed: Expected a value between 1 and 500")
            }
            Err(_) => wrong("Expected a string representing a finite number"),
        },
        Kind::Choice(words) if words.contains(&value.as_str()) => Ok(value),
        Kind::Choice(words) => {
            let words: Vec<_> = words.iter().map(|word| format!("\"{word}\"")).collect();
            wrong(&format!("Expected: {}", words.join(" | ")))
        }
        Kind::Switch => match boolean(&value) {
            Some(known) => Ok(known.to_owned()),
            None => wrong(
                "Expected \"true\" | \"yes\" | \"on\" | \"1\" | \"y\" | \"false\" | \"no\" | \"off\" | \"0\" | \"n\"",
            ),
        },
        Kind::Count => match value.trim().parse::<i64>() {
            Ok(number) if number >= 0 => Ok(value),
            Ok(_) => wrong(
                "Expected: Schema validation failed: Expected a value greater than or equal to 0",
            ),
            Err(_) => wrong("Expected a string representing a finite number"),
        },
    }
}

/// Whether upstream's lexer reads the word as a value and not as a flag: `-`,
/// `--=…`, a negative number, or one that does not start with a dash.
fn is_value(word: &str) -> bool {
    let Some(rest) = word.strip_prefix('-') else {
        return true;
    };
    let number = rest.starts_with(|c: char| c.is_ascii_digit() || c == '.');
    rest.is_empty() || rest.starts_with("-=") || number && rest.parse::<f64>().is_ok()
}

/// `--completions <shell>`, wherever it stands before `--`: it goes before
/// whatever else is on the line, right or wrong.
fn completions(arguments: &[String]) -> Option<Result<Shell, String>> {
    let shells: Vec<&str> = SHELLS.iter().map(|(name, _)| *name).collect();
    let mut words = arguments.iter().take_while(|word| *word != "--");
    let value = loop {
        let word = words.next()?;
        if word == "--completions" {
            break words.next().map(String::as_str);
        }
        if let Some(value) = word.strip_prefix("--completions=") {
            break Some(value);
        }
    };
    Some(match value {
        None => Err(format!(
            "Missing value for flag --completions. Expected: {}",
            shells.join(" | ")
        )),
        Some(value) => SHELLS
            .iter()
            .find(|(name, _)| *name == value)
            .map(|(_, shell)| *shell)
            .ok_or_else(|| {
                let shells: Vec<String> = shells.iter().map(|s| format!("\"{s}\"")).collect();
                format!(
                    "Invalid value for flag --completions: \"{value}\". Expected: {}",
                    shells.join(" | ")
                )
            }),
    })
}

/// Reads `arguments`, the words after the program's name, against `root`.
pub(crate) fn read(program: &str, root: &'static Spec, arguments: &[String]) -> Read {
    match completions(arguments) {
        Some(Ok(shell)) => return Read::Completions(shell),
        Some(Err(error)) => {
            let help = help(program, &[root]);
            return Read::Wrong { help, error };
        }
        None => {}
    }
    let mut path: Vec<&'static Spec> = vec![root];
    let mut line = Line {
        path: Vec::new(),
        values: Vec::new(),
        arguments: Vec::new(),
        log_level: None,
    };
    let mut errors: Vec<String> = Vec::new();
    let mut wants_help = false;
    let mut only_arguments = false;
    let mut words = arguments.iter().peekable();
    while let Some(word) = words.next() {
        let spec = path.last().copied().unwrap_or(root);
        if !only_arguments && word == "--" {
            only_arguments = true;
        } else if !only_arguments && (word == "-h" || word == "--help") {
            wants_help = true;
        } else if !only_arguments && (word == "--no-wizard" || word.starts_with("--wizard")) {
            // The program has asked its questions before it reads the line.
            words.next_if(|next| word == "--wizard" && boolean(next).is_some());
        } else if let Some(option) = word.strip_prefix("--").filter(|_| !only_arguments) {
            let (name, inline) = match option.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (option, None),
            };
            if name == "log-level" {
                match inline.or_else(|| words.next().cloned()) {
                    Some(level) if LEVELS.contains(&level.as_str()) => line.log_level = Some(level),
                    Some(level) => errors.push(format!(
                        "Invalid value for flag --log-level: \"{level}\". Expected: {}",
                        LEVELS.join(" | ")
                    )),
                    None => errors.push("Missing value for flag --log-level.".to_owned()),
                }
                continue;
            }
            let negated = name.strip_prefix("no-").and_then(|name| {
                spec.flags
                    .iter()
                    .find(|flag| flag.name == name && flag.kind == Kind::Switch)
            });
            let found = spec.flags.iter().find(|flag| flag.name == name);
            let Some(flag) = found.or(negated) else {
                let known = spec
                    .flags
                    .iter()
                    .map(|flag| format!("--{}", flag.name))
                    .chain(["--help".to_owned(), "--version".to_owned()]);
                let mut usage = program.to_owned();
                for part in path.iter().skip(1) {
                    usage = format!("{usage} {}", part.name);
                }
                errors.push(format!(
                    "Unrecognized flag: --{name} in command {usage}{}",
                    suggestion(&format!("--{name}"), known)
                ));
                continue;
            };
            let value = if found.is_none() {
                Some("false".to_owned())
            } else if flag.kind == Kind::Switch {
                // A word that reads as a boolean belongs to the switch.
                inline
                    .or_else(|| words.next_if(|next| boolean(next).is_some()).cloned())
                    .or_else(|| Some("true".to_owned()))
            } else {
                inline.or_else(|| words.next_if(|next| is_value(next)).cloned())
            };
            match value.map(|value| check(flag, value)) {
                Some(Ok(value)) => line.values.push((flag.name, value)),
                Some(Err(error)) => errors.push(error),
                None => {
                    let expected = match flag.kind {
                        Kind::Choice(words) => format!(" {}", words.join(" | ")),
                        Kind::Access => format!(" {}", ACCESS.join(" | ")),
                        kind => kind.shown().to_owned(),
                    };
                    errors.push(format!(
                        "Missing value for flag --{}. Expected:{expected}",
                        flag.name
                    ));
                }
            }
        } else if !spec.commands.is_empty() {
            match spec.commands.iter().find(|command| command.name == word) {
                Some(command) => path.push(command),
                None => {
                    let mut usage = program.to_owned();
                    for part in path.iter().skip(1) {
                        usage = format!("{usage} {}", part.name);
                    }
                    let known = spec.commands.iter().map(|command| command.name.to_owned());
                    errors.push(format!(
                        "Unknown subcommand \"{word}\" for \"{usage}\"{}",
                        suggestion(word, known)
                    ));
                    break;
                }
            }
        } else if line.arguments.len() < spec.arguments.len() {
            line.arguments.push(word.clone());
        } else {
            errors.push(format!("Unexpected positional argument: \"{word}\""));
        }
    }
    let spec = path.last().copied().unwrap_or(root);
    for flag in spec.flags {
        let given = line.all(flag.name).count();
        if given > 1 && !REPEATED.contains(&flag.name) {
            errors.push(format!(
                "Invalid value for flag --{}: \"{given} occurrences\". Expected: at most 1 value",
                flag.name
            ));
        }
    }
    let text = help(program, &path);
    if wants_help {
        return Read::Help(text);
    }
    if errors.is_empty()
        && let Some(missing) = spec.arguments.get(line.arguments.len())
        && !missing.optional
    {
        errors.push(format!("Missing required argument: {}", missing.name));
    }
    if errors.is_empty()
        && let Some(missing) = spec.required.iter().find(|name| line.get(name).is_none())
    {
        errors.push(format!("Missing required flag: --{missing}"));
    }
    if let Some(error) = errors.into_iter().next() {
        return Read::Wrong { help: text, error };
    }
    // A group only has subcommands; one with required flags also runs itself.
    if !spec.commands.is_empty() && spec.required.is_empty() {
        return Read::Help(text);
    }
    line.path = path.iter().skip(1).map(|spec| spec.name).collect();
    Read::Run(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completions_go_before_whatever_else_the_line_says() {
        let words =
            |typed: &str| -> Vec<String> { typed.split_whitespace().map(str::to_owned).collect() };
        for typed in ["--completions sh", "nope --wrong --completions=sh --help"] {
            assert_eq!(completions(&words(typed)), Some(Ok(Shell::Bash)), "{typed}");
        }
        assert_eq!(completions(&words("show -- --completions sh")), None);
        assert_eq!(
            completions(&words("--completions tcsh")),
            Some(Err("Invalid value for flag --completions: \"tcsh\". Expected: \"bash\" | \"zsh\" | \"fish\" | \"powershell\" | \"sh\" | \"pwsh\"".to_owned()))
        );
        assert_eq!(
            completions(&words("--completions")),
            Some(Err(
                "Missing value for flag --completions. Expected: bash | zsh | fish | powershell | sh | pwsh"
                    .to_owned()
            ))
        );
    }

    const LEAF: Spec = Spec {
        name: "show",
        description: "Show it.",
        arguments: &[Positional {
            name: "thread",
            description: "Thread id.",
            optional: false,
        }],
        flags: &[
            Flag {
                name: "json",
                kind: Kind::Switch,
                description: "Print JSON.",
            },
            Flag {
                name: "messages",
                kind: Kind::Count,
                description: "How many.",
            },
        ],
        commands: &[],
        required: &[],
    };
    const ROOT: Spec = Spec {
        name: "",
        description: "",
        arguments: &[],
        flags: &[],
        commands: &[LEAF],
        required: &[],
    };

    fn line(words: &str) -> Read {
        let words: Vec<String> = words.split_whitespace().map(str::to_owned).collect();
        read("talia", &ROOT, &words)
    }

    fn error(words: &str) -> String {
        match line(words) {
            Read::Wrong { error, .. } => error,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn switches_take_a_word_that_is_a_boolean() {
        for (words, json) in [
            ("show a --json", true),
            ("show --json false a", false),
            ("show --no-json a", false),
            ("show --json=yes a", true),
        ] {
            let Read::Run(line) = line(words) else {
                panic!("{words}");
            };
            assert_eq!(line.switch("json"), json, "{words}");
            assert_eq!(line.argument(0), "a", "{words}");
        }
    }

    #[test]
    fn a_flag_is_taken_once_as_upstream_takes_it() {
        for (words, flag) in [
            ("show a --messages 5 --messages 30", "messages"),
            ("show a --json --no-json", "json"),
        ] {
            assert_eq!(
                error(words),
                format!(
                    "Invalid value for flag --{flag}: \"2 occurrences\". Expected: at most 1 value"
                )
            );
        }
    }

    #[test]
    fn wrong_lines_say_what_upstream_says() {
        assert_eq!(error("show"), "Missing required argument: thread");
        assert_eq!(error("show a b"), "Unexpected positional argument: \"b\"");
        assert_eq!(
            error("show a --jsom"),
            "Unrecognized flag: --jsom in command talia show\n\n  Did you mean this?\n    --json"
        );
        assert_eq!(
            error("show a --messages abc"),
            "Invalid value for flag --messages: \"abc\". Expected a string representing a finite number"
        );
        assert_eq!(
            error("shaw a"),
            "Unknown subcommand \"shaw\" for \"talia\"\n\n  Did you mean this?\n    show"
        );
    }
}
