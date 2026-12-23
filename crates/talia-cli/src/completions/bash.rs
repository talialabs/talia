//! `completions/bash.js`.

use super::{Command, Flag, Type, identifier};

/// What no command changes: a fallback for `_init_completion`, and the two
/// functions the others call. The oracle script takes it from upstream's output.
const HELPERS: &str = include_str!("helpers.bash");

fn escape(text: &str) -> String {
    text.replace('\'', "'\\''")
}

fn choices(name: &str, values: &[&str]) -> String {
    let values: Vec<String> = values
        .iter()
        .map(|value| format!("'{}'", escape(value)))
        .collect();
    format!(
        "_{name}--choices \"$cur\" \"$_comp_word\" {}",
        values.join(" ")
    )
}

fn value_completion(name: &str, kind: &Type) -> Option<String> {
    match kind {
        Type::Choice { values } => {
            let values: Vec<&str> = values.iter().map(String::as_str).collect();
            Some(choices(name, &values))
        }
        Type::Boolean | Type::Int | Type::String => None,
    }
}

/// The flags not used yet; a flag counts as used under any of its names.
fn unused(flags: &[Flag], lines: &mut Vec<String>) {
    if flags.is_empty() {
        return;
    }
    let groups: Vec<Vec<String>> = flags.iter().map(Flag::words).collect();
    let declared: Vec<String> = (0..groups.len())
        .map(|n| format!("_used_{n}=\"\""))
        .collect();
    lines.push(format!("  local {}", declared.join(" ")));
    lines.push("  for ((i = 1; i < cword; i++)); do".to_owned());
    lines.push("    case \"${words[i]%%=*}\" in".to_owned());
    for (n, words) in groups.iter().enumerate() {
        lines.push(format!("      {}) _used_{n}=1 ;;", words.join("|")));
    }
    lines.push("    esac".to_owned());
    lines.push("  done".to_owned());
    lines.push("  local _filtered_flags=\"\"".to_owned());
    for (n, (flag, words)) in flags.iter().zip(&groups).enumerate() {
        let guard = if flag.repeatable {
            String::new()
        } else {
            format!("[[ -n \"$_used_{n}\" ]] || ")
        };
        lines.push(format!(
            "  {guard}_filtered_flags+=\" {}\"",
            words.join(" ")
        ));
    }
    lines.push(String::new());
}

/// The words of a flag that takes a value, so that its value is passed over.
fn skip_values(flags: &[Flag], lines: &mut Vec<String>) {
    for flag in flags.iter().filter(|flag| flag.takes_value()) {
        let words = flag.words();
        lines.push(format!("      {}) _skip_next=1 ;;", words.join("|")));
        let inline: Vec<String> = words.iter().map(|word| format!("{word}=*")).collect();
        lines.push(format!("      {}) ;;", inline.join("|")));
    }
}

