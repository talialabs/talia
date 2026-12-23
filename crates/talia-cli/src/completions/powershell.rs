//! `completions/powershell.js`.

use std::fmt::Write as _;

use super::{Command, Flag, Type, identifier};

/// The script block that completes: the same for every tree. The oracle script
/// takes it from upstream's output.
const COMPLETER: &str = include_str!("completer.ps1");

/// A PowerShell string of ASCII; the rest is spelled by code unit, since
/// Windows PowerShell 5.1 reads a script in the machine's code page.
fn quote(text: &str) -> String {
    let mut parts = Vec::new();
    let mut literal = String::new();
    for unit in text.encode_utf16() {
        match u8::try_from(unit) {
            Ok(byte @ 0x20..0x80) => {
                if byte == b'\'' {
                    literal.push('\'');
                }
                literal.push(char::from(byte));
            }
            _ => {
                if !literal.is_empty() || parts.is_empty() {
                    parts.push(format!("'{literal}'"));
                }
                literal.clear();
                parts.push(format!("[char]0x{unit:04X}"));
            }
        }
    }
    if !literal.is_empty() || parts.is_empty() {
        parts.push(format!("'{literal}'"));
    }
    match parts.as_slice() {
        [only] => only.clone(),
        _ => format!("({})", parts.join(" + ")),
    }
}

fn array<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    let items: Vec<String> = items.into_iter().map(quote).collect();
    format!("@({})", items.join(", "))
}

fn described(text: Option<&str>) -> String {
    text.filter(|text| !text.is_empty())
        .map_or_else(|| "$null".to_owned(), quote)
}

fn value_fields(kind: &Type) -> String {
    let values: &[String] = match kind {
        Type::Choice { values } => values,
        Type::Boolean | Type::Int | Type::String => &[],
    };
    format!(
        "values = {}; pathType = $null",
        array(values.iter().map(String::as_str))
    )
}

fn flag_entry(flag: &Flag) -> String {
    let forms = flag.forms();
    let mut entry = format!(
        "@{{ name = {}; forms = {}; takesValue = ${}; ",
        quote(&flag.name),
        array(forms.iter().map(String::as_str)),
        flag.takes_value()
    );
    if let Some(negation) = flag.negation() {
        let _ = write!(entry, "negation = {}; ", quote(&format!("--{negation}")));
    }
    if flag.repeatable {
        entry.push_str("repeatable = $true; ");
    }
    let _ = write!(
        entry,
        "{}; description = {} }}",
        value_fields(&flag.kind),
        described(flag.description.as_deref())
    );
    entry
}

fn list(lines: &mut Vec<String>, field: &str, entries: Vec<String>) {
    if entries.is_empty() {
        lines.push(format!("  {field} = @()"));
        return;
    }
    lines.push(format!("  {field} = @("));
    lines.extend(entries.iter().map(|entry| format!("    {entry}")));
    lines.push("  )".to_owned());
}

fn contexts(data: &str, command: &Command, path: &[&str], lines: &mut Vec<String>) {
    lines.push(format!("{data}[{}] = @{{", quote(&path.join(" "))));
    let subcommands = command.subcommands.iter().map(|sub| {
        format!(
            "@{{ name = {}; description = {} }}",
            quote(&sub.name),
            described(sub.description.as_deref())
        )
    });
    list(lines, "subcommands", subcommands.collect());
    list(
        lines,
        "flags",
        command.flags.iter().map(flag_entry).collect(),
    );
    let arguments = command.arguments.iter().map(|argument| {
        format!(
            "@{{ name = {}; variadic = $false; {}; description = {} }}",
            quote(&argument.name),
            value_fields(&argument.kind),
            described(argument.description.as_deref())
        )
    });
    list(lines, "arguments", arguments.collect());
    lines.push("}".to_owned());
    for sub in &command.subcommands {
        let below: Vec<&str> = path.iter().copied().chain([sub.name.as_str()]).collect();
        contexts(data, sub, &below, lines);
    }
}

pub(super) fn script(name: &str, root: &Command) -> String {
    let data = format!("$global:_{}_Completions", identifier(name));
    let mut lines = vec![
        format!("###-begin-{name}-completions-###"),
        "#".to_owned(),
        "# Static completion script for PowerShell".to_owned(),
        "#".to_owned(),
        "# Installation:".to_owned(),
        format!("#   {name} --completions powershell > {name}-completion.ps1"),
        "#   then add this line to your $PROFILE (use the full path to the file):".to_owned(),
        format!("#   . <PATH>\\{name}-completion.ps1"),
        "#".to_owned(),
        String::new(),
        format!("{data} = [hashtable]::new([System.StringComparer]::Ordinal)"),
    ];
    contexts(&data, root, &[], &mut lines);
    lines.push(String::new());
    lines.push(format!(
        "Register-ArgumentCompleter -Native -CommandName {} -ScriptBlock {{",
        quote(name)
    ));
    lines.push(COMPLETER.replace("__DATA__", &data));
    lines.push("}".to_owned());
    lines.push(String::new());
    lines.push(format!("###-end-{name}-completions-###"));
    lines.join("\n")
}
