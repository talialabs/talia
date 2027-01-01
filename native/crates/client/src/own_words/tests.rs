use serde_json::json;

use super::*;
use crate::settings::Config;

/// The restart's two sentences, as `talia-recovery` has them.
const STOPPED: &str = "T3 Code restarted and stopped background work";
const RESUMED: &str = "T3 Code restarted and resumed this turn";

/// A sentence with something in each of its holes. Other words before it end with a space, as they
/// do wherever the server puts some there ("Pi: …", "GitHub said: … T3 Code used …").
fn filled(line: &'static str, with: &str) -> String {
    let parts = parts(line);
    match parts.split_first() {
        Some((&"", rest)) if line.starts_with('…') && !with.is_empty() => {
            format!("{with} {}", rest.join(with))
        }
        _ => parts.join(with),
    }
}

#[test]
fn every_sentence_of_the_table_names_talia() {
    assert!(lines().count() > 90);
    for line in lines() {
        for with in ["", "Lantern 2.1", "two\nlines"] {
            let text = filled(line, with);
            let shown = said(&text);
            assert!(shown.to_lowercase().contains("talia"), "{line}");
            let rest = { shown.replace("T3 Code for GitHub", "") }
                .replace(" (or T3 Code)", "")
                // The server reads it by this name.
                .replace("T3CODE_SERVER_BROWSER_SANDBOX", "");
            assert!(!rest.contains("T3"), "{shown}");
            assert_eq!(said(&shown), shown, "a second time changes nothing");
        }
    }
}

#[test]
fn what_the_server_filled_in_stays() {
    for line in lines().filter(|line| parts(line).len() > 1) {
        // What is open at an end may not say it, as the next test has it.
        let parts = parts(line);
        let (last, rest) = parts.split_last().expect("words");
        let mut theirs = String::new();
        let mut inside = 0;
        for (at, words) in rest.iter().enumerate() {
            let is_open = |words: &str| !words.contains(char::is_alphanumeric);
            let ends = at == 0 && is_open(words) || at + 1 == rest.len() && is_open(last);
            inside += usize::from(!ends);
            theirs.push_str(words);
            theirs.push_str(match (ends, at) {
                (true, 0) => "Lantern ",
                (true, _) => "Lantern",
                (false, _) => "«T3 Code»",
            });
        }
        theirs.push_str(last);
        let shown = said(&theirs);
        assert_eq!(shown.matches("«T3 Code»").count(), inside, "{shown}");
        assert!(shown.to_lowercase().contains("talia"), "{shown}");
    }
}

#[test]
fn two_sentences_in_one_text_never_have_two_names() {
    let first = "Saved, but T3 Code couldn't sign out of the old address: ";
    for text in [
        format!("{first}T3 Code did not answer."),
        "T3 Code did not answer. T3 Code text generation cannot request user input.".to_owned(),
        format!("{first}T3 did not answer."),
    ] {
        assert_eq!(said(&text), text);
    }
    assert_eq!(
        said(&format!("{first}no answer.")),
        "Saved, but talia couldn't sign out of the old address: no answer."
    );
}

/// Every text that the server makes of what GitHub does not find; its own test holds them the same.
#[test]
fn what_github_does_not_find_says_talia_throughout() {
    let all: Vec<String> =
        serde_json::from_str(include_str!("not_found.json")).expect("a list of texts");
    assert_eq!(all.len(), 20);
    for theirs in all {
        let own = |text: &str| {
            text.replace("T3 Code for GitHub", "the app")
                .replace("T3 Code", "talia")
        };
        let shown = said(&theirs);
        assert_eq!(
            shown.replace("T3 Code for GitHub", "the app"),
            own(&theirs),
            "{theirs}"
        );
        assert!(shown.contains("Until then talia's own features"), "{shown}");
    }
}

#[test]
fn a_restart_is_told_of_talia() {
    assert_eq!(said(STOPPED), "talia restarted and stopped background work");
    assert_eq!(said(RESUMED), "talia restarted and resumed this turn");
}