fn function(name: &str, command: &Command, parents: &[&str], lines: &mut Vec<String>) {
    let path: Vec<&str> = parents
        .iter()
        .copied()
        .chain([command.name.as_str()])
        .collect();
    let function_of = |path: &[&str]| {
        let parts: Vec<String> = path.iter().map(|part| identifier(part)).collect();
        format!("_{}", parts.join("_"))
    };
    let root = parents.is_empty();
    lines.push(format!("{}()", function_of(&path)));
    lines.push("{".to_owned());
    lines.push("  local cur prev words cword i".to_owned());
    lines.push(
        if root {
            "  local _command_index=0"
        } else {
            "  local _command_index=\"$1\""
        }
        .to_owned(),
    );
    lines.push("  _init_completion -n \"$COMP_WORDBREAKS\" || return".to_owned());
    if root {
        lines.push("  local _comp_word=\"$2\"".to_owned());
    }
    lines.push(String::new());
    if command.flags.iter().any(Flag::takes_value) {
        lines.push("  # Flag value completions".to_owned());
        lines.push("  case \"$prev\" in".to_owned());
        for flag in command.flags.iter().filter(|flag| flag.takes_value()) {
            if let Some(completion) = value_completion(name, &flag.kind) {
                lines.push(format!("    {})", flag.forms().join("|")));
                lines.push(format!("      {completion}"));
                lines.push("      return".to_owned());
                lines.push("      ;;".to_owned());
            }
        }
        lines.push("  esac".to_owned());
        lines.push(String::new());
    }
    if !command.subcommands.is_empty() {
        lines.push("  # Subcommand dispatch".to_owned());
        lines.push("  local cmd _skip_next=0".to_owned());
        lines.push("  for ((i = _command_index + 1; i < cword; i++)); do".to_owned());
        lines.push("    if (( _skip_next )); then".to_owned());
        lines.push("      _skip_next=0".to_owned());
        lines.push("      continue".to_owned());
        lines.push("    fi".to_owned());
        lines.push("    case \"${words[i]}\" in".to_owned());
        skip_values(&command.flags, lines);
        for sub in &command.subcommands {
            let below: Vec<&str> = path.iter().copied().chain([sub.name.as_str()]).collect();
            lines.push(format!("      {})", sub.name));
            lines.push(format!("        {} \"$i\"", function_of(&below)));
            lines.push("        return".to_owned());
            lines.push("        ;;".to_owned());
        }
        lines.push("    esac".to_owned());
        lines.push("  done".to_owned());
        lines.push(String::new());
    }
    unused(&command.flags, lines);
    if !command.flags.is_empty() || !command.subcommands.is_empty() {
        lines.push("  # Complete flags (filtered) and subcommands".to_owned());
        lines.push("  if [[ \"$cur\" == -* ]]; then".to_owned());
        if !command.flags.is_empty() {
            lines.push(
                "    COMPREPLY=( $(compgen -W \"$_filtered_flags\" -- \"$cur\") )".to_owned(),
            );
        }
        lines.push("    return".to_owned());
        lines.push("  fi".to_owned());
        lines.push(String::new());
    }
    let completed: Vec<(usize, String)> = command
        .arguments
        .iter()
        .enumerate()
        .filter_map(|(n, argument)| Some((n, value_completion(name, &argument.kind)?)))
        .collect();
    if !completed.is_empty() {
        lines.push("  # Positional argument completions".to_owned());
        lines.push("  local _position=0 _skip_next=0 _end_of_options=0".to_owned());
        lines.push("  for ((i = _command_index + 1; i < cword; i++)); do".to_owned());
        lines.push("    if (( _skip_next )); then".to_owned());
        lines.push("      _skip_next=0".to_owned());
        lines.push("      continue".to_owned());
        lines.push("    fi".to_owned());
        lines.push("    if (( _end_of_options )); then".to_owned());
        lines.push("      ((_position += 1))".to_owned());
        lines.push("      continue".to_owned());
        lines.push("    fi".to_owned());
        lines.push("    case \"${words[i]}\" in".to_owned());
        lines.push("      --) _end_of_options=1 ;;".to_owned());
        for flag in &command.flags {
            if flag.takes_value() {
                skip_values(std::slice::from_ref(flag), lines);
            } else {
                lines.push(format!("      {}) ;;", flag.words().join("|")));
            }
        }
        lines.push("      -*) ;;".to_owned());
        lines.push("      *) ((_position += 1)) ;;".to_owned());
        lines.push("    esac".to_owned());
        lines.push("  done".to_owned());
        lines.push("  case \"$_position\" in".to_owned());
        for (n, completion) in completed {
            lines.push(format!("    {n})"));
            lines.push(format!("      {completion}"));
            lines.push("      return".to_owned());
            lines.push("      ;;".to_owned());
        }
        lines.push("  esac".to_owned());
    } else if !command.subcommands.is_empty() {
        let names: Vec<&str> = command
            .subcommands
            .iter()
            .map(|sub| sub.name.as_str())
            .collect();
        lines.push(format!("  {}", choices(name, &names)));
    }
    lines.push("}".to_owned());
    lines.push(String::new());
    for sub in &command.subcommands {
        function(name, sub, &path, lines);
    }
}

pub(super) fn script(name: &str, root: &Command) -> String {
    let mut lines = vec![
        format!("###-begin-{name}-completions-###"),
        "#".to_owned(),
        "# Static completion script for Bash".to_owned(),
        "#".to_owned(),
        "# Installation:".to_owned(),
        format!("#   {name} --completions bash >> ~/.bashrc"),
        "#".to_owned(),
        String::new(),
    ];
    // It ends in the empty line before the first command's function.
    lines.push(HELPERS.strip_suffix('\n').unwrap_or(HELPERS).to_owned());
    function(name, root, &[], &mut lines);
    lines.push(format!("complete -F _{} {name}", identifier(name)));
    lines.push(format!("###-end-{name}-completions-###"));
    lines.join("\n")
}
