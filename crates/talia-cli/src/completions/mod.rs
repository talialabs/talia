//! `--completions <shell>`: a script that completes `talia`'s commands, as
//! upstream's `effect/cli` writes them (`cli/internal/completions/*.js`), for
//! the parts of a command talia has: no paths, variadic arguments, optional
//! values or negations other than `--no-…`.

mod bash;
mod fish;
mod powershell;
mod zsh;

use serde::Deserialize;

use crate::spec::{Kind, Spec};

/// The program's name.
const NAME: &str = "talia";

pub(crate) const SHELLS: &[(&str, Shell)] = &[
    ("bash", Shell::Bash),
    ("zsh", Shell::Zsh),
    ("fish", Shell::Fish),
    ("powershell", Shell::Powershell),
    ("sh", Shell::Bash),
    ("pwsh", Shell::Powershell),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shell {
    Bash,
    Zsh,
    Fish,
    Powershell,
}

/// What a completion script needs of a command.
#[derive(Debug, Deserialize)]
pub(crate) struct Command {
    pub name: String,
    pub description: Option<String>,
    pub flags: Vec<Flag>,
    pub arguments: Vec<Argument>,
    pub subcommands: Vec<Command>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Flag {
    pub name: String,
    pub aliases: Vec<String>,
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub kind: Type,
    pub repeatable: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Argument {
    pub name: String,
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub kind: Type,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "_tag")]
pub(crate) enum Type {
    Boolean,
    Int,
    String,
    Choice { values: Vec<String> },
}

impl Flag {
    /// Its names as they are typed, without the negation.
    fn forms(&self) -> Vec<String> {
        let aliases = self.aliases.iter().map(|alias| {
            let dashes = if alias.len() == 1 { "-" } else { "--" };
            format!("{dashes}{alias}")
        });
        std::iter::once(format!("--{}", self.name))
            .chain(aliases)
            .collect()
    }

    /// The `no-…` that turns a switch off.
    fn negation(&self) -> Option<String> {
        (self.kind == Type::Boolean).then(|| format!("no-{}", self.name))
    }

    fn takes_value(&self) -> bool {
        self.kind != Type::Boolean
    }

    /// Its names and its negation.
    fn words(&self) -> Vec<String> {
        let mut words = self.forms();
        words.extend(self.negation().map(|negation| format!("--{negation}")));
        words
    }
}

/// `spec` and everything under it.
pub(crate) fn command(spec: &Spec) -> Command {
    let choice = |words: &[&str]| Type::Choice {
        values: words.iter().map(|word| (*word).to_owned()).collect(),
    };
    let kind = |kind: Kind| match kind {
        Kind::Switch => Type::Boolean,
        Kind::Count | Kind::Positive | Kind::Page => Type::Int,
        Kind::Choice(words) => choice(words),
        Kind::Access => choice(crate::spec::ACCESS),
        Kind::Text | Kind::Duration | Kind::Day => Type::String,
    };
    Command {
        name: spec.name.to_owned(),
        description: Some(spec.description.to_owned()),
        flags: spec
            .flags
            .iter()
            .map(|flag| Flag {
                name: flag.name.to_owned(),
                aliases: crate::spec::aliases(flag.name).map(str::to_owned).collect(),
                description: Some(flag.description.to_owned()),
                kind: kind(flag.kind),
                repeatable: crate::spec::repeatable(flag.name),
            })
            .collect(),
        arguments: spec
            .arguments
            .iter()
            .map(|argument| Argument {
                name: argument.name.to_owned(),
                description: Some(argument.description.to_owned()),
                kind: Type::String,
            })
            .collect(),
        subcommands: spec.commands.iter().map(command).collect(),
    }
}

pub(crate) fn script(shell: Shell, root: &Command) -> String {
    match shell {
        Shell::Bash => bash::script(NAME, root),
        Shell::Zsh => zsh::script(NAME, root),
        Shell::Fish => fish::script(NAME, root),
        Shell::Powershell => powershell::script(NAME, root),
    }
}

/// What may not be part of a shell function's name becomes `_`.
fn identifier(name: &str) -> String {
    name.replace(|c: char| !(c.is_ascii_alphanumeric() || c == '_'), "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_shell_gets_what_upstreams_generator_prints() {
        let tree = include_str!("../../tests/fixtures/completions/tree.json");
        let tree: Command = serde_json::from_str(tree).expect("the tree");
        let printed = [
            (
                Shell::Bash,
                include_str!("../../tests/fixtures/completions/bash.txt"),
            ),
            (
                Shell::Zsh,
                include_str!("../../tests/fixtures/completions/zsh.txt"),
            ),
            (
                Shell::Fish,
                include_str!("../../tests/fixtures/completions/fish.txt"),
            ),
            (
                Shell::Powershell,
                include_str!("../../tests/fixtures/completions/powershell.txt"),
            ),
        ];
        for (shell, upstreams) in printed {
            let ours = script(shell, &tree);
            // The first line that differs says more than two whole scripts.
            let differs = ours.lines().zip(upstreams.lines()).find(|(a, b)| a != b);
            assert_eq!(differs, None, "{shell:?}");
            assert_eq!(ours, upstreams, "{shell:?}");
        }
    }
}
