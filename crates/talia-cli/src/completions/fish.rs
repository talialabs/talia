//! `completions/fish.js`.

use super::{Command, Flag, Type};

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\'', "\\'")
}

fn choice(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if !(c.is_ascii_alphanumeric() || "_.,/@%+-".contains(c)) {
            out.push('\\');
        }
        out.push(c);
    }
    escape(&out)
}

/// When the commands and flags of a command are offered.
fn condition(parents: &[&str], below: &[&str]) -> String {
    if parents.is_empty() {
        return if below.is_empty() {
            String::new()
        } else {
            "__fish_use_subcommand".to_owned()
        };
    }
    let seen: Vec<String> = parents
        .iter()
        .map(|parent| format!("__fish_seen_subcommand_from {parent}"))
        .collect();
    let seen = seen.join("; and ");
    if below.is_empty() {
        seen
    } else {
        format!(
            "{seen}; and not __fish_seen_subcommand_from {}",
            below.join(" ")
        )
    }
}

fn not_used(flag: &Flag) -> String {
    let mut words = Vec::new();
    let short = flag.aliases.iter().filter(|alias| alias.len() == 1);
    words.extend(short.map(|alias| format!("-s {alias}")));
    words.push(flag.name.clone());
    words.extend(flag.aliases.iter().filter(|alias| alias.len() > 1).cloned());
    words.extend(flag.negation());
    format!("not __fish_contains_opt {}", words.join(" "))
}

/// [`not_used`], or its value is being typed.
fn value_not_used(flag: &Flag) -> String {
    format!(
        "begin; {}; or contains -- (commandline -poc)[-1] {}; end",
        not_used(flag),
        flag.forms().join(" ")
    )
}

fn completion_args(flag: &Flag) -> Vec<String> {
    let mut args = vec![format!("-l {}", flag.name)];
    for alias in &flag.aliases {
        let kind = if alias.len() == 1 { 's' } else { 'l' };
        args.push(format!("-{kind} {alias}"));
    }
    if let Some(about) = flag.description.as_deref().filter(|text| !text.is_empty()) {
        args.push(format!("-d '{}'", escape(about)));
    }
    match &flag.kind {
        Type::Boolean => {}
        Type::Choice { values } => {
            let values: Vec<String> = values.iter().map(|value| choice(value)).collect();
            args.push(format!("-r -f -a '{}'", values.join(" ")));
        }
        Type::Int | Type::String => args.push("-r -f".to_owned()),
    }
    args
}

/// One `complete` line: the name, the condition if there is one, and `rest`.
fn complete(name: &str, condition: &str, rest: &[String]) -> String {
    let mut parts = vec![format!("complete -c {name}")];
    if !condition.is_empty() {
        parts.push(format!("-n '{condition}'"));
    }
    parts.extend_from_slice(rest);
    parts.join(" ")
}

fn completions(name: &str, command: &Command, parents: &[&str], lines: &mut Vec<String>) {
    let below: Vec<&str> = command
        .subcommands
        .iter()
        .map(|sub| sub.name.as_str())
        .collect();
    let active = condition(parents, &below);
    let described = |text: Option<&str>| {
        text.filter(|text| !text.is_empty())
            .map(|text| format!("-d '{}'", escape(text)))
    };
    lines.push(complete(name, &active, &["-f".to_owned()]));
    for sub in &command.subcommands {
        let mut rest = vec![format!("-f -a '{}'", escape(&sub.name))];
        rest.extend(described(sub.description.as_deref()));
        lines.push(complete(name, &active, &rest));
    }
    for flag in &command.flags {
        let once = if flag.repeatable {
            String::new()
        } else if flag.takes_value() {
            value_not_used(flag)
        } else {
            not_used(flag)
        };
        let conditions: Vec<&str> = [active.as_str(), once.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect();
        let conditions = conditions.join("; and ");
        lines.push(complete(name, &conditions, &completion_args(flag)));
        if let Some(negation) = flag.negation() {
            let mut rest = vec![format!("-l {negation}")];
            let disable = flag
                .description
                .as_ref()
                .map(|_| format!("Disable {}", flag.name));
            rest.extend(described(disable.as_deref()));
            lines.push(complete(name, &conditions, &rest));
        }
    }
    // Fish shows `-l` entries only once a `-` is typed.
    let no_dash = "not string match -q -- \"-*\" (commandline -ct)";
    let bare = if active.is_empty() {
        no_dash.to_owned()
    } else {
        format!("{active}; and {no_dash}")
    };
    for flag in &command.flags {
        let conditions = if flag.repeatable {
            bare.clone()
        } else {
            format!("{bare}; and {}", not_used(flag))
        };
        let mut rest = vec![format!("-f -a '--{}'", flag.name)];
        rest.extend(described(flag.description.as_deref()));
        lines.push(complete(name, &conditions, &rest));
        if let Some(negation) = flag.negation() {
            let mut rest = vec![format!("-f -a '--{negation}'")];
            let disable = flag
                .description
                .as_ref()
                .map(|_| format!("Disable {}", flag.name));
            rest.extend(described(disable.as_deref()));
            lines.push(complete(name, &conditions, &rest));
        }
    }
    for argument in &command.arguments {
        if let Type::Choice { values } = &argument.kind {
            let values: Vec<String> = values.iter().map(|value| choice(value)).collect();
            let mut rest = vec![format!("-r -f -a '{}'", values.join(" "))];
            rest.extend(described(argument.description.as_deref()));
            lines.push(complete(name, &active, &rest));
        }
    }
    for sub in &command.subcommands {
        let path: Vec<&str> = parents.iter().copied().chain([sub.name.as_str()]).collect();
        completions(name, sub, &path, lines);
    }
}

pub(super) fn script(name: &str, root: &Command) -> String {
    let mut lines = vec![
        format!("###-begin-{name}-completions-###"),
        "#".to_owned(),
        "# Static completion script for Fish".to_owned(),
        "#".to_owned(),
        "# Installation:".to_owned(),
        format!("#   {name} --completions fish > ~/.config/fish/completions/{name}.fish"),
        "#".to_owned(),
        String::new(),
    ];
    completions(name, root, &[], &mut lines);
    lines.push(String::new());
    lines.push(format!("###-end-{name}-completions-###"));
    lines.join("\n")
}
