//! What a thread tells besides the agent's work: notices, made threads, wakes, limits and
//! messages of others.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::scheduled_scenes::list;
use talia_native_client::{Action, Event, News};

use crate::window::{actions, main_of};
use crate::{scene, settle};

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn open(runtime: &Runtime<App>) -> Option<String> {
    main_of(runtime).thread_id().map(str::to_owned)
}

#[test]
fn a_made_thread_has_a_card_under_the_answer_that_opens_it() {
    let mut runtime = scene("events");
    assert!(runtime.find("open-chat").is_some());
    press(&mut runtime, "open-chat");
    assert_eq!(open(&runtime).as_deref(), Some("t2"));
}

#[test]
fn a_woken_turn_opens_the_subagent_it_names() {
    let mut runtime = scene("events");
    press(&mut runtime, "open-subagent");
    assert_eq!(open(&runtime).as_deref(), Some("t4"));
}

/// What the button under a long message says.
fn fold(runtime: &Runtime<App>) -> Option<String> {
    let button = { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some("full"));
    button.and_then(|button| button.label)
}

#[test]
fn a_long_message_is_opened_and_folded_again() {
    let mut runtime = scene("events-senders");
    assert_eq!(fold(&runtime).as_deref(), Some("Show full message"));
    press(&mut runtime, "full");
    assert_eq!(fold(&runtime).as_deref(), Some("Show less"));
    press(&mut runtime, "full");
    assert_eq!(fold(&runtime).as_deref(), Some("Show full message"));
}

/// The commands of this kind that were sent.
fn commands(runtime: &Runtime<App>, kind: &str) -> Vec<Value> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.payload["type"] == kind => Some(call.payload.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_run_that_could_not_prepare_is_tried_again_once() {
    let mut runtime = scene("events-running");
    press(&mut runtime, "prepare-again");
    press(&mut runtime, "prepare-again");
    let [sent] = &commands(&runtime, "prepared-run.retry")[..] else {
        panic!("sent once");
    };
    assert_eq!(sent["threadId"], json!("t1"));
    assert_eq!(sent["runId"], json!("r1"));
}

#[test]
fn the_warnings_of_a_running_turn_open_from_its_working_line() {
    let mut runtime = scene("events-running");
    press(&mut runtime, "turn-warnings");
    let words = (runtime.elements().into_iter()).filter_map(|element| element.text);
    let said = words.collect::<Vec<_>>().join("\n");
    assert!(said.contains("Failed to connect to linear-mcp right now."));
    assert!(said.contains("The model answers slowly."));
}

#[test]
fn a_line_of_a_scheduled_task_names_it_and_opens_it() {
    let mut runtime = scene("events-senders");
    let follow = (actions(&runtime).iter())
        .filter_map(|action| match action {
            Action::Follow { number, follow } if follow.method == "scheduledTasks.subscribe" => {
                Some(*number)
            }
            _ => None,
        })
        .next_back()
        .expect("the tasks are followed while a message of one is shown");
    let mut tasks = list();
    tasks["tasks"][0]["id"] = "nightly".into();
    tasks["tasks"][0]["title"] = "Tidy the tide tables".into();
    let news = News::Values(vec![tasks]);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Streamed {
        number: follow,
        news,
    });
    settle(&mut runtime);
    let words = (runtime.elements().into_iter()).filter_map(|element| element.text);
    assert!({ words }.any(|words| words == "Tidy the tide tables"));
    // Its prompt is folded, and what can be done with it stands under it once it is open.
    let fold = runtime.elements().iter().find_map(|one| {
        let named = one
            .label
            .as_deref()
            .is_some_and(|label| label.starts_with("Automation: "));
        named.then(|| one.path.clone())
    });
    press(&mut runtime, &fold.expect("the folded message"));
    press(&mut runtime, "open-automation");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Scheduled));
}

#[test]
fn a_messages_files_fold_and_each_is_previewed_in_the_panel() {
    let mut runtime = scene("events-files");
    assert!(runtime.find("file-card:f3").is_some());
    assert!(runtime.find("file-card:f4").is_none());
    press(&mut runtime, "more-files");
    assert!(runtime.find("file-card:f5").is_some());
    press(&mut runtime, "file-card:f1/open-file");
    let asked = actions(&runtime).iter().any(|action| {
        matches!(action, Action::Call { call, .. }
            if call.payload["resource"]["attachmentId"] == "f1")
    });
    assert!(asked);
    assert!(runtime.find("attachment-head").is_some());
}

#[test]
fn an_opened_markdown_file_is_drawn_and_shows_its_source() {
    let mut runtime = scene("events-file-open");
    assert!(runtime.find("attachment-markdown").is_some());
    press(&mut runtime, "attachment-source");
    assert!(runtime.find("attachment-lines").is_some());
}
