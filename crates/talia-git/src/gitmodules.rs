//! `.gitmodules` as text.

use std::sync::LazyLock;

use regex::Regex;

/// The paths that a `.gitmodules` file declares, as git reads it
/// (`parseGitmodulesPaths`).
pub fn gitmodules_paths(text: &str) -> Vec<String> {
    static SECTION: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r#"(?s)^\s*\[((?:"(?:\\.|[^"\\])*"|[^\]"])*)\]"#).ok());
    static SUBMODULE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r#"(?s)^(?i-u:submodule)(?:\.([A-Za-z0-9.-]*))?(?:\s+"((?:\\.|[^"\\])*)")?$"#)
            .ok()
    });
    static ENTRY: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?s)^\s*([A-Za-z][A-Za-z0-9-]*)\s*=(.*)$").ok());
    let (Some(section), Some(submodule), Some(entry)) = (&*SECTION, &*SUBMODULE, &*ENTRY) else {
        return Vec::new();
    };

    let mut paths: Vec<(String, String)> = Vec::new();
    let mut current: Option<String> = None;
    let mut lines = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    while let Some(line) = lines.next() {
        // A key or another section may follow a section on its line.
        let mut rest = line;
        while let Some(header) = section.captures(rest) {
            let name = submodule.captures(header.get(1).map_or("", |name| name.as_str()));
            let (dotted, quoted) = name.map_or((None, None), |name| {
                let dotted = name.get(1).map(|it| it.as_str().to_lowercase());
                let quoted = name.get(2).map(|it| unescaped(it.as_str()));
                (dotted, quoted)
            });
            current = match (dotted, quoted) {
                (Some(dotted), Some(quoted)) => Some(format!("{dotted}.{quoted}")),
                (dotted, quoted) => dotted.or(quoted),
            };
            rest = &rest[header.get(0).map_or(rest.len(), |all| all.end())..];
        }
        let Some(entry) = entry.captures(rest) else {
            continue;
        };
        let value = config_value(&entry[2], || lines.next());
        if let Some(name) = &current
            && entry[1].eq_ignore_ascii_case("path")
        {
            let value = value.trim_end_matches('/').to_owned();
            match paths.iter_mut().find(|(known, _)| known == name) {
                Some((_, path)) => *path = value,
                None => paths.push((name.clone(), value)),
            }
        }
    }
    let paths = paths.into_iter().map(|(_, path)| path);
    paths.filter(|path| !path.is_empty()).collect()
}

/// `\x` as `x`.
fn unescaped(text: &str) -> String {
    let mut result = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        result.extend(if c == '\\' { chars.next() } else { Some(c) });
    }
    result
}

/// git's syntax: spaces outside of quotes are dropped at both ends, `#` and `;`
/// start a comment, a backslash escapes or goes on in the next line.
fn config_value<'a>(first: &'a str, mut next_line: impl FnMut() -> Option<&'a str>) -> String {
    let mut value = String::new();
    let mut blank = String::new();
    let mut quoted = false;
    let mut chars = first.chars();
    while let Some(c) = chars.next() {
        if !quoted && matches!(c, ' ' | '\t' | '\r') {
            if !value.is_empty() {
                blank.push(c);
            }
            continue;
        }
        if !quoted && matches!(c, '#' | ';') {
            break;
        }
        value.push_str(&std::mem::take(&mut blank));
        match c {
            '"' => quoted = !quoted,
            '\\' => match chars.next() {
                Some('n') => value.push('\n'),
                Some('t') => value.push('\t'),
                Some('b') => value.push('\u{8}'),
                Some(c) => value.push(c),
                None => chars = next_line().unwrap_or_default().chars(),
            },
            c => value.push(c),
        }
    }
    value
}
