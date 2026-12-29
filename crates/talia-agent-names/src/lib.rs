//! What agents call talia and its tools.
//!
//! Everything talia stores, shows, counts and puts on the wire has upstream's
//! names: the server `t3-code`, the tool `t3_thread_send`. The agent of a
//! thread here reads talia's: `talia`, `thread_send`. The two meet only where
//! an agent is told something ([`text`], [`shown`]) and where it calls
//! something ([`stored`], [`stored_call`], [`stored_server`]). What is recorded
//! from upstream stays as recorded and goes through [`text`] when it is read.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

/// The server's name as agents get it.
pub const SERVER: &str = "talia";
/// The server again, for the tools Codex may not call from its code mode.
pub const DIRECT_SERVER: &str = "talia-direct";
/// Upstream's names of the two, which stay on the wire.
pub const STORED_SERVER: &str = "t3-code";
pub const STORED_DIRECT_SERVER: &str = "t3-code-direct";

/// Every tool there is or was: upstream's name, and talia's where it differs.
const TOOLS: &str = include_str!("../data/tools.txt");

struct Names {
    shown: HashMap<&'static str, &'static str>,
    stored: HashMap<&'static str, &'static str>,
}

static NAMES: LazyLock<Names> = LazyLock::new(|| Names {
    shown: tools().collect(),
    stored: tools().map(|(stored, shown)| (shown, stored)).collect(),
});

/// Upstream's name of each tool with talia's.
pub fn tools() -> impl Iterator<Item = (&'static str, &'static str)> {
    TOOLS
        .lines()
        .map(|line| line.split_once(' ').unwrap_or((line, line)))
}

/// What an agent calls a tool. A name of nobody's stays.
#[must_use]
pub fn shown(tool: &str) -> &str {
    NAMES.shown.get(tool).copied().unwrap_or(tool)
}

/// Upstream's name of a tool an agent named. One that already has it, as an
/// agent from before the renaming says it, stays.
#[must_use]
pub fn stored(tool: &str) -> &str {
    NAMES.stored.get(tool).copied().unwrap_or(tool)
}

/// Upstream's name of the server an agent named.
#[must_use]
pub fn stored_server(server: &str) -> &str {
    match server {
        SERVER => STORED_SERVER,
        DIRECT_SERVER => STORED_DIRECT_SERVER,
        server => server,
    }
}

/// `mcp__talia__thread_send` as it is stored. Only for the name of a call that
/// an agent made: any other name stays, also one of another server.
#[must_use]
pub fn stored_call(name: &str) -> Cow<'_, str> {
    for (server, stored_as) in [
        (SERVER, STORED_SERVER),
        (DIRECT_SERVER, STORED_DIRECT_SERVER),
    ] {
        let tool = name
            .strip_prefix("mcp__")
            .and_then(|rest| rest.strip_prefix(server)?.strip_prefix("__"));
        if let Some(tool) = tool {
            return Cow::Owned(format!("mcp__{stored_as}__{}", stored(tool)));
        }
    }
    Cow::Borrowed(name)
}

/// The stored form of a name that an agent's program made of the server's and
/// the tool's (`talia_thread_send`, `mcp__talia__thread_send`,
/// `talia-0123456789abcdef_thread_send`). Only for one of talia's tools: any
/// other name stays.
#[must_use]
pub fn stored_label(name: &str) -> Cow<'_, str> {
    static JOINED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^((?:mcp[-_]{1,2})?)talia([-_]direct)?(-[0-9a-f]{16})?(__|[_.:/ ]|::)([a-z][a-z0-9_]*)$",
        )
        .expect("the pattern is written here")
    });
    let Some(found) = JOINED.captures(name) else {
        return Cow::Borrowed(name);
    };
    let tool = stored(&found[5]);
    if !NAMES.shown.contains_key(tool) {
        return Cow::Borrowed(name);
    }
    let part = |at: usize| found.get(at).map_or("", |part| part.as_str());
    Cow::Owned(format!(
        "{}{STORED_SERVER}{}{}{}{tool}",
        part(1),
        part(2),
        part(3),
        part(4)
    ))
}

/// The other way round: a stored call as the agent of a thread is told of it.
#[must_use]
pub fn shown_call(name: &str) -> Cow<'_, str> {
    let at = [
        ("mcp__t3-code__", SERVER),
        ("mcp__t3-code-direct__", DIRECT_SERVER),
    ];
    for (prefix, server) in at {
        if let Some(tool) = name.strip_prefix(prefix) {
            return Cow::Owned(format!("mcp__{server}__{}", shown(tool)));
        }
    }
    Cow::Borrowed(shown(name))
}

