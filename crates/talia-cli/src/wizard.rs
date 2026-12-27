//! `--wizard`: a command built by questions (`cli/internal/wizard.js`). Upstream
//! draws menus on the terminal; here each question takes a line, and a choice
//! its number or its word. Flags, arguments, subcommands, what is asked first
//! and the command that comes out are as upstream's.

use std::io::{BufRead, Write};

use crate::commands;
use crate::spec::{self, Flag, Kind, Positional, Spec};

/// The input ended.
struct Left;

struct Wizard<'a> {
    input: &'a mut dyn BufRead,
    out: &'a mut dyn Write,
    /// The command so far, `talia` first.
    words: Vec<String>,
}

fn humanize(name: &str) -> String {
    let words: Vec<&str> = name.split(['-', '_']).filter(|w| !w.is_empty()).collect();
    let text = words.join(" ");
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => name.to_owned(),
    }
}

/// A flag is asked for by its description, when that is short enough.
fn flag_label(flag: &Flag) -> String {
    let about = flag.description.trim();
    let label = if about.encode_utf16().count() <= 32 {
        about.to_owned()
    } else {
        humanize(flag.name)
    };
    format!("{label} (--{})", flag.name)
}

fn shell_word(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_./:@%+=,-".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\"'\"'"))
    }
}

/// The command as a shell takes it, broken after 88 characters.
fn wrapped(words: &[String]) -> String {
    const FIRST: &str = "  $ ";
    const NEXT: &str = "    ";
    let mut lines = String::new();
    let mut line = FIRST.to_owned();
    for word in words.iter().map(|word| shell_word(word)) {
        let space = if line == FIRST || line == NEXT {
            ""
        } else {
            " "
        };
        if line.len() + space.len() + word.len() > 88 && line != FIRST {
            lines.push_str(&line);
            lines.push_str(" \\\n");
            line = format!("{NEXT}{word}");
        } else {
            line.push_str(space);
            line.push_str(&word);
        }
    }
    if line != FIRST {
        lines.push_str(&line);
        lines.push('\n');
    }
    lines
}

