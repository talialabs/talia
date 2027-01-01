//! What the agent did, as the web app words it: one line per step, and one line for several steps
//! in a row (`summarizeToolGroup` and the labels beside it in the web app's `work-log`).

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use regex::Regex;

use crate::other_tools::{self, Source};
use crate::thread::{Item, Kind, Status, Tool, ToolKind};
use crate::titles;
use crate::tool_sentences::{self, Icon};
use crate::wire::FileOperation;

mod program;

/// What a step was, for its words and its sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Command,
    Edit,
    Read,
    /// In the text of files.
    Search,
    /// For files, by their names.
    Files,
    Web,
    Other,
    /// A tool of the server itself, by its sign.
    Own(Icon),
}

/// What stands before a line of steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    Thought,
    One(Action),
    /// Steps of several sorts.
    Mixed,
}

#[must_use]
pub fn action(tool: &Tool) -> Action {
    if let Some(call) = &tool.own {
        return Action::Own(call.icon());
    }
    // A picture that was looked at was read, whatever the tool is called.
    if tool.viewed.is_some() {
        return Action::Read;
    }
    match tool.kind {
        ToolKind::Command => Action::Command,
        ToolKind::Edit => Action::Edit,
        ToolKind::Search => {
            // The wire has one kind for both; the words tell them apart (`computeToolGroupAction`).
            let files = format!("Searched files {}", tool.subject);
            match tool.description.strip_prefix(&files) {
                Some(rest) if rest.is_empty() || rest.starts_with(" in ") => Action::Files,
                _ => Action::Search,
            }
        }
        ToolKind::Web => Action::Web,
        ToolKind::Other => {
            // A tool of a server of its own is never taken for one of the agent's.
            if tool.title.contains("__") || tool.title.contains(['.', '/']) {
                return Action::Other;
            }
            let plain = |c: &char| !matches!(c, '_' | '-' | ' ');
            let name: String = tool.title.chars().filter(plain).collect();
            match name.to_lowercase().as_str() {
                "find" | "grep" | "glob" | "rg" | "ls" => Action::Search,
                "terminal" | "bash" | "shell" => Action::Command,
                "read" | "readfile" => Action::Read,
                _ => Action::Other,
            }
        }
    }
}

fn argument<'a>(tool: &'a Tool, names: &[&str]) -> Option<&'a str> {
    let named = |name: &&str| {
        let of_name = |(of, _): &&(String, String)| of == name;
        tool.args.iter().find(of_name).map(|(_, value)| &**value)
    };
    names
        .iter()
        .filter_map(named)
        .find(|value| !value.is_empty())
}

/// The path as seen from the project: `project/src/file.rs`.
#[must_use]
pub fn seen_from(path: &str, root: Option<&str>) -> String {
    let root = root.map(|root| root.trim_end_matches('/'));
    let Some(root) = root.filter(|root| !root.is_empty()) else {
        return path.to_owned();
    };
    let name = root.rsplit('/').next().unwrap_or(root);
    if path == root {
        return name.to_owned();
    }
    let inside = path
        .strip_prefix(root)
        .and_then(|rest| rest.strip_prefix('/'));
    match inside {
        Some(rest) => format!("{name}/{rest}"),
        None if path.starts_with('/') => path.to_owned(),
        None => {
            let path = path.trim_start_matches("./");
            match path.strip_prefix(name) {
                Some(rest) if rest.starts_with('/') => path.to_owned(),
                _ => format!("{name}/{path}"),
            }
        }
    }
}

fn read_path(tool: &Tool) -> Option<&str> {
    argument(tool, &["file_path", "path", "filePath"])
}