/// A file, a folder, an address or a longer name goes on here.
fn joins(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '\\' | '@' | '~' | '$')
}

/// A server's words as the agent of a thread here reads them: talia's name and
/// its tools'. Only for text that the server wrote, never for what a person or
/// an agent did. What stays: the names of upstream's folders, addresses,
/// variables and GitHub app.
#[must_use]
pub fn text(words: &str) -> Cow<'_, str> {
    match with_the_card(words) {
        Cow::Borrowed(words) => in_talias_names(words),
        Cow::Owned(words) => Cow::Owned(in_talias_names(&words).into_owned()),
    }
}

/// Upstream tells an agent to "ask the user" what another thread asks, and not how: a question in
/// a reply is easily missed. Done here and not in the refusal itself, which a person reads too.
fn with_the_card(words: &str) -> Cow<'_, str> {
    static ASKS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?P<ask>[Oo]therwise ask the user)(?:(?P<end>[,.])|(?P<first> first)\.)")
            .expect("the pattern is written here")
    });
    ASKS.replace_all(words, |found: &Captures<'_>| {
        let ask = &found["ask"];
        let with = "with your question tool if you have one";
        match found.name("end") {
            Some(end) => format!("{ask} {with}{}", end.as_str()),
            None => format!("{ask} first, {with}."),
        }
    })
}

fn in_talias_names(words: &str) -> Cow<'_, str> {
    static OLD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?P<call>mcp__t3[-_]code(?P<direct>-direct)?__(?P<tool>[a-z0-9_]*))",
            r"|(?P<tag>t3_code(?:_[a-z0-9_]+)?)",
            r"|(?P<name>t3_[a-z][a-z0-9_]*|talia_(?:report|import))",
            r"|(?P<server>t3-code(?P<second>-direct)?)",
            r"|(?P<kept>T3 Code for GitHub)",
            r"|(?P<connect>T3 Connect)",
            r"|(?P<app>T3 Code|T3)",
            r"|`t3(?P<command> [a-z][^`]*)?`",
        ))
        .expect("the pattern is written here")
    });
    OLD.replace_all(words, |found: &Captures<'_>| {
        let whole = found.get(0).expect("the whole match");
        let before = words[..whole.start()].chars().next_back();
        let after = words[whole.end()..].chars().next();
        let old = whole.as_str();
        if let Some(command) = found.name("command") {
            return format!("`talia{}`", command.as_str());
        }
        if old == "`t3`" {
            return "`talia`".to_owned();
        }
        // The end of a tag has a slash before it, a tool of the server one behind.
        let starts = before.is_some_and(|c| joins(c) && !(c == '/' && found.name("tag").is_some()));
        let is_app = found.name("app").is_some();
        // The library of a workflow's file: `const { workflow } = T3`.
        if old == "T3" && (words[..whole.start()].ends_with("= ") || is_member(words, whole.end()))
        {
            return old.to_owned();
        }
        let goes_on = after.is_some_and(|c| joins(c) && c != '/' && !(c == '-' && is_app));
        if starts || goes_on {
            return old.to_owned();
        }
        let server = |direct: &str| match found.name(direct) {
            Some(_) => DIRECT_SERVER,
            None => SERVER,
        };
        if let Some(tool) = found.name("tool") {
            return format!("mcp__{}__{}", server("direct"), renamed(tool.as_str()));
        }
        if let Some(tag) = found.name("tag") {
            return tag.as_str().replacen("t3_code", "talia", 1);
        }
        if let Some(name) = found.name("name") {
            return renamed(name.as_str()).to_owned();
        }
        if found.name("server").is_some() {
            return server("second").to_owned();
        }
        if found.name("kept").is_some() {
            return old.to_owned();
        }
        match found.name("connect") {
            Some(_) => "Talia Connect".to_owned(),
            None => "talia".to_owned(),
        }
    })
}

/// Whether `.name` goes on at `at`, not the end of a sentence.
fn is_member(words: &str, at: usize) -> bool {
    let rest = words[at..].strip_prefix('.');
    rest.is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphabetic()))
}

/// A tool's name, or the start of several (`t3_widget_*`).
fn renamed(tool: &str) -> &str {
    let known = shown(tool);
    if known == tool && tool.ends_with('_') {
        return tool.strip_prefix("t3_").unwrap_or(tool);
    }
    known
}

/// [`text`] of every string in a value. Keys stay.
pub fn texts(value: &mut Value) {
    match value {
        Value::String(words) => {
            if let Cow::Owned(new) = text(words) {
                *words = new;
            }
        }
        Value::Array(values) => values.iter_mut().for_each(texts),
        Value::Object(values) => values.values_mut().for_each(texts),
        _ => {}
    }
}

