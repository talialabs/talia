//! `completions/zsh.js`.

use super::{Command, Flag, Type, identifier};

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\'', "'\\''")
        .replace(':', "\\:")
}

fn explanation(text: &str) -> String {
    escape(text).replace(']', "\\]")
}

fn choice(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if !(c.is_ascii_alphanumeric() || "_.,/@%+-".contains(c)) {
            out.push('\\');
        }
        out.push(c);
    }
    out.replace('\'', "'\\''")
}

fn chosen(values: &[String]) -> String {
    let values: Vec<String> = values.iter().map(|value| choice(value)).collect();
    format!("({})", values.join(" "))
}

fn value_action(kind: &Type) -> String {
    match kind {
        Type::Boolean => String::new(),
        Type::Choice { values } => format!(":value:{}", chosen(values)),
        Type::Int => ":integer:".to_owned(),
        Type::String => ":value:".to_owned(),
    }
}

fn flag_specs(flag: &Flag, lines: &mut Vec<String>) {
    let described = flag.description.as_deref().filter(|text| !text.is_empty());
    let about = described.map_or_else(String::new, |text| format!("[{}]", explanation(text)));
    let action = value_action(&flag.kind);
    let excluded = if flag.repeatable {
        "*".to_owned()
    } else {
        format!("({})", flag.words().join(" "))
    };
    for form in flag.forms() {
        lines.push(format!("'{excluded}{form}{about}{action}'"));
    }
    if let Some(negation) = flag.negation() {
        let about = described.map_or_else(String::new, |_| {
            format!("[{}]", explanation(&format!("Disable {}", flag.name)))
        });
        lines.push(format!("'{excluded}--{negation}{about}'"));
    }
}

fn argument_specs(command: &Command) -> Vec<String> {
    command
        .arguments
        .iter()
        .map(|argument| {
            let about = argument
                .description
                .as_deref()
                .filter(|text| !text.is_empty())
                .map_or_else(|| argument.name.clone(), escape);
            let action = match &argument.kind {
                Type::Choice { values } => chosen(values),
                Type::Boolean | Type::Int | Type::String => String::new(),
            };
            format!("':{about}:{action}'")
        })
        .collect()
}

fn function(command: &Command, parents: &[&str], lines: &mut Vec<String>) {
    let path: Vec<&str> = parents
        .iter()
        .copied()
        .chain([command.name.as_str()])
        .collect();
    let function_of = |path: &[&str]| {
        let parts: Vec<String> = path.iter().map(|part| identifier(part)).collect();
        format!("_{}", parts.join("_"))
    };
    lines.push(format!("{}() {{", function_of(&path)));
    let mut flags = Vec::new();
    for flag in &command.flags {
        flag_specs(flag, &mut flags);
    }
    if command.subcommands.is_empty() {
        let mut specs = flags;
        specs.extend(argument_specs(command));
        if !specs.is_empty() {
            lines.push("  local -a specs".to_owned());
            lines.push("  specs=(".to_owned());
            lines.extend(specs.iter().map(|spec| format!("    {spec}")));
            lines.push("  )".to_owned());
            lines.push("  _arguments \"${specs[@]}\"".to_owned());
        }
    } else {
        lines.push("  local context state state_descr line".to_owned());
        lines.push("  typeset -A opt_args".to_owned());
        lines.push(String::new());
        lines.push("  local -a commands".to_owned());
        lines.push("  commands=(".to_owned());
        for sub in &command.subcommands {
            let about = sub.description.as_deref().map_or_else(String::new, escape);
            lines.push(format!("    '{}:{about}'", escape(&sub.name)));
        }
        lines.push("  )".to_owned());
        lines.push(String::new());
        lines.push("  local -a specs".to_owned());
        lines.push("  specs=(".to_owned());
        lines.extend(flags.iter().map(|spec| format!("    {spec}")));
        if !command.arguments.is_empty() {
            lines.push("    -".to_owned());
            lines.push("    parent-arguments".to_owned());
            let specs = argument_specs(command);
            lines.extend(specs.iter().map(|spec| format!("    {spec}")));
            lines.push("    -".to_owned());
            lines.push("    subcommands".to_owned());
        }
        lines.push("    '1:command:->command'".to_owned());
        lines.push("    '*::arg:->args'".to_owned());
        lines.push("  )".to_owned());
        lines.push(String::new());
        lines.push("  _arguments -C \"${specs[@]}\"".to_owned());
        lines.push(String::new());
        lines.push("  case \"$state\" in".to_owned());
        lines.push("    command)".to_owned());
        lines.push("      _describe -t commands 'commands' commands".to_owned());
        lines.push("      ;;".to_owned());
        lines.push("    args)".to_owned());
        lines.push("      case \"$words[1]\" in".to_owned());
        for sub in &command.subcommands {
            let below: Vec<&str> = path.iter().copied().chain([sub.name.as_str()]).collect();
            lines.push(format!("        {})", sub.name));
            lines.push(format!("          {}", function_of(&below)));
            lines.push("          ;;".to_owned());
        }
        lines.push("      esac".to_owned());
        lines.push("      ;;".to_owned());
        lines.push("  esac".to_owned());
    }
    lines.push("}".to_owned());
    lines.push(String::new());
    for sub in &command.subcommands {
        function(sub, &path, lines);
    }
}

pub(super) fn script(name: &str, root: &Command) -> String {
    let safe = identifier(name);
    let mut lines = vec![
        format!("#compdef {name}"),
        format!("###-begin-{name}-completions-###"),
        "#".to_owned(),
        "# Static completion script for Zsh".to_owned(),
        "#".to_owned(),
        "# Installation:".to_owned(),
        format!("#   {name} --completions zsh > ~/.zsh/completions/_{name}"),
        "#   then add ~/.zsh/completions to your fpath".to_owned(),
        "#".to_owned(),
        String::new(),
    ];
    function(root, &[], &mut lines);
    lines.push("# Handle both direct invocation and autoload".to_owned());
    lines.push("if [[ \"${zsh_eval_context[-1]}\" == \"loadautofunc\" ]]; then".to_owned());
    lines.push(format!("  _{safe} \"$@\""));
    lines.push("else".to_owned());
    lines.push(format!("  compdef _{safe} {name}"));
    lines.push("fi".to_owned());
    lines.push(format!("###-end-{name}-completions-###"));
    lines.join("\n")
}