impl Wizard<'_> {
    fn say(&mut self, text: &str) {
        let _ = writeln!(self.out, "{text}");
    }

    fn ask(&mut self, question: &str) -> Result<String, Left> {
        let _ = write!(self.out, "? {question} ");
        let _ = self.out.flush();
        let mut line = String::new();
        match self.input.read_line(&mut line) {
            Ok(0) | Err(_) => Err(Left),
            Ok(_) => Ok(line.trim_end_matches(['\n', '\r']).to_owned()),
        }
    }

    fn confirm(&mut self, question: &str, default: bool) -> Result<bool, Left> {
        let keys = if default { "(Y/n)" } else { "(y/N)" };
        loop {
            let answer = self.ask(&format!("{question} {keys}"))?;
            match answer.trim().to_ascii_lowercase().as_str() {
                "" => return Ok(default),
                "y" | "yes" | "t" | "true" => return Ok(true),
                "n" | "no" | "f" | "false" => return Ok(false),
                _ => self.say("Answer y or n."),
            }
        }
    }

    /// The place of one of `choices`, each a word and what it does.
    fn choose(&mut self, question: &str, choices: &[(&str, &str)]) -> Result<usize, Left> {
        let width = choices
            .iter()
            .map(|(word, _)| word.len())
            .max()
            .unwrap_or(0);
        for (n, (word, about)) in choices.iter().enumerate() {
            let line = format!("  {:>2}) {word:<width$}  {about}", n + 1);
            self.say(line.trim_end());
        }
        loop {
            let answer = self.ask(&format!("{question}:"))?;
            let answer = answer.trim();
            let by_number = answer
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .filter(|n| *n < choices.len());
            let found = by_number.or_else(|| choices.iter().position(|(word, _)| *word == answer));
            match found {
                Some(n) => return Ok(n),
                None => self.say("Answer with a number or a word of the list."),
            }
        }
    }

    fn current(&mut self) {
        let block = format!("Current command\n{}", wrapped(&self.words));
        self.say(&block);
    }

    fn value(&mut self, flag: &Flag) -> Result<String, Left> {
        let label = flag_label(flag);
        match flag.kind {
            Kind::Switch => Ok(self.confirm(&label, false)?.to_string()),
            Kind::Access => self.one_of(&label, spec::ACCESS),
            Kind::Choice(words) => self.one_of(&label, words),
            _ => loop {
                let answer = self.ask(&format!("{label}:"))?;
                match spec::check(flag, answer) {
                    Ok(value) => return Ok(value),
                    Err(error) => self.say(&error),
                }
            },
        }
    }

    fn one_of(&mut self, label: &str, words: &[&str]) -> Result<String, Left> {
        let choices: Vec<(&str, &str)> = words.iter().map(|word| (*word, "")).collect();
        let n = self.choose(label, &choices)?;
        Ok(words.get(n).copied().unwrap_or_default().to_owned())
    }

    /// Whether the command that is built takes a switch by its name alone.
    fn has_bare_switches(&self) -> bool {
        let mut words = self.words.iter().skip(1);
        let first = match words.next() {
            Some(level) if level == "--log-level" => words.nth(1),
            first => first,
        };
        first.is_some_and(|first| commands::has_bare_switches(first))
    }

    fn flag(&mut self, command: &str, flag: &Flag, required: bool) -> Result<(), Left> {
        let count = if spec::repeatable(flag.name) {
            loop {
                let answer = self.ask(&format!("{} count (0):", flag_label(flag)))?;
                match answer.trim() {
                    "" => break 0,
                    answer => match answer.parse::<u8>() {
                        Ok(count) => break count,
                        Err(_) => self.say("Answer with a number."),
                    },
                }
            }
        } else if required || self.confirm(&format!("Set {}?", flag_label(flag)), false)? {
            1
        } else {
            0
        };
        for _ in 0..count {
            let value = self.value(flag)?;
            let name = format!("--{}", flag.name);
            if flag.kind == Kind::Switch && self.has_bare_switches() {
                if value == "true" {
                    self.words.push(name);
                } else if command == "up" && ["connect", "lan"].contains(&flag.name) {
                    // Not named, a way stays as it is.
                    self.words.push(format!("--no-{}", flag.name));
                }
            } else if value.len() > 1 && value.starts_with('-') {
                // Inline, or it would be read as a flag.
                self.words.push(format!("{name}={value}"));
            } else {
                self.words.extend([name, value]);
            }
        }
        self.say("");
        Ok(())
    }

    fn argument(&mut self, argument: &Positional) -> Result<(), Left> {
        let label = humanize(argument.name);
        if argument.optional && !self.confirm(&format!("Set {label}?"), false)? {
            self.say("");
            return Ok(());
        }
        let value = self.ask(&format!("{label}:"))?;
        self.words.push(value);
        self.say("");
        Ok(())
    }

    fn section(&mut self, name: &str, what: &str) {
        self.say(&format!("{} · {what}", name.to_uppercase()));
    }

    fn command(&mut self, spec: &Spec, section: &str) -> Result<(), Left> {
        if !spec.commands.is_empty() {
            let commands: Vec<&'static Spec> = spec.commands.iter().collect();
            return self.pick(&commands);
        }
        if !spec.flags.is_empty() {
            self.section(section, "FLAGS");
            for flag in spec.flags {
                self.flag(spec.name, flag, spec.required.contains(&flag.name))?;
            }
            if !spec.arguments.is_empty() {
                self.current();
            }
        }
        if !spec.arguments.is_empty() {
            self.section(section, "ARGUMENTS");
            // Keeps an argument from being read as the value of a switch.
            self.words.push("--".to_owned());
            for argument in spec.arguments {
                self.argument(argument)?;
            }
        }
        Ok(())
    }

    fn pick(&mut self, commands: &[&'static Spec]) -> Result<(), Left> {
        let choices: Vec<(&str, &str)> = commands
            .iter()
            .map(|command| (command.name, command.description))
            .collect();
        let n = self.choose("Command", &choices)?;
        self.say("");
        let Some(child) = commands.get(n) else {
            return Ok(());
        };
        self.words.push(child.name.to_owned());
        if !(child.commands.is_empty() && child.flags.is_empty() && child.arguments.is_empty()) {
            self.current();
        }
        self.command(child, child.name)
    }
}