fn searched(tool: &Tool) -> Option<String> {
    let query = argument(tool, &["pattern", "query", "searchTerm", "regex"]);
    let glob = argument(tool, &["glob", "globPattern", "glob_pattern", "include"]);
    let target =
        argument(tool, &["path", "target_directory", "directory", "cwd"]).and_then(|path| {
            path.split('/')
                .rfind(|part| !part.is_empty() && *part != ".")
        });
    // Without a pattern of its own, `Glob` has its glob under `pattern`.
    let (query, glob) = match query {
        Some(found) if tool.title.eq_ignore_ascii_case("glob") => (None, Some(found)),
        _ => (query, glob),
    };
    Some(match (query, glob, target) {
        (Some(query), _, Some(target)) => format!("Searched {query} in {target}"),
        (_, Some(glob), Some(target)) => format!("Searched files {glob} in {target}"),
        (_, Some(glob), None) => format!("Searched files {glob}"),
        (Some(query), None, None) => format!("Searched {query}"),
        (None, None, Some(target)) => format!("Searched in {target}"),
        (None, None, None) => return None,
    })
}

static LINK: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"!?\[([^\]]*)\]\((?:\\.|[^\\()]|\((?:\\.|[^\\()])*\))*\)").ok());
/// What makes a line a heading or an entry of a list.
static MARK: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^[ \t]*(?:#{1,6}|[-*+]|[0-9]+\.)[ \t]+").ok());

/// The words of a text without the marks of its headings, lists, links and heavy letters.
fn plain(words: &str) -> String {
    let swap = |pattern: &LazyLock<Option<Regex>>, words: &str, with: &str| {
        let pattern = pattern.as_ref();
        pattern.map_or_else(
            || words.to_owned(),
            |pattern| pattern.replace_all(words, with).into_owned(),
        )
    };
    let words = swap(&MARK, &swap(&LINK, words, "$1"), "");
    let words = words.replace("**", "").replace("~~", "").replace('`', "");
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The beginning of a thought, of which a row shows one line.
fn head(text: &str) -> &str {
    &text[..text.floor_char_boundary(2_048)]
}

/// The line of what is being thought, over the step under way: the heading the thought begins with,
/// or its first sentence (`liveThoughtLine`).
#[must_use]
pub fn thought_line(thought: &str) -> String {
    let thought = thought.trim_start();
    let first = thought.lines().next().unwrap_or_default().trim();
    let heading = { first.strip_prefix("**") }
        .and_then(|rest| rest.strip_suffix("**"))
        .filter(|words| !words.is_empty() && !words.contains('*'));
    if let Some(heading) = heading {
        return plain(heading);
    }
    let words = plain(thought);
    // As far as a mark that ends a sentence, with what closes behind it, before a space.
    let mut ended = false;
    for (at, letter) in words.char_indices() {
        match letter {
            '。' | '！' | '？' => return words[..at + letter.len_utf8()].to_owned(),
            '.' | '?' | '!' => ended = true,
            _ if letter.is_whitespace() && ended => return words[..at].to_owned(),
            _ if letter.is_alphanumeric() || letter.is_whitespace() => ended = false,
            _ => {}
        }
    }
    words
}

/// One step's line. `root` is the directory of the project, from which paths are told.
#[must_use]
pub fn line(item: &Item, root: Option<&str>) -> String {
    match &item.kind {
        Kind::Reasoning {
            text, streaming, ..
        } => {
            let words = plain(head(text));
            match words.is_empty() {
                false => words,
                true if *streaming => "Thinking".to_owned(),
                true => "Thought".to_owned(),
            }
        }
        Kind::Tool(tool) => tool_line(tool, item.status, root),
        Kind::Wake(wake) => wake.words.clone(),
        _ => String::new(),
    }
}

/// The line of a step in a conversation, where a file change or a search of the web is told by what
/// it was about (`workEntryDisplayLabel` of `refurnish`), and one that stands `alone` by how much it
/// was (`singleToolCallLabel`). Whether it went wrong is said by its sign.
#[must_use]
pub fn row_line(item: &Item, root: Option<&str>, alone: bool) -> String {
    let Kind::Tool(tool) = &item.kind else {
        return line(item, root);
    };
    if tool.own.is_some() || tool.other.is_some() {
        return line(item, root);
    }
    let files = changed_files(tool);
    match (tool.kind, files.first()) {
        (ToolKind::Edit, _) if alone => {
            let files: HashSet<&str> = files.iter().copied().collect();
            counted(Action::Edit, files.len().max(1))
        }
        (ToolKind::Edit, Some(path)) => {
            let path = seen_from(path, root);
            match files.len() {
                1 => path,
                many => format!("{path} +{} more", many - 1),
            }
        }
        (ToolKind::Web, _) if alone && !tool.description.is_empty() => tool.description.clone(),
        (ToolKind::Web, _) if alone || tool.subject.is_empty() => "Web search".to_owned(),
        (ToolKind::Web, _) => tool.subject.clone(),
        (ToolKind::Search, _) => search_line(tool),
        _ => line(item, root),
    }
}

/// The files of a change, as often as it names them.
fn changed_files(tool: &Tool) -> Vec<&str> {
    match tool.changes.is_empty() {
        false => tool.changes.iter().map(|change| &*change.path).collect(),
        true => { Some(&*tool.subject) }
            .filter(|path| !path.is_empty())
            .into_iter()
            .collect(),
    }
}

/// What a search of the project was for, in the words the provider gave it.
fn search_line(tool: &Tool) -> String {
    match tool.description.is_empty() {
        false => tool.description.clone(),
        true if tool.subject.is_empty() => "Searched files".to_owned(),
        true => format!("Searched {}", tool.subject),
    }
}

/// What a turn does right now, where its line says it: how far a command got, and of what program
/// it is (`liveWorkEntryLabel`).
#[must_use]
pub fn live_line(item: &Item, root: Option<&str>) -> String {
    match &item.kind {
        Kind::Tool(tool) if tool.kind == ToolKind::Command && tool.own.is_none() => {
            let how = match item.status {
                // What went well is told as if it went on, until the next step.
                Status::Running => "Running",
                Status::Done if !failed(item) => "Running",
                Status::Done => "Ran",
                Status::Failed => "Failed",
                Status::Cancelled if tool.declined => "Declined",
                Status::Cancelled => "Stopped",
            };
            let program = program::name(&tool.subject);
            format!("{how} {}", program.as_deref().unwrap_or("command"))
        }
        _ => row_line(item, root, false),
    }
}

fn tool_line(tool: &Tool, status: Status, root: Option<&str>) -> String {
    if let Some(call) = &tool.own {
        let title = call.thread_read().and_then(|(_, title)| title);
        return title.map_or_else(|| call.sentence(), |title| call.thread_sentence(title));
    }
    if let Some(words) = tool.other.as_ref().and_then(|other| other.heading.clone()) {
        return words;
    }
    let (words, subject) = titles::heading(tool, status);
    let with_subject = || match subject.is_empty() {
        true => words.to_string(),
        false => format!("{words} {subject}"),
    };
    match action(tool) {
        // The command says more than "Ran command"; a description stands alone.
        Action::Command if tool.kind == ToolKind::Command => match subject.is_empty() {
            true => words.into_owned(),
            false => subject.into_owned(),
        },
        Action::Edit if !subject.is_empty() => format!("{words} {}", seen_from(&subject, root)),
        Action::Read => match read_path(tool) {
            Some(path) => format!("Read {}", seen_from(path, root)),
            // What showed a picture that only the server names.
            None if tool.viewed.is_some() => {
                let mut letters = tool.title.chars();
                let first = letters.next().into_iter().flat_map(char::to_uppercase);
                first.chain(letters).collect()
            }
            None => "Read file".to_owned(),
        },
        Action::Search | Action::Files => searched(tool).unwrap_or_else(with_subject),
        _ => with_subject(),
    }
}

/// What an open file change names: the one file it changed, or a line for each change of it (the
/// web app's `fileChangeInspectorPaths`). A path from the thread's folder is given whole.
#[must_use]
pub fn changed(tool: &Tool, root: Option<&str>) -> (Option<String>, Vec<String>) {
    let whole = |path: &str| whole_path(path, root);
    let says = |more: &Option<String>| more.as_deref().is_some_and(|more| !more.is_empty());
    let change = |one: &FileOperation| {
        let kinds = [&one.file_type, &one.mime_type];
        let kinds = kinds.into_iter().filter_map(|kind| kind.as_deref());
        let kinds: Vec<&str> = kinds.filter(|kind| !kind.is_empty()).collect();
        let kinds = match kinds.is_empty() {
            true => String::new(),
            false => format!(" ({})", kinds.join(", ")),
        };
        let operation = one.operation.as_deref().unwrap_or_default();
        let path = whole(&one.path);
        match one.old_path.as_deref().filter(|old| !old.is_empty()) {
            Some(old) => format!("{operation} {} → {path}{kinds}", whole(old)),
            None => format!("{operation} {path}{kinds}"),
        }
    };
    match tool.changes.as_slice() {
        [] => (Some(whole(&tool.subject)), Vec::new()),
        // A plain edit of one file is that file.
        [one]
            if !says(&one.old_path)
                && !says(&one.file_type)
                && !says(&one.mime_type)
                && matches!(one.operation.as_deref(), Some("update" | "modify")) =>
        {
            (Some(whole(&one.path)), Vec::new())
        }
        changes => (None, changes.iter().map(change).collect()),
    }
}

/// `resolveWorkspaceFilePath`, for Unix and Windows folders.
#[must_use]
pub fn whole_path(path: &str, root: Option<&str>) -> String {
    let drive = |path: &str| {
        let mut signs = path.chars();
        let letter = signs.next().is_some_and(|sign| sign.is_ascii_alphabetic());
        letter && signs.next() == Some(':') && matches!(signs.next(), None | Some('/' | '\\'))
    };
    let windows = |path: &str| path.starts_with("\\\\") || drive(path);
    let whole = path.starts_with('/') || path.starts_with("~/") || path.starts_with("~\\");
    match root.filter(|root| !root.is_empty()) {
        Some(root) if !whole && !windows(path) => match windows(root) {
            true => {
                let root = root.trim_end_matches(['/', '\\']);
                format!("{root}\\{}", path.replace('/', "\\"))
            }
            false => format!("{}/{path}", root.trim_end_matches('/')),
        },
        _ => path.to_owned(),
    }
}

/// Whether a row's words name the file, by its path or the end of it (`labelNamesFile`).
#[must_use]
pub fn names_file(label: &str, path: &str) -> bool {
    let label = format!(" {} ", label.trim().replace('\\', "/"));
    let path = path.replace('\\', "/");
    let tails = std::iter::once(0).chain(path.match_indices('/').map(|(at, _)| at + 1));
    tails
        .filter(|start| *start < path.len())
        .any(|start| label.contains(&format!(" {} ", &path[start..])))
}

/// Whether the step went wrong.
#[must_use]
pub fn failed(item: &Item) -> bool {
    item.status == Status::Failed
        || matches!(&item.kind, Kind::Tool(tool) if tool.exit_code.is_some_and(|code| code != 0)
            || tool.own.as_ref().is_some_and(|call| call.failed()))
}

#[must_use]
pub fn sign(item: &Item) -> Sign {
    match &item.kind {
        Kind::Reasoning { .. } => Sign::Thought,
        Kind::Tool(tool) => Sign::One(action(tool)),
        _ => Sign::Mixed,
    }
}

fn source(tool: &Tool) -> Option<&Source> {
    tool.other.as_ref()?.source.as_ref()
}

fn another(item: &Item) -> bool {
    matches!(&item.kind, Kind::Tool(tool) if source(tool).is_some())
}

/// The sign of a line that stands for all of `items`.
#[must_use]
pub fn group_sign(items: &[Arc<Item>]) -> Sign {
    let mut tools = items
        .iter()
        .filter(|item| matches!(item.kind, Kind::Tool(_)))
        .map(|item| sign(item));
    let Some(first) = tools.next() else {
        return Sign::Thought;
    };
    match tools.all(|sign| sign == first) {
        // The web app has its own mark on one call, and the sign of several tools on several.
        true if first == Sign::One(Action::Own(Icon::Own)) => Sign::Mixed,
        true if first == Sign::One(Action::Other) && items.iter().any(|item| another(item)) => {
            Sign::Mixed
        }
        true => first,
        false => Sign::Mixed,
    }
}

fn counted(action: Action, count: usize) -> String {
    let s = if count == 1 { "" } else { "s" };
    let times = if count == 1 { "time" } else { "times" };
    match action {
        Action::Command => format!("Ran {count} command{s}"),
        Action::Edit => format!("Changed {count} file{s}"),
        Action::Read => format!("Read {count} file{s}"),
        Action::Search => format!("Searched code {count} {times}"),
        Action::Files => "Searched files".to_owned(),
        Action::Web => format!("Searched the web {count} {times}"),
        Action::Own(_) | Action::Other => format!("Used {count} tool{s}"),
    }
}

/// Which steps are told first: what changes things, then what looks, then the rest.
fn rank(action: Action) -> u8 {
    match action {
        Action::Command | Action::Edit => 0,
        Action::Read | Action::Search | Action::Files | Action::Web => 1,
        Action::Own(_) | Action::Other => 2,
    }
}

/// Which steps one part of a line tells: those of one sort, or one action of the server's tools.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Sort(Action),
    Own(&'static str),
}

/// The files that a change or a look at one names (`toolGroupEntryFiles`).
fn files(action: Action, tool: &Tool) -> Vec<&str> {
    match action {
        Action::Read => read_path(tool).into_iter().collect(),
        _ => changed_files(tool),
    }
}

/// Several steps in one line: the two that matter most, and how many more there were.
#[must_use]
pub fn summary(items: &[Arc<Item>]) -> String {
    let tools = || {
        items.iter().filter_map(|item| match &item.kind {
            Kind::Tool(tool) => Some(tool),
            _ => None,
        })
    };
    // Approvals report on other steps and reasoning is none: neither is counted.
    let steps = tools().count();
    if steps == 0 {
        let thoughts = items.iter();
        let thoughts = thoughts.filter(|item| matches!(item.kind, Kind::Reasoning { .. }));
        return match thoughts.count() {
            0 => format!("{} steps", items.len()),
            1 => "Thought".to_owned(),
            many => format!("Thought (×{many})"),
        };
    }
    let mut groups: Vec<(Group, u8, Vec<&Tool>)> = Vec::new();
    // Steps that say whose they are, are told by those names alone.
    let used = other_tools::used(tools().filter_map(source));
    let sourced = tools().filter(|tool| source(tool).is_some()).count();
    for tool in tools().filter(|tool| source(tool).is_none()) {
        let (of, rank) = match &tool.own {
            Some(call) => (Group::Own(call.action()), call.rank()),
            None => (Group::Sort(action(tool)), rank(action(tool))),
        };
        match groups.iter_mut().find(|(group, ..)| *group == of) {
            Some((.., group)) => group.push(tool),
            None => groups.push((of, rank, vec![tool])),
        }
    }
    let mut picked: Vec<usize> = (0..groups.len()).collect();
    picked.sort_by_key(|&index| (groups[index].1, index));
    picked.truncate(2);
    picked.sort_unstable();
    let mut told = 0;
    let mut labels: Vec<String> = picked
        .iter()
        .map(|&index| {
            let (of, _, group) = &groups[index];
            told += group.len();
            let action = match of {
                Group::Own(action) => {
                    let calls: Vec<_> = { group.iter() }
                        .filter_map(|tool| tool.own.as_deref())
                        .collect();
                    return tool_sentences::summary(action, &calls).0;
                }
                Group::Sort(action) => action,
            };
            // A file changed twice is one file.
            let count = match action {
                Action::Edit | Action::Read => {
                    let nameless = { group.iter() }.filter(|tool| files(*action, tool).is_empty());
                    let named = group.iter().flat_map(|tool| files(*action, tool));
                    named.collect::<HashSet<&str>>().len() + nameless.count()
                }
                _ => group.len(),
            };
            counted(*action, count)
        })
        .collect();
    let rest = steps - sourced - told;
    if rest > 0 {
        let s = if rest == 1 { "" } else { "s" };
        labels.push(format!("Performed {rest} other action{s}"));
    }
    if let Some(used) = used {
        labels.insert(0, used);
    }
    for label in labels.iter_mut().skip(1) {
        let mut letters = label.chars();
        if let Some(first) = letters.next() {
            *label = first.to_lowercase().chain(letters).collect();
        }
    }
    match labels.as_slice() {
        [first, second] => format!("{first} and {second}"),
        [before @ .., last] if !before.is_empty() => {
            format!("{}, and {last}", before.join(", "))
        }
        _ => labels.concat(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_of_a_thought_has_no_marks_of_a_list_a_heading_or_a_link() {
        for (thought, line) in [
            ("1. Read the config first. Then", "Read the config first."),
            ("## Plan\nLook", "Plan Look"),
            ("See [docs](https://a.example/b.html) now", "See docs now"),
        ] {
            assert_eq!(thought_line(thought), line);
        }
    }

    fn step(title: &str, kind: ToolKind, subject: &str, args: &[(&str, &str)]) -> Arc<Item> {
        let tool = Tool {
            kind,
            title: title.into(),
            subject: subject.into(),
            output: String::new(),
            lines: None,
            exit_code: None,
            args: { args.iter() }
                .map(|(name, value)| ((*name).into(), (*value).into()))
                .collect(),
            omitted: false,
            description: String::new(),
            declined: false,
            pictures: 0,
            viewed: None,
            changes: Vec::new(),
            found: Vec::new(),
            own: None,
            other: None,
        };
        Arc::new(Item {
            id: subject.into(),
            run: None,
            status: Status::Done,
            ending: None,
            started: None,
            completed: None,
            kind: Kind::Tool(tool),
            message: None,
        })
    }

    fn other(name: &str, args: &[(&str, &str)]) -> Arc<Item> {
        step(name, ToolKind::Other, "", args)
    }

    #[test]
    fn each_step_is_worded_as_in_the_web_app() {
        let root = Some("/home/u/lighthouse");
        let read = other("Read", &[("file_path", "/home/u/lighthouse/src/signal.rs")]);
        assert_eq!(line(&read, root), "Read lighthouse/src/signal.rs");
        let grep = other("Grep", &[("path", "src"), ("pattern", "drawBuoy")]);
        assert_eq!(line(&grep, root), "Searched drawBuoy in src");
        let glob = other("Glob", &[("pattern", "*.rs")]);
        assert_eq!(line(&glob, root), "Searched files *.rs");
        let edit = step("Edited", ToolKind::Edit, "src/signal.rs", &[]);
        assert_eq!(line(&edit, root), "Edited lighthouse/src/signal.rs");
        assert_eq!(line(&other("TodoWrite", &[]), root), "TodoWrite");
        let run = step("Ran command", ToolKind::Command, "cargo test", &[]);
        assert_eq!(line(&run, root), "cargo test");
    }

    #[test]
    fn several_steps_are_told_by_the_two_that_matter() {
        let items = [
            other("TodoWrite", &[]),
            other("Grep", &[("pattern", "x")]),
            other("Read", &[("file_path", "a.rs")]),
            step("Edited", ToolKind::Edit, "a.rs", &[]),
            step("Ran command", ToolKind::Command, "cargo test", &[]),
        ];
        assert_eq!(
            summary(&items),
            "Changed 1 file, ran 1 command, and performed 3 other actions"
        );
        assert_eq!(group_sign(&items), Sign::Mixed);
        let reads = [
            other("Read", &[("file_path", "a.rs")]),
            other("Read", &[("file_path", "a.rs")]),
            other("Read", &[("file_path", "b.rs")]),
        ];
        assert_eq!(summary(&reads), "Read 2 files");
        assert_eq!(group_sign(&reads), Sign::One(Action::Read));
        assert_eq!(summary(&items[2..4]), "Read 1 file and changed 1 file");
    }

    /// The steps of `step_words.mjs`, alone, in an opened group, as what a turn does right now and
    /// as the last of two.
    #[test]
    fn each_step_has_the_words_and_the_sign_that_refurnish_gives_it() {
        use crate::thread::ThreadFold;
        use serde_json::{Value, json};

        let root = Some("/home/someone/garden");
        let cases = include_str!("../tests/upstream/expected/step_words.json");
        let cases: Vec<Value> = serde_json::from_str(cases).unwrap();
        assert!(cases.len() > 30, "{}", cases.len());
        // Named as the agent named it, with what it was called with: the web app's title of a tool.
        let named_otherwise = [
            "a tool",
            "a tool that failed",
            "a picture looked at",
            "a picture looked at by imageView",
        ];
        let mut wrong = Vec::new();
        for case in &cases {
            let mut before = cases[0]["item"].clone();
            (before["id"], before["input"]) = (json!("before"), json!("ls beds"));
            let items = [before, case["item"].clone()];
            let visible: Vec<Value> = { items.iter().enumerate() }
                .map(|(position, item)| {
                    json!({"position": position, "visibility": "local", "sourceThreadId": "t",
                        "sourceItemId": item["id"], "item": item})
                })
                .collect();
            let run = json!({"id": "r1", "ordinal": 1, "status": "running", "userMessageId": null,
                "requestedAt": items[0]["startedAt"], "startedAt": items[0]["startedAt"]});
            let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
                "runs": [run], "attempts": [], "turnItems": items, "visibleTurnItems": visible}});
            let mut fold = ThreadFold::new("t");
            fold.apply(serde_json::from_value(snapshot).unwrap())
                .unwrap();
            let steps = fold.view().items.to_vec();
            let [_, step] = steps.as_slice() else {
                panic!("{} steps", steps.len());
            };
            let Kind::Tool(tool) = &step.kind else {
                panic!("{}", case["name"]);
            };
            let sort = match action(tool) {
                Action::Command => "command",
                Action::Edit => "edit",
                Action::Read => "read",
                Action::Search => "code-search",
                Action::Files => "file-search",
                Action::Web => "search",
                Action::Other | Action::Own(_) => "other",
            };
            let words = [
                ("single", row_line(step, root, true)),
                ("member", row_line(step, root, false)),
                ("live", live_line(step, root)),
            ];
            let name = case["name"].as_str().unwrap();
            let words = words
                .into_iter()
                .filter(|_| !named_otherwise.contains(&name));
            let group = json!({"words": summary(&steps), "failed": failed(step)});
            let ours = words.map(|(place, words)| (place, json!(words))).chain([
                ("action", json!(sort)),
                ("failed", json!(failed(step))),
                ("group", group),
            ]);
            for (place, ours) in ours {
                // One under way has no place in a finished turn.
                let theirs = case.get(place).filter(|theirs| !theirs.is_null());
                if theirs.is_some_and(|theirs| *theirs != ours) {
                    wrong.push(format!("{name}, {place}: {ours}, not {}", case[place]));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// What `tests/upstream/file-change.mjs` recorded of the web app's own code.
    #[test]
    fn a_file_change_names_what_the_web_app_names() {
        let recorded = include_str!("../tests/upstream/expected/file-change.json");
        let recorded: serde_json::Value = serde_json::from_str(recorded).unwrap();
        for case in recorded["changes"].as_array().unwrap() {
            let tool = Tool {
                kind: ToolKind::Edit,
                title: "Edited".into(),
                subject: case["fileName"].as_str().unwrap().into(),
                output: String::new(),
                lines: None,
                exit_code: None,
                args: Vec::new(),
                omitted: false,
                description: String::new(),
                declined: false,
                pictures: 0,
                found: Vec::new(),
                viewed: None,
                changes: serde_json::from_value(case["changes"].clone()).unwrap(),
                own: None,
                other: None,
            };
            let (path, lines) = changed(&tool, case["root"].as_str());
            assert_eq!(path.as_deref(), case["filePath"].as_str(), "{case}");
            assert_eq!(serde_json::json!(lines), case["lines"], "{case}");
        }
        for case in recorded["labels"].as_array().unwrap() {
            let said = |name: &str| case[name].as_str().unwrap();
            let names = names_file(said("label"), said("path"));
            assert_eq!(Some(names), case["names"].as_bool(), "{case}");
        }
    }
}
