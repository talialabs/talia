//! An agent of a thread here reads talia's name and its tools' without `t3_`
//! (`talia-agent-names`). Texts recorded from upstream and answers of tools are
//! renamed on their way out, and the crates test that; a sentence that is
//! written in the source and goes to an agent as it is has to be right itself.

use std::path::{Path, PathBuf};

use crate::defaults::sources;

/// Files whose sentences may name a tool as upstream does, with what renames
/// them. A folder ends with `/`.
const RENAMED_LATER: &[(&str, &str)] = &[
    ("talia-agent-names/src/", "the names themselves"),
    (
        "talia-acp/src/model.rs",
        "reads names that an agent made of ours",
    ),
    (
        "talia-codex/src/old_names.rs",
        "tells a person what was renamed",
    ),
    (
        "talia-claude/src/old_names.rs",
        "tells a person what was renamed",
    ),
    ("talia-mcp/src/", "answers of tools: `words::for_agent`"),
    ("talia-cmd-delegation/src/tools/", "answers of tools"),
    ("talia-cmd-message/src/steer.rs", "answers of tools"),
    ("talia-handoff/src/", "answers of tools"),
    ("talia-peers/src/links/mod.rs", "answers of tools"),
    ("talia-preview/src/", "answers of tools"),
    ("talia-widgets/src/service.rs", "answers of tools"),
    (
        "talia-peers/src/calls/forward.rs",
        "reads a linked machine's words",
    ),
    ("talia-provider/src/mcp.rs", "every driver renames it"),
    (
        "talia-opencode/src/v2/session/mod.rs",
        "renamed where it is joined",
    ),
];

/// In `talia-mcp`, but no answer: a wake, which is stored and sent as it is.
const NOT_LATER: &[&str] = &["talia-mcp/src/tools/threads/notice.rs"];

/// Files that write to an agent. None of them says upstream's name either.
const TO_AGENTS: &[&str] = &[
    "talia-cmd-delegation/src/questions.rs",
    "talia-cmd-queue/src/ended.rs",
    "talia-launch/src/title/prompt.rs",
    "talia-mcp/src/tools/threads/notice.rs",
    "talia-peers/src/requests/mod.rs",
    "talia-peers/src/tasks/questions.rs",
    "talia-pull-requests/src/watch/message.rs",
    "talia-pull-requests/src/watch/watcher.rs",
    "talia-rules/src/composer_context.rs",
    "talia-rules/src/handoff.rs",
    "talia-rules/src/history.rs",
    "talia-rules/src/mailbox.rs",
    "talia-rules/src/pull_request_wakes.rs",
    "talia-rules/src/restart.rs",
    "talia-turn-start/src/delivery.rs",
    "talia-turn-start/src/notes.rs",
    "talia-turn-start/src/prompt.rs",
];

/// Lines that look for what an older version stored; nobody is told it.
const READS_OLDER: &[&str] = &[r#"closing.replace("talia wakes", "T3 Code wakes")"#];

/// What begins like a tool of upstream's and is none.
const NO_TOOLS: &[&str] = &["t3_code", "t3_context", "t3_guest_", "t3_home"];

/// The code of a file: no comments, and nothing behind its tests.
fn code(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let text = text.split("#[cfg(test)]").next().unwrap_or_default();
    let lines = text.lines().enumerate().map(|(at, line)| (at + 1, line));
    lines.filter(|(_, line)| !line.trim_start().starts_with("//"))
}

/// Whether a line names a tool of upstream's within a sentence. The name alone
/// between quotes is how the server knows the tool.
fn names_a_tool(line: &str) -> bool {
    line.match_indices("t3_").any(|(at, _)| {
        let (before, rest) = line.split_at(at);
        let goes_on = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if before.ends_with(goes_on) || NO_TOOLS.iter().any(|it| rest.starts_with(it)) {
            return false;
        }
        let end = rest.find(|c| !goes_on(c)).unwrap_or(rest.len());
        !(before.ends_with('"') && rest[end..].starts_with('"'))
    })
}

pub fn files() -> Vec<(String, String)> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(&crates).into_iter().flatten().flatten() {
        if entry.file_name() != "talia-source-rules" {
            sources(&entry.path().join("src"), &mut found);
        }
    }
    let named = found.into_iter().filter_map(|path| {
        let name = path.strip_prefix(&crates).ok()?.to_str()?.to_owned();
        let of_tests = name.split(['/', '.']).any(|part| part.contains("tests"));
        (!of_tests).then(|| Some((name, std::fs::read_to_string(path).ok()?)))?
    });
    named.collect()
}

#[test]
fn no_sentence_to_an_agent_names_a_tool_as_upstream_does() {
    let files = files();
    assert!(files.len() > 500, "the crates were not found");
    let mut wrong = Vec::new();
    for (name, text) in &files {
        let later = RENAMED_LATER
            .iter()
            .any(|(place, _)| name.starts_with(place));
        if later && !NOT_LATER.contains(&name.as_str()) {
            continue;
        }
        let found = code(text).filter(|(_, line)| names_a_tool(line));
        wrong.extend(found.map(|(at, line)| format!("{name}:{at}: {}", line.trim())));
    }
    assert!(
        wrong.is_empty(),
        "agents know these tools by other names (crates/talia-agent-names/data/tools.txt):\n{}",
        wrong.join("\n")
    );
}

#[test]
fn what_is_written_to_an_agent_names_talia() {
    let files = files();
    for wanted in TO_AGENTS {
        let (name, text) = { files.iter().find(|(name, _)| name == wanted) }
            .unwrap_or_else(|| panic!("{wanted} is gone: take it out of the list"));
        let told = code(text).filter(|(_, line)| !READS_OLDER.iter().any(|it| line.contains(it)));
        for (at, line) in told {
            let old = ["T3 Code", "T3 server", "T3 thread", "t3-code"];
            let old = old.iter().find(|old| line.contains(*old));
            assert_eq!(old, None, "{name}:{at}: {}", line.trim());
        }
    }
}
