//! The server says "T3 Code", or only "T3", on the wire, as upstream does; talia's own app
//! shows the sentences about the running program with talia
//! (`native/crates/client/src/own_words.rs`). A sentence that is changed or new
//! in the source has to be in its table too, or here with the reason why not.

use std::collections::HashSet;

use crate::certificates::without_tests;
use crate::names::files;

const TABLE: &str = include_str!("../../../../native/crates/client/src/own_words.txt");

/// What the sentences about SSH are put together with.
const HERE: &str = "the machine running this T3 Code server";

/// Crates whose own words speak of T3 Code, the other program.
const OF_THE_OTHER: &[&str] = &[
    "talia-agent-names/",
    "talia-cli/",
    "talia-import/",
    "talia-install-",
    "talia-server/",
];

const NAME: &str = "a name: of a client, an author, a session or an app on GitHub";
const TOOL: &str = "an answer to an agent: `talia-agent-names` renames it";
const PAGE: &str = "a page in the browser, not in the app";
const OTHER: &str = "speaks of T3 Code, the other program";
const THEIR_TEAM: &str = "goes to the people who make T3 Code";
const LOG: &str = "stands only in the log";

/// A file, how the text in it begins, and why the app does not change it.
const STAY: &[(&str, &str, &str)] = &[
    (
        "talia-acp/src/prompt.rs",
        "<runtime_info>",
        "told to the agent",
    ),
    ("talia-auth/src/links.rs", "T3 Code client", NAME),
    (
        "talia-claude/src/compaction/transcript.rs",
        "T3 Code (background compaction)",
        NAME,
    ),
    (
        "talia-claude/src/old_names.rs",
        "\n\nTalia does not change your files.",
        OTHER,
    ),
    ("talia-devices/src/eas/sessions.rs", "T3 Code · {}", NAME),
    (
        "talia-devices/src/ssh/probe.rs",
        HERE,
        "a part of the sentences about SSH, which are in the table",
    ),
    (
        "talia-feedback/src/submit.rs",
        "Agent feedback is off.",
        TOOL,
    ),
    ("talia-handoff/src/git/pack.rs", "T3 Code handoff", NAME),
    ("talia-mcp/src/caller.rs", "{operation} acts as", TOOL),
    ("talia-mcp/src/relay.rs", "A valid T3 Code MCP", TOOL),
    ("talia-mcp/src/relay.rs", "Sign in to {name}", TOOL),
    ("talia-mcp/src/tools/forge.rs", "T3 Code has no", TOOL),
    ("talia-mcp/src/tools/import.rs", "Tell the user", TOOL),
    ("talia-mcp/src/tools/import.rs", "T3 Code is not at", OTHER),
    ("talia-mcp/src/tools/widgets.rs", "Saved. On their", TOOL),
    ("talia-opencode/src/ledger.rs", "Stopping {} left", LOG),
    ("talia-opencode/src/text.rs", "T3 Code {}", NAME),
    (
        "talia-opencode/src/v2/session/mod.rs",
        "could not add T3 Code's MCP server",
        LOG,
    ),
    ("talia-opencode/src/v2/text.rs", "T3 Code {}", NAME),
    ("talia-peers/src/accept/mod.rs", "This T3 Code server", PAGE),
    ("talia-peers/src/links/mod.rs", "T3 Code · ", NAME),
    (
        "talia-preview/src/browser/automation.rs",
        "The desktop app did not take this tab",
        TOOL,
    ),
    (
        "talia-preview/src/browser/snapshot.rs",
        "The browser is not producing",
        TOOL,
    ),
    (
        "talia-projects/src/history/import/parse.rs",
        "T3 Code (background compaction)",
        NAME,
    ),
    (
        "talia-projects/src/names.rs",
        "<img src=",
        "the README of a new project: a file, as it was written",
    ),
    (
        "talia-pull-requests/src/github/app.rs",
        "T3 Code for GitHub",
        NAME,
    ),
    (
        "talia-pull-requests/src/github/errors.rs",
        "Could not refresh the T3 Code for GitHub",
        NAME,
    ),
    (
        "talia-rules/src/pull_request_wakes.rs",
        "T3 Code wakes",
        "looks for what an older version stored",
    ),
    ("talia-service/src/ahead.rs", "{organization}", OTHER),
    ("talia-speech/src/http/sign_in.rs", "T3 Code ({})", NAME),
    (
        "talia-speech/src/http/sign_in.rs",
        "Return to T3 Code.",
        PAGE,
    ),
    (
        "talia-speech/src/http/sign_in.rs",
        "OpenRouter didn’t send",
        PAGE,
    ),
    ("talia-store/src/doctor.rs", "T3 Code from before", OTHER),
    ("talia-vcs/src/cleanup.rs", "in a folder that", OTHER),
    ("talia-vcs/src/neighbours.rs", "Could not check", OTHER),
    ("talia-vcs/src/neighbours.rs", "The worktree is in", OTHER),
    ("talia-workflows/src/service.rs", "T3 Code client", NAME),
    (
        "talia-cmd-delegation/src/tools/modes.rs",
        "Option {} sets",
        TOOL,
    ),
    (
        "talia-feedback/src/card.rs",
        "Feedback for the T3 team",
        THEIR_TEAM,
    ),
    (
        "talia-host/src/keep_awake.rs",
        "$t = Add-Type",
        "a command for Windows, which nobody reads",
    ),
    ("talia-mcp/src/tools/access.rs", "Pass projectId", TOOL),
    ("talia-mcp/src/tools/access.rs", "Pass threadId", TOOL),
    ("talia-mcp/src/tools/forge.rs", "This tool requires", TOOL),
    ("talia-mcp/src/tools/handoff.rs", "Only an agent", TOOL),
    ("talia-mcp/src/tools/html.rs", "T3's headless browser", TOOL),
    ("talia-mcp/src/tools/issues.rs", "Pass threadId", TOOL),
    ("talia-mcp/src/tools/issues.rs", "Pass projectId", TOOL),
    ("talia-mcp/src/tools/issues.rs", "Pass either url", TOOL),
    (
        "talia-mcp/src/tools/schedules.rs",
        "bindToCurrentThread",
        TOOL,
    ),
    (
        "talia-mcp/src/tools/threads/configure.rs",
        "Option {id} sets",
        TOOL,
    ),
    (
        "talia-mcp/src/tools/threads/item.rs",
        "Asked the user to approve",
        TOOL,
    ),
    (
        "talia-mcp/src/tools/threads/list.rs",
        "Pass projectId",
        TOOL,
    ),
    (
        "talia-projects/src/managed.rs",
        "could not check the T3 home",
        LOG,
    ),
    ("talia-web/src/environment.rs", "T3 environment", NAME),
];

