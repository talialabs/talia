//! A tool of another server, worded as the web app words it: its row by the server's title for it
//! (`workEntryDisplayLabel`), and several in a line by the servers they are of
//! (`summarizeToolGroup`). `tests/upstream/tool_sentences.mjs` records the web app's answers.

use serde_json::Value;

/// Whose tool a call was (`ToolActivitySource`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub key: String,
    pub name: String,
    /// A server's; the others are a browser or a computer that is used.
    pub integration: bool,
}

/// A call of a tool that neither the agent nor the server itself has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Another {
    /// The row's words, where the call's name and input are not them.
    pub heading: Option<String>,
    pub source: Option<Source>,
}

/// `activitySource`.
fn source(value: &Value) -> Option<Source> {
    let text = |key: &str, most: usize| {
        let text = value[key].as_str()?.trim();
        (!text.is_empty() && text.encode_utf16().count() <= most).then(|| text.to_owned())
    };
    let integration = match value["kind"].as_str()? {
        "integration" => true,
        "browser" | "computer" => false,
        _ => return None,
    };
    Some(Source {
        key: text("key", 512)?,
        name: text("name", 160)?,
        integration,
    })
}

/// `normalizeCompactToolLabel`, with a capital first letter.
fn heading(words: &str) -> String {
    let words = words.trim();
    let end = ["completed", "complete"].iter().find_map(|end| {
        let at = words.len().checked_sub(end.len())?;
        let tail = words.get(at..)?;
        let before = &words[..at];
        let cut = tail.eq_ignore_ascii_case(end) && before.ends_with(char::is_whitespace);
        cut.then(|| before.trim_end())
    });
    let mut letters = end.unwrap_or(words).chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// What is said of a call of `name` besides, if it is one of another server's or says whose it is.
#[must_use]
pub fn read(name: &str, title: Option<&str>, tool_source: &Value) -> Option<Box<Another>> {
    let source = source(tool_source);
    let another = name.starts_with("mcp__") || source.as_ref().is_some_and(|one| one.integration);
    let title = title.filter(|title| !title.is_empty()).unwrap_or(name);
    let heading = another.then(|| heading(title));
    (heading.is_some() || source.is_some()).then(|| Box::new(Another { heading, source }))
}

/// The skill that Claude's tool "Skill" was called for, and what it was given
/// (`claudeSkillInvocation`).
#[must_use]
pub(crate) fn skill(tool: &str, input: &Value) -> Option<(String, Option<String>)> {
    let said = |key: &str| {
        let words = input[key].as_str()?.trim();
        (!words.is_empty()).then(|| words.to_owned())
    };
    (tool == "Skill").then(|| Some((said("skill")?, said("args"))))?
}

/// "Used Harbour and Tides integrations": whose tools a line's steps were. None where none says.
#[must_use]
pub fn used<'a>(sources: impl Iterator<Item = &'a Source>) -> Option<String> {
    // By key, in the order of their first call; the last call's name stands.
    let mut of: Vec<&Source> = Vec::new();
    for source in sources {
        match of.iter_mut().find(|one| one.key == source.key) {
            Some(one) => *one = source,
            None => of.push(source),
        }
    }
    let mut names: Vec<&str> = Vec::new();
    for source in &of {
        if !names.contains(&source.name.as_str()) {
            names.push(&source.name);
        }
    }
    let all = match names.as_slice() {
        [] => return None,
        [one] => (*one).to_owned(),
        [first, second] => format!("{first} and {second}"),
        [before @ .., last] => format!("{}, and {last}", before.join(", ")),
    };
    Some(match of.iter().all(|one| one.integration) {
        true if names.len() == 1 => format!("Used {all} integration"),
        true => format!("Used {all} integrations"),
        false => format!("Used {all}"),
    })
}