#[test]
fn some_sentences_in_full() {
    for (theirs, shown) in [
        (
            "Codex is disabled in T3 Code settings.",
            "Codex is disabled in talia settings.",
        ),
        (
            "The turn failed. It was denied access to a file or folder (EPERM). On macOS, allow T3 \
             Code under System Settings > Privacy & Security > Files and Folders, or move the \
             project out of Desktop, Documents, or Downloads, then retry the turn.",
            "The turn failed. It was denied access to a file or folder (EPERM). On macOS, allow \
             talia (or T3 Code) under System Settings > Privacy & Security > Files and Folders, or move the \
             project out of Desktop, Documents, or Downloads, then retry the turn.",
        ),
        (
            "Could not reach me@attic from the machine running this T3 Code server: timed out. \
             Check that the host is on, its SSH server is running, and the address and port are \
             right.",
            "Could not reach me@attic from the machine running this talia server: timed out. \
             Check that the host is on, its SSH server is running, and the address and port are \
             right.",
        ),
        (
            "T3 could not install its headless browser: The disk is full. Try again.",
            "talia could not install its headless browser: The disk is full. Try again.",
        ),
        (
            "Could not save the browser in T3's home directory.",
            "Could not save the browser in talia's home directory.",
        ),
        (
            "T3 could not install its headless browser: Could not save the browser in T3's home \
             directory. Try again.",
            "talia could not install its headless browser: Could not save the browser in talia's \
             home directory. Try again.",
        ),
        (
            "Link this environment to T3 Connect first.",
            "Link this environment to Talia Connect first.",
        ),
        (
            "fatal: cannot remove a locked working tree (added by T3 Code). If T3 worktree creation \
             was interrupted, confirm this is still your lock and that Git and all hooks have \
             stopped. Save any local work, run 'git worktree unlock -- .' from the worktree root, \
             then retry cleanup.",
            "fatal: cannot remove a locked working tree (added by T3 Code). If talia worktree \
             creation was interrupted, confirm this is still your lock and that Git and all hooks \
             have stopped. Save any local work, run 'git worktree unlock -- .' from the worktree \
             root, then retry cleanup.",
        ),
        (
            "Workflows are off on this server. Turn them on in its Settings → Labs → Workflows, or \
             without a desktop, set \"workflowsEnabled\": true in userdata/settings.json in its T3 \
             home (~/.t3 by default).",
            "Workflows are off on this server. Turn them on in its Settings → Labs → Workflows, or \
             without a desktop, set \"workflowsEnabled\": true in userdata/settings.json in its \
             talia home (~/.talia by default).",
        ),
    ] {
        assert_eq!(said(theirs), shown);
    }
}

#[test]
fn words_that_are_no_sentence_of_the_server_stay() {
    for text in [
        "T3 Code",
        "T3",
        "Is T3 faster?",
        "AT3 server",
        "Feedback for the T3 team",
        "Import from T3 Code",
        "T3 Code restarted and stopped background work again, why?",
        "It says: T3 Code restarted and stopped background work",
        "Is T3 Code faster than talia?",
        "Acme manages T3 Code updates.",
    ] {
        assert!(matches!(said(text), Cow::Borrowed(same) if same == text));
    }
}

fn item(value: Value) -> TurnItem {
    serde_json::from_value(value).expect("an item")
}

