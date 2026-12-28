use std::collections::HashSet;

use serde_json::json;

use super::*;

#[test]
fn every_tool_has_one_name_of_its_own() {
    let all: Vec<_> = tools().collect();
    let names: HashSet<_> = all.iter().map(|(_, shown)| shown).collect();
    assert_eq!(names.len(), all.len());
    for (upstreams, talias) in all {
        assert_eq!(shown(upstreams), talias);
        assert_eq!(stored(talias), upstreams);
        // An agent from before the renaming.
        assert_eq!(stored(upstreams), upstreams);
        assert_eq!(old_name(talias), None, "{talias}");
        assert!(!talias.starts_with("talia_"), "{talias}");
    }
}

#[test]
fn a_call_is_stored_with_upstreams_names() {
    for (called, kept) in [
        ("mcp__talia__preview_status", "mcp__t3-code__preview_status"),
        ("mcp__talia__thread_send", "mcp__t3-code__t3_thread_send"),
        ("mcp__talia__thread_queue", "mcp__t3-code__t3_queue"),
        (
            "mcp__talia-direct__thread_wait",
            "mcp__t3-code-direct__t3_thread_wait",
        ),
        (
            "mcp__t3-code__t3_thread_send",
            "mcp__t3-code__t3_thread_send",
        ),
        (
            "mcp__talia-tools__thread_send",
            "mcp__talia-tools__thread_send",
        ),
        ("mcp__other__thread_send", "mcp__other__thread_send"),
        ("thread_send", "thread_send"),
        ("Bash", "Bash"),
    ] {
        assert_eq!(stored_call(called), kept, "{called}");
    }
    assert_eq!(
        shown_call("mcp__t3-code__t3_queue"),
        "mcp__talia__thread_queue"
    );
    assert_eq!(shown_call("mcp__other__t3_queue"), "mcp__other__t3_queue");
}

#[test]
fn the_servers_words_say_talia() {
    for (upstreams, talias) in [
        (
            "You are running in T3 Code through",
            "You are running in talia through",
        ),
        (
            "so the user can open it in T3 Code's viewer",
            "so the user can open it in talia's viewer",
        ),
        (
            "need no T3 tools.\n\n- a T3 thread",
            "need no talia tools.\n\n- a talia thread",
        ),
        ("T3 wakes you", "talia wakes you"),
        ("with T3 Connect and", "with Talia Connect and"),
        (
            "Call `t3_queue` or `t3_thread_read`, t3_thread_wait.",
            "Call `thread_queue` or `thread_read`, thread_wait.",
        ),
        (
            "select:mcp__t3-code__device_list,mcp__t3-code__t3_queue`",
            "select:mcp__talia__device_list,mcp__talia__thread_queue`",
        ),
        ("the `t3_widget_*` tools", "the `widget_*` tools"),
        ("all of mcp__t3-code__*", "all of mcp__talia__*"),
        (
            "[T3 Code: the agent in T3 thread \"a\"",
            "[talia: the agent in talia thread \"a\"",
        ),
        (
            "a T3 tool or `t3` command, `t3 doctor`",
            "a talia tool or `talia` command, `talia doctor`",
        ),
        (
            "from the user's instructions; otherwise ask the user. Never guess an answer.",
            "from the user's instructions; otherwise ask the user with your question tool if you have one. Never guess an answer.",
        ),
        (
            "or the user's instructions. Otherwise ask the user first.",
            "or the user's instructions. Otherwise ask the user first, with your question tool if you have one.",
        ),
        (
            "<t3_code_instructions>\nx\n</t3_code_instructions>",
            "<talia_instructions>\nx\n</talia_instructions>",
        ),
        (
            "a tool of its `t3-code` server",
            "a tool of its `talia` server",
        ),
    ] {
        assert_eq!(text(upstreams), talias);
    }
}

#[test]
fn addresses_folders_and_variables_stay() {
    for words in [
        "~/.t3/worktrees",
        "/home/a/t3-code is no repository",
        "t3-code-wt",
        "T3CODE_THREAD_ID",
        "$T3_ACP_MCP_NODE",
        "[a](t3-thread://v2/x)",
        "https://t3.codes",
        "/Applications/T3 Code.app",
        "T3 Code for GitHub",
        "<t3_context version=\"1\">",
        "my_t3_thread_read",
        "at3_queue",
    ] {
        assert_eq!(text(words), words);
    }
}

#[test]
fn a_second_time_changes_nothing() {
    let mut once = json!({"a": ["T3 Code", {"t3_queue": "t3_queue"}, "otherwise ask the user, then", "Otherwise ask the user first."]});
    texts(&mut once);
    let first = "Otherwise ask the user first, with your question tool if you have one.";
    let asks = "otherwise ask the user with your question tool if you have one, then";
    assert_eq!(
        once,
        json!({"a": ["talia", {"t3_queue": "thread_queue"}, asks, first]})
    );
    let mut twice = once.clone();
    texts(&mut twice);
    assert_eq!(once, twice);
}

#[test]
fn a_joined_name_is_stored_with_upstreams_names() {
    for (called, kept) in [
        ("talia_thread_send", "t3-code_t3_thread_send"),
        ("talia_preview_open", "t3-code_preview_open"),
        (
            "talia-0123456789abcdef_thread_queue",
            "t3-code-0123456789abcdef_t3_queue",
        ),
        ("mcp__talia__thread_send", "mcp__t3-code__t3_thread_send"),
        ("t3-code_t3_thread_send", "t3-code_t3_thread_send"),
        // Another server, or no tool of talia's.
        ("talia-notes_thread_send", "talia-notes_thread_send"),
        ("talia_make_coffee", "talia_make_coffee"),
        ("talia", "talia"),
    ] {
        assert_eq!(stored_label(called), kept, "{called}");
    }
}
