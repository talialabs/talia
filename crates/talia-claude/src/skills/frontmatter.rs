//! The YAML at the top of a `SKILL.md`.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;
use talia_prims::js;
use yaml_rust2::{Yaml, YamlLoader};

#[allow(clippy::expect_used)]
fn regex(source: &str) -> Regex {
    Regex::new(source).expect("a valid pattern")
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Frontmatter {
    pub name: Option<String>,
    pub description: Option<String>,
    pub user_invocation_only: bool,
    pub not_user_invocable: bool,
}

/// `None` when Claude would refuse the file. A file without any is fine.
pub(super) fn read(contents: &str) -> Option<Frontmatter> {
    let Some(block) = block(contents) else {
        return Some(Frontmatter::default());
    };
    let parsed = parse_block(block)?;
    let fields = match &parsed {
        Yaml::Hash(fields) => fields,
        Yaml::Array(_) => return Some(Frontmatter::default()),
        _ => return None,
    };
    let field = |name: &str| fields.get(&Yaml::String(name.to_owned()));
    let text = |name: &str| {
        let text = js::trim(field(name)?.as_str()?);
        (!text.is_empty()).then(|| text.to_owned())
    };
    Some(Frontmatter {
        name: text("name"),
        description: text("description"),
        user_invocation_only: field("disable-model-invocation").and_then(boolean) == Some(true),
        not_user_invocable: field("user-invocable").and_then(boolean) == Some(false),
    })
}

fn block(contents: &str) -> Option<&str> {
    static BLOCK: LazyLock<Regex> =
        LazyLock::new(|| regex(r"^---\r?\n((?s:.*?))\r?\n---(?:\r?\n|$)"));
    Some(BLOCK.captures(contents)?.get(1)?.as_str())
}

fn parse_block(block: &str) -> Option<Yaml> {
    parse(block).or_else(|| {
        let repaired = quote_colons(block);
        parse(&repaired).or_else(|| parse(&quote_special(&repaired)))
    })
}

/// All that stands at the top of a file, also of one that defines an agent.
pub(crate) fn fields(contents: &str) -> Option<Yaml> {
    parse_block(block(contents)?)
}

fn parse(text: &str) -> Option<Yaml> {
    if !talia_yaml::is_bounded(text) {
        return None;
    }
    let mut documents = YamlLoader::load_from_str(text).ok()?;
    (documents.len() < 2)
        .then(|| documents.pop())
        .map(|document| document.unwrap_or(Yaml::Null))
}

/// `parseFrontmatterBoolean`: YAML 1.1 has more words for it.
fn boolean(value: &Yaml) -> Option<bool> {
    let number = |value: f64| match value {
        1.0 => Some(true),
        0.0 => Some(false),
        _ => None,
    };
    match value {
        Yaml::Boolean(value) => Some(*value),
        Yaml::Integer(value) => number(*value as f64),
        Yaml::Real(_) => value.as_f64().and_then(number),
        Yaml::String(text) => match js::to_lower_case(js::trim(text)).as_str() {
            "true" | "yes" | "on" | "y" => Some(true),
            "false" | "no" | "off" | "n" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn quoted(text: &str) -> String {
    talia_json::stringify(&Value::from(text))
}

/// `quoteColonPlainScalars`: `key: a: b`, which Claude takes and YAML does not.
pub fn quote_colons(block: &str) -> String {
    static LINE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?m)^([A-Za-z0-9_-]+:[ \t]+)([^\r\n]*)"));
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| regex(r"[ \t]#"));
    static COLON: LazyLock<Regex> = LazyLock::new(|| regex(r":[ \t]"));
    static STRUCTURE: LazyLock<Regex> =
        LazyLock::new(|| regex(r#"^(?:["'\[\]{}|>&*!#%@`]|[-?:](?:[ \t]|$))"#));
    LINE.replace_all(block, |line: &Captures<'_>| {
        let value = &line[2];
        let raw = &value[..COMMENT.find(value).map_or(value.len(), |at| at.start())];
        let scalar = raw.trim_end_matches([' ', '\t']);
        if !COLON.is_match(raw) || STRUCTURE.is_match(scalar) {
            return line[0].to_owned();
        }
        format!("{}{}{}", &line[1], quoted(scalar), &value[scalar.len()..])
    })
    .into_owned()
}

/// `quoteSpecialValues`: the same for characters YAML keeps for itself.
fn quote_special(block: &str) -> String {
    static LINE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?m)^([a-zA-Z_-]+:[ \t]+)(\S[^\r\n]*)"));
    static KEPT: LazyLock<Regex> = LazyLock::new(|| {
        let header = r"[|>](?:[1-9][+-]?|[+-][1-9]?)?(?:[ \t]+#.*)?$";
        let quotes = r#"(?:"(?:[^"\\]|\\.)*"|'(?:[^']|'')*')(?:[ \t]+#.*)?$"#;
        let marks = r"#|(?:!!?\S*|[&*]\S+)(?:\s|$)";
        regex(&format!("^(?:{header}|{quotes}|{marks})"))
    });
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| regex(r"[ \t]#"));
    static SPECIAL: LazyLock<Regex> = LazyLock::new(|| regex(r"[{}\[\]*&#!|>%@`]|:[ \t]"));
    LINE.replace_all(block, |line: &Captures<'_>| {
        let trimmed = js::trim_end(&line[2]);
        if KEPT.is_match(trimmed) {
            return line[0].to_owned();
        }
        let scalar = match COMMENT.find(trimmed) {
            Some(at) => trimmed[..at.start()].trim_end_matches([' ', '\t']),
            None => trimmed,
        };
        if !SPECIAL.is_match(scalar) {
            return line[0].to_owned();
        }
        format!("{}{}{}", &line[1], quoted(scalar), &trimmed[scalar.len()..])
    })
    .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_with_lists_nested_without_end_is_refused() {
        let skill = |more: &str| format!("---\nname: lamp\nlist:\n  {more}a\n---\nWords");
        assert!(read(&skill("- - ")).is_some());
        assert!(read(&skill(&"- ".repeat(100_000))).is_none());
    }
}