#[test]
fn only_what_the_server_words_itself_is_changed_in_a_thread() {
    let of = |kind: &str, status: &str| {
        let mut item = item(json!({
            "id": "one", "type": kind, "status": status, "title": STOPPED, "text": STOPPED,
            "message": STOPPED, "summary": STOPPED, "result": STOPPED, "detail": STOPPED,
            "markdown": STOPPED, "failure": {"message": STOPPED, "code": "T3 Code"},
        }));
        rename_in_item(&mut item);
        item
    };
    let theirs = Some(STOPPED);
    let ours = Some("talia restarted and stopped background work");

    for kind in [
        "user_message",
        "assistant_message",
        "reasoning",
        "proposed_plan",
        "dynamic_tool",
        "command_execution",
    ] {
        let item = of(kind, "completed");
        for text in [
            item.title,
            item.text,
            item.message,
            item.summary,
            item.result,
        ] {
            assert_eq!(text.as_deref(), theirs, "{kind}");
        }
        assert_eq!(item.failure["message"], STOPPED);
    }
    let error = of("error", "failed");
    assert_eq!(error.title.as_deref(), ours);
    assert_eq!(error.failure["message"].as_str(), ours);
    assert_eq!(error.failure["code"], "T3 Code");
    let notice = of("system_notice", "completed");
    assert_eq!(notice.title.as_deref(), ours);
    assert_eq!(notice.message.as_deref(), ours);
    assert_eq!(notice.text.as_deref(), theirs);
    let wake = of("notification", "completed");
    assert_eq!(wake.summary.as_deref(), ours);
    assert_eq!(wake.detail.as_str(), ours);
    assert_eq!(of("compaction", "failed").summary.as_deref(), ours);
    let stopped = of("run_interrupt_result", "completed");
    assert_eq!(stopped.message.as_deref(), ours);
    // What a subagent wrote, and why one got no further.
    assert_eq!(of("subagent", "completed").result.as_deref(), theirs);
    assert_eq!(of("subagent", "failed").result.as_deref(), ours);
}

#[test]
fn a_provider_says_talia_and_keeps_its_names() {
    let theirs = "Codex is disabled in T3 Code settings.";
    let ours = "Codex is disabled in talia settings.";
    let providers = json!([{"displayName": theirs, "message": theirs}]);
    let mut config = Config::default();
    let whole = json!({"type": "snapshot", "config": {"providers": providers,
        "settings": {"message": theirs}}});
    assert!(config.apply(&whole));
    assert_eq!(config.value()["providers"][0]["message"], ours);
    assert_eq!(config.value()["providers"][0]["displayName"], theirs);
    // What the user set is theirs, and goes back to the server.
    assert_eq!(config.value()["settings"]["message"], theirs);
    let again = json!({"type": "providerStatuses", "payload": {"providers": providers}});
    assert!(!config.apply(&again), "the same again is no change");
}

#[test]
fn a_refusal_says_talia_also_where_its_words_are_put_together() {
    let theirs = "The preview tunnel is turned off on this T3 Code server.";
    let ours = "The preview tunnel is turned off on this talia server.";
    for error in [
        json!(theirs),
        json!({"_tag": "Some", "message": theirs}),
        json!({"_tag": "TextGenerationError", "operation": "title", "detail": theirs}),
    ] {
        let text = crate::rpc::said(&error);
        assert!(text.contains(ours) && !text.contains("T3 Code"), "{text}");
    }
}

#[test]
fn a_moves_last_error_says_talia() {
    let error = "Update T3 Code on the other machine before moving a No project thread.";
    let read: crate::handoff::Handoff =
        serde_json::from_value(json!({"label": "T3 Code", "lastError": error})).expect("a move");
    assert_eq!(
        read.last_error.as_deref(),
        Some("Update talia on the other machine before moving a No project thread.")
    );
    assert_eq!(read.label, "T3 Code");
    let none: crate::handoff::Handoff =
        serde_json::from_value(json!({"lastError": null})).expect("a move");
    assert_eq!(none.last_error, None);
}

#[test]
fn what_an_installer_came_to_says_talia() {
    let theirs = "The Codex installer finished, but T3 Code cannot find the CLI.";
    let ours = Some("The Codex installer finished, but talia cannot find the CLI.");
    let state = json!({"phase": "failed", "message": theirs});
    let script = crate::updates::install::Install::read(&state).expect("a state");
    assert_eq!(script.message.as_deref(), ours);
    let codex = crate::codex_setup::Install::read(&state);
    assert_eq!(codex.message.as_deref(), ours);
}