/// Whether the words ask for the wizard: the last `--wizard` or `--no-wizard`
/// counts, and `--help` goes before it.
pub(crate) fn wanted(arguments: &[String]) -> bool {
    let mut wanted = false;
    let mut words = arguments.iter().take_while(|word| *word != "--").peekable();
    while let Some(word) = words.next() {
        match word.as_str() {
            "-h" | "--help" => return false,
            "--no-wizard" => wanted = false,
            "--wizard" => {
                wanted = match words.peek().and_then(|next| spec::boolean(next)) {
                    Some(value) => value == "true",
                    None => true,
                }
            }
            word => {
                if let Some(value) = word.strip_prefix("--wizard=") {
                    wanted = spec::boolean(value) == Some("true");
                }
            }
        }
    }
    wanted
}

/// Asks for a command: the words to run it with, after the program's name; none
/// when the person leaves or does not want it run. What was typed besides the
/// names of commands and `--log-level` is dropped.
pub(crate) fn run(
    arguments: &[String],
    version: &str,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Option<Vec<String>> {
    let mut wizard = Wizard {
        input,
        out,
        words: vec!["talia".to_owned()],
    };
    let mut level = None;
    let mut path: Vec<&'static Spec> = Vec::new();
    let mut words = arguments.iter().take_while(|word| *word != "--");
    while let Some(word) = words.next() {
        if word == "--log-level" {
            level = words.next().cloned();
        } else if let Some(value) = word.strip_prefix("--log-level=") {
            level = Some(value.to_owned());
        } else {
            let below = match path.last() {
                Some(spec) => spec.commands.iter().find(|command| command.name == word),
                None => commands::top().find(|command| command.name == word),
            };
            path.extend(below);
        }
    }
    if let Some(level) = level {
        wizard.words.extend(["--log-level".to_owned(), level]);
    }
    wizard.say(&format!(
        "talia v{version} · Command wizard\n{}\nBuild a command interactively. Press Ctrl+C to cancel.\n",
        commands::SERVER_ROOT.description
    ));
    wizard
        .words
        .extend(path.iter().map(|spec| spec.name.to_owned()));
    wizard.current();
    let asked = match path.last() {
        Some(spec) => wizard.command(spec, spec.name),
        None => wizard.pick(&commands::top().collect::<Vec<_>>()),
    };
    let ready = asked.and_then(|()| {
        let block = format!("Command ready\n{}", wrapped(&wizard.words));
        wizard.say(&block);
        wizard.confirm("Run this command?", true)
    });
    match ready {
        Ok(true) => {
            wizard.say("");
            Some(wizard.words.split_off(1))
        }
        Ok(false) => None,
        Err(Left) => {
            wizard.say("\nWizard cancelled.");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words the wizard builds from `answers`, one a line, and what it says.
    fn answered(typed: &str, answers: &[&str]) -> (Option<Vec<String>>, String) {
        let typed: Vec<String> = typed.split_whitespace().map(str::to_owned).collect();
        let input: String = answers.iter().map(|line| format!("{line}\n")).collect();
        let mut out = Vec::new();
        let built = run(&typed, "1.2.3", &mut input.as_bytes(), &mut out);
        (built, String::from_utf8(out).expect("UTF-8"))
    }

    #[test]
    fn a_command_is_built_from_the_answers() {
        // Of `thread show`'s flags and argument, only `--json` and the thread.
        let spec = commands::top()
            .find(|command| command.name == "thread")
            .and_then(|thread| thread.commands.iter().find(|c| c.name == "show"))
            .expect("thread show");
        let mut answers: Vec<&str> = Vec::new();
        for flag in spec.flags {
            if flag.name == "json" {
                answers.extend(["y", "y"]);
            } else {
                answers.push("");
            }
        }
        answers.extend(["a thread's id", ""]);
        let (built, said) = answered("thread show --wizard --log-level debug x", &answers);
        let built = built.expect("a command");
        assert_eq!(
            built,
            [
                "--log-level",
                "debug",
                "thread",
                "show",
                "--json",
                "true",
                "--",
                "a thread's id"
            ]
        );
        assert!(said.contains("talia v1.2.3 · Command wizard\n"), "{said}");
        assert!(said.contains("SHOW · FLAGS\n"), "{said}");
        assert!(
            said.contains("Command ready\n  $ talia --log-level debug thread show --json true -- 'a thread'\"'\"'s id'\n"),
            "{said}"
        );
        assert!(
            matches!(
                spec::read("talia", &commands::ROOT, &built),
                spec::Read::Run(_)
            ),
            "{built:?}"
        );
    }

    #[test]
    fn subcommands_are_chosen_and_the_servers_own_are_among_them() {
        let flags = commands::SERVER_ROOT.flags.len();
        // The mode is left out; the port, the next one, is asked until it reads.
        let mut answers = vec!["serve", "", "y", "", "seven", "4000"];
        answers.extend(std::iter::repeat_n("", flags - 2));
        // No cwd, and not run.
        answers.extend(["", "n"]);
        let (built, said) = answered("--wizard", &answers);
        assert_eq!(built, None);
        assert!(
            said.contains("Expected a string representing a finite number"),
            "{said}"
        );
        assert!(
            said.contains("Command ready\n  $ talia serve --port 4000 --\n"),
            "{said}"
        );
        let (built, _) = answered("--wizard", &["service", "status", ""]);
        assert_eq!(built, Some(vec!["service".to_owned(), "status".to_owned()]));
        // Through Talia Connect, no longer in the network, and nothing else named.
        let answers = ["up", "y", "y", "y", "n", "", "", "", ""];
        let (built, said) = answered("--wizard", &answers);
        assert_eq!(built.expect("a command"), ["up", "--connect", "--no-lan"]);
        assert!(said.contains("$ talia up --connect --no-lan\n"), "{said}");
        let (built, _) = answered("connect status --wizard", &["y", "y", "", ""]);
        assert_eq!(built.expect("a command"), ["connect", "status", "--json"]);
    }

    #[test]
    fn a_long_command_is_broken_after_88_characters() {
        let words = ["talia".to_owned(), "a".repeat(78), "b c".to_owned()];
        assert_eq!(
            wrapped(&words),
            format!("  $ talia {} \\\n    'b c'\n", "a".repeat(78))
        );
    }

    #[test]
    fn leaving_runs_nothing() {
        let (built, said) = answered("--wizard", &["thread"]);
        assert_eq!(built, None);
        assert!(said.ends_with("\nWizard cancelled.\n"), "{said}");
    }

    #[test]
    fn the_last_word_about_the_wizard_counts() {
        let wanted = |typed: &str| {
            let typed: Vec<String> = typed.split_whitespace().map(str::to_owned).collect();
            wanted(&typed)
        };
        assert!(wanted("--wizard"));
        assert!(wanted("thread --wizard=true"));
        assert!(!wanted("--wizard false"));
        assert!(!wanted("--wizard --no-wizard"));
        assert!(!wanted("--wizard --help"));
        assert!(!wanted("thread send t -- --wizard"));
    }
}
