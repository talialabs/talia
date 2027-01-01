use serde_json::json;

use super::*;
use crate::settings::Config;

/// The restart's two sentences, as `talia-recovery` has them.
const STOPPED: &str = "T3 Code restarted and stopped background work";
const RESUMED: &str = "T3 Code restarted and resumed this turn";

/// A sentence with something in each of its holes.
fn filled(line: &'static str, with: &str) -> String {
    parts(line).join(with)
}

#[test]
fn every_sentence_of_the_table_names_talia() {
    assert!(lines().count() > 90);
    for line in lines() {
        for with in ["", "Lantern 2.1", "two\nlines"] {
            let text = filled(line, with);
            let shown = said(&text);
            assert!(shown.contains("talia"), "{line}");
            let rest = shown.replace("T3 Code for GitHub", "");
            assert!(!rest.contains("T3"), "{shown}");
            assert_eq!(said(&shown), shown, "a second time changes nothing");
        }
    }
}

#[test]
fn what_the_server_filled_in_stays() {
    for line in lines().filter(|line| parts(line).len() > 1) {
        let theirs = filled(line, "«T3 Code»");
        let shown = said(&theirs);
        let holes = parts(line).len() - 1;
        assert_eq!(shown.matches("«T3 Code»").count(), holes, "{shown}");
        assert!(shown.contains("talia"), "{shown}");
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
             talia under System Settings > Privacy & Security > Files and Folders, or move the \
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
    ] {
        assert_eq!(said(theirs), shown);
    }
}

#[test]
fn words_that_are_no_sentence_of_the_server_stay() {
    for text in [
        "T3 Code",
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