/// [`texts`] of what upstream recorded of a thread, for tests that compare with
/// it: an agent is told talia's names, but the `summary` of a notice, which has
/// an `outcome`, is for a person and stays upstream's.
pub fn told(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(told),
        Value::Object(values) => {
            let notice = values.contains_key("outcome");
            values
                .iter_mut()
                .filter(|(key, _)| !(notice && *key == "summary"))
                .for_each(|(_, value)| told(value));
        }
        value => texts(value),
    }
}

/// JSON recorded from upstream, with talia's names in its texts.
///
/// # Errors
/// When it is no JSON.
pub fn recorded(json: &str) -> serde_json::Result<Value> {
    let mut value = serde_json::from_str(json)?;
    texts(&mut value);
    Ok(value)
}

/// Whose the tools are, for every agent that has them: a person says "the talia
/// tool" for one whose name says nothing of talia, and some agents show their
/// model no server's name.
pub const WHOSE_TOOLS: &str = "The tools of the MCP server `talia` are talia's own, also those without talia in their name, such as `thread_list`, `preview_open`, `html_preview` or `delegate_task`. When the user says \"talia\", \"the talia tool\" or \"in talia\", they mean these. If they are not loaded yet, search for them with \"talia\".";

// When an agent is to ask, by what it can ask with: one is told only of a tool that it has. A
// person sees a card in the thread list and is notified, and a question in a reply reads as "Done".
// Upstream has none of these sentences. Each begins the same way, by which parity takes them out.

pub const ASK_CLAUDE: &str = "When you cannot go on without a decision that only the user can make, ask with `AskUserQuestion`, not in your reply. Not for a choice that has an obvious default (take it and say so), nor for a status report. If you need a file or picture, ask for it in the question: the person can attach it to the answer, which gives its path to read.";

/// Codex lists `request_user_input` in every mode and refuses it outside Plan mode. There some
/// models have `request_user_input_async`, which is a card too and does not wait.
pub const ASK_CODEX_PLAN: &str = "When you cannot go on without a decision that only the user can make, ask with `request_user_input`, not in your reply. Not for a choice that has an obvious default (take it and say so), nor for a status report. If you need a file or picture, ask for it in the question: the person can attach it to the answer, which gives its path to read.";

pub const ASK_CODEX: &str = "When you cannot go on without a decision that only the user can make, ask with `request_user_input_async` if you have it, not in your reply, then end your turn; without it, end your turn with the question as its last line. Not for a choice that has an obvious default (take it and say so), nor for a status report. If you need a file or picture, ask for it in the question: the person can attach it to the answer, which gives its path to read.";

/// For the agents of which talia does not know whether they can ask.
pub const ASK_ANY: &str = "When you cannot go on without a decision that only the user can make, ask with your question tool if you have one, not in your reply; without one, end your turn with the question as its last line. Not for a choice that has an obvious default (take it and say so), nor for a status report. If you need a file or picture, ask for it in the question: the person can attach it to the answer, which gives its path to read.";

/// For the agent of a thread that called tools by their old names: they are in
/// what it remembers, and it would call them again.
pub const OLD_NAMES_NOTE: &str = "<renamed_tools>Earlier in this thread talia's tools had other names, which no longer exist. The MCP server `t3-code` is now `talia`, and the tools lost the prefix `t3_`: `mcp__t3-code__t3_thread_send` is now `mcp__talia__thread_send`, `mcp__t3-code__preview_open` is now `mcp__talia__preview_open`. Three got another name: `t3_queue` is `thread_queue`, `t3_workflow` is `workflow_runs`, `t3_feedback` is `send_feedback`. Call the new names only.</renamed_tools>";

/// What may still say `T3 Code`, `t3-code` or `t3_` to an agent, and why.
pub const ALLOWED: &[(&str, &str)] = &[
    ("T3 Code for GitHub", "the GitHub app has this name"),
    (
        "import_from_t3_code",
        "the tool that reads the real T3 Code",
    ),
    (
        "t3_context",
        "the envelope of what a person attached, which upstream's web app writes too",
    ),
];

/// The first old name in what an agent is given, if there is one.
#[must_use]
pub fn old_name(given: &str) -> Option<&'static str> {
    let mut rest = given.to_owned();
    for (allowed, _) in ALLOWED {
        rest = rest.replace(allowed, "");
    }
    ["T3 Code", "t3-code", "t3_"]
        .into_iter()
        .find(|old| rest.contains(old))
}

#[cfg(test)]
mod tests;