/// The texts between quotes in the code of a file, as the program has them.
fn texts(code: &str) -> Vec<String> {
    let lines = code.lines();
    let lines = lines.filter(|line| !line.trim_start().starts_with("//"));
    let code: String = lines.flat_map(|line| [line, "\n"]).collect();
    let mut found = Vec::new();
    let mut before = ' ';
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '"' {
            // One between apostrophes is a character.
            if c == '\\' {
                chars.next();
            }
            before = c;
            continue;
        }
        if before == '\'' && chars.peek() == Some(&'\'') {
            continue;
        }
        let raw = before == 'r' || before == '#';
        let hashed = before == '#';
        let mut text = String::new();
        while let Some(c) = chars.next() {
            match c {
                '"' if !hashed => break,
                '"' if chars.peek() == Some(&'#') => break,
                '\\' if !raw => match chars.next() {
                    Some('\n') => while chars.next_if(|c| c.is_whitespace()).is_some() {},
                    Some('n') => text.push('\n'),
                    Some(c) => text.push(c),
                    None => break,
                },
                c => text.push(c),
            }
        }
        found.push(text);
        before = '"';
    }
    found
}

/// What the server says where a credential does not reach: the sentence of each
/// stands in the table with this one behind it too.
const STAKES: &str = " Until then T3 Code's own features stay broken for this repository, even if gh in a shell works, so the user needs to know.";

/// Sentences that stand in data.
const DATA: &str = include_str!("../../../talia-providers/data/disabled.json");

/// Whether a text has the name as a word, with "Code" or without.
fn names_it(text: &str) -> bool {
    text.match_indices("T3").any(|(at, name)| {
        let (before, after) = (&text[..at], &text[at + name.len()..]);
        !before.ends_with(char::is_alphanumeric)
            && (after.starts_with(' ') || after.starts_with("'s"))
    })
}

fn table() -> impl Iterator<Item = &'static str> {
    let lines = TABLE.lines();
    let lines = lines.filter(|line| !line.is_empty() && !line.starts_with('#'));
    let lines = lines.map(|line| line.trim_matches('…'));
    lines.map(|line| line.strip_suffix(STAKES).unwrap_or(line))
}

#[test]
fn a_sentence_that_names_the_running_program_is_known_to_the_app() {
    let files = files();
    assert!(files.len() > 500, "the crates were not found");
    let known: HashSet<&str> = table().collect();
    let mut stood = HashSet::new();
    let mut stayed = HashSet::new();
    let mut unknown = Vec::new();
    let data = (
        "talia-providers/data/disabled.json".to_owned(),
        DATA.to_owned(),
    );
    for (name, text) in files.iter().chain([&data]) {
        let other = OF_THE_OTHER.iter().any(|of| name.starts_with(of));
        if other || !text.contains("T3") {
            continue;
        }
        for text in texts(&without_tests(text)) {
            let text = text.replace("{here}", HERE);
            if known.contains(text.as_str()) {
                stood.insert(text);
                continue;
            }
            // Alone it is a name.
            if !names_it(&text) || text == "T3 Code" {
                continue;
            }
            let stays =
                |(file, start, _): &(&str, &str, &str)| name == file && text.starts_with(start);
            match STAY.iter().position(stays) {
                Some(at) => {
                    stayed.insert(at);
                }
                None => unknown.push(format!("{name}: {text}")),
            }
        }
    }
    assert!(
        unknown.is_empty(),
        "put these into native/crates/client/src/own_words.txt, or into STAY here:\n{}",
        unknown.join("\n")
    );
    let gone: Vec<&str> = known
        .into_iter()
        .filter(|it| !stood.contains(*it))
        .collect();
    assert!(
        gone.is_empty(),
        "no source says these any more; correct them in native/crates/client/src/own_words.txt:\n{}",
        gone.join("\n")
    );
    let gone: Vec<_> = { STAY.iter().enumerate() }
        .filter(|(at, _)| !stayed.contains(at))
        .map(|(_, stay)| stay)
        .collect();
    assert!(gone.is_empty(), "take these out of STAY: {gone:?}");
}

#[test]
fn the_texts_of_a_file_are_read_as_the_program_has_them() {
    let code = "let a = \"one \\\n      two \\\"three\\\"\";\n// \"no\nlet q = '\"';\nlet b = r#\"a \"b\" \\d\"#;\nlet c = r\"\\s\";";
    assert_eq!(texts(code), ["one two \"three\"", "a \"b\" \\d", "\\s"]);
}
