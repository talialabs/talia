//! The issues page and one issue.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::pages::Page;
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with, issues_scenes, scenes};
use talia_native_client::issues::Status;
use talia_native_client::{Action, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::threads::wait_out_a_double_click;
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, scene_in, settle};

/// The last request of this method: what was sent with it.
fn asked(runtime: &Runtime<App>, method: &str) -> Value {
    let found = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
            _ => None,
        });
    found.unwrap_or_else(|| panic!("{method} was not asked: {:?}", actions(runtime)))
}

fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, method, answer);
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn names(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    elements.filter_map(|one| one.accessible_name).collect()
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    names(runtime).iter().any(|name| name.contains(words))
}

const FIRST: &str = "issue:github github.com harbour/lighthouse 41";

/// Writes a comment and posts it, which takes the command key: Return is a new line.
fn comment(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    command_enter(runtime);
}

fn command_enter(runtime: &mut Runtime<App>) {
    let mut key = KeyEvent::from(Key::Enter);
    key.mods.cmd = true;
    runtime.key(key);
}

#[test]
fn the_sidebar_opens_the_list_and_an_issue_opens_beside_it() {
    let mut runtime = scene("light");
    press(&mut runtime, "open-issues");
    assert_eq!(main_of(&runtime).page(), Some(Page::Issues));
    let list = asked(&runtime, "issues.list");
    assert_eq!(list["state"], "open");
    assert_eq!(list["involvement"], "all");
    assert!(says(&runtime, "Loading issues…"));
    let rows = issues_scenes::listing(vec![issues_scenes::detail()]);
    answer(&mut runtime, "issues.list", Ok(rows));
    assert!(says(
        &runtime,
        "Issue #41: The lamp stays dark after a power cut"
    ));
    press(&mut runtime, FIRST);
    assert_eq!(asked(&runtime, "issues.detail")["key"], "41");
    answer(&mut runtime, "issues.detail", Ok(issues_scenes::detail()));
    assert!(runtime.find("comment:c1").is_some());
    assert!(runtime.find("comment:c2").is_some());
    assert!(runtime.find("pull:#44").is_some());
    press(&mut runtime, "issue-close");
    assert!(runtime.find("issue-detail").is_none());
    assert!(runtime.find("issue-list").is_some());
}

#[test]
fn a_machine_without_gh_says_what_the_server_says() {
    let runtime = scene("issues-no-tool");
    assert!(says(
        &runtime,
        "The GitHub CLI (gh) is not installed on this server."
    ));
    assert!(runtime.find(FIRST).is_none());
}

#[test]
fn a_list_that_cannot_be_read_offers_to_try_again() {
    let mut runtime = scene("light");
    press(&mut runtime, "open-issues");
    let refused = Refusal {
        tag: "IssueOperationError".to_owned(),
        text: r#"{"_tag":"IssueOperationError","operation":"list","detail":"It did not answer."}"#
            .to_owned(),
    };
    answer(&mut runtime, "issues.list", Err(refused));
    assert!(says(&runtime, "Could not load issues"));
    assert!(says(&runtime, "It did not answer."));
    press(&mut runtime, "issue-retry");
    assert_eq!(asked(&runtime, "issues.list")["refresh"], true);
    assert!(says(&runtime, "Loading issues"));
    assert!(!says(&runtime, "Could not load issues"));
}

#[test]
fn showing_the_hidden_projects_leaves_the_other_filters() {
    let mut runtime = scene("issues");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_issue_status(Status::Closed);
        main.show_issue_projects(true);
    });
    let mut none = issues_scenes::listing(Vec::new());
    none["trackers"] = json!([]);
    answer(&mut runtime, "issues.list", Ok(none));
    press(&mut runtime, "issue-show-all");
    let filter = main_of(&runtime).issues.filter();
    assert!(filter.hidden.is_empty());
    assert_eq!(filter.status, Status::Closed);
}

#[test]
fn a_long_refusal_in_a_low_panel_still_leads_to_its_buttons() {
    let mut runtime = scene_in("issues", (SIZE.0, 320.0), || scenes::NOW);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let first = main.issues.listing().expect("a list").entries[0].clone();
        main.select_issue(&first);
    });
    let detail = "The tracker did not answer. ".repeat(20);
    let refused = Refusal {
        tag: "IssueOperationError".to_owned(),
        text: json!({"_tag": "IssueOperationError", "operation": "detail", "detail": detail})
            .to_string(),
    };
    answer(&mut runtime, "issues.detail", Err(refused));
    let all = runtime.elements();
    let panel = all
        .iter()
        .find(|one| one.key.as_deref() == Some("issue-unread"));
    let [x, y, wide, high] = panel.expect("the panel").rect;
    let (_, before) = runtime.find("issue-reread").expect("the button");
    assert!(before > y + high, "it has to stand under the end for this");
    for _ in 0..20 {
        runtime.wheel(x + wide / 2.0, y + high / 2.0, -120.0);
        settle(&mut runtime);
    }
    let (_, after) = runtime.find("issue-reread").expect("the button");
    assert!(after > y && after < y + high, "{after} is not in the panel");
}

#[test]
fn a_filter_and_a_search_ask_the_server_again() {
    let mut runtime = scene("issues");
    press(&mut runtime, "issue-filters");
    press(&mut runtime, "filter-state");
    press(&mut runtime, "state:Closed");
    assert_eq!(asked(&runtime, "issues.list")["state"], "closed");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("issue-menu").is_none());
    press(&mut runtime, "issue-sort");
    press(&mut runtime, "sort:Created");
    assert_eq!(asked(&runtime, "issues.list")["sort"], "created");
    press(&mut runtime, "issue-search");
    enter(&mut runtime, "lamp");
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "issues.list")["query"], "lamp");
}

#[test]
fn a_comment_is_sent_and_a_refusal_is_said() {
    let mut runtime = scene("issue");
    press(&mut runtime, "issue-comment");
    comment(&mut runtime, "Fixed now");
    settle(&mut runtime);
    let sent = asked(&runtime, "issues.comment");
    assert_eq!(sent["body"], "Fixed now");
    assert_eq!(sent["key"], "41");
    let refused = Refusal {
        tag: "IssueOperationError".to_owned(),
        text: r#"{"_tag":"IssueOperationError","operation":"comment","detail":"GitHub is down."}"#
            .to_owned(),
    };
    answer(&mut runtime, "issues.comment", Err(refused));
    assert!(says(&runtime, "GitHub is down."));
    // What was written is still there to send again.
    assert_eq!(&*main_of(&runtime).issues.comment.text, "Fixed now");
}

/// The field comes where the box was pressed, with "Comment" where the pointer is.
#[test]
fn a_double_press_on_add_a_comment_posts_nothing() {
    let mut runtime = scene("issue");
    press(&mut runtime, "issue-comment");
    // Written and not sent.
    for letter in "Half written".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    let at = runtime.find("issue-send").expect("the button that sends");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.stop_writing();
    });
    crate::threads::wait_out_a_double_click(&mut runtime);
    let elements = runtime.elements();
    let closed = elements
        .iter()
        .find(|one| one.key.as_deref() == Some("issue-comment"));
    let [left, top, wide, high] = closed.expect("the box").rect;
    assert!((left..left + wide).contains(&at.0) && (top..top + high).contains(&at.1));
    let double_press = |runtime: &mut Runtime<App>| {
        for _ in 0..2 {
            runtime.pointer_move(at.0, at.1);
            runtime.pointer_down(at.0, at.1);
            runtime.pointer_up(at.0, at.1);
            crate::double_press::wait(runtime, 0.45);
        }
        settle(runtime);
    };
    let posted = |runtime: &Runtime<App>| {
        let posts = |one: &&Action| matches!(one, Action::Call { call, .. } if call.method == "issues.comment");
        actions(runtime).iter().filter(posts).count()
    };
    double_press(&mut runtime);
    let id = FIRST.trim_start_matches("issue:");
    assert!(main_of(&runtime).issues.writing(id));
    assert_eq!(posted(&runtime), 0);
    crate::threads::wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "issue-send");
    assert_eq!(posted(&runtime), 1);
}

#[test]
fn a_double_press_on_the_comment_box_leaves_the_note_internal() {
    let id = FIRST.trim_start_matches("issue:");
    let mut runtime = scene("issue");
    let mut detail = talia_native::issues_scenes::detail();
    detail["commentAudiences"] = true.into();
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_issue(id, true);
    answer(&mut runtime, "issues.detail", Ok(detail));
    press(&mut runtime, "issue-comment");
    let at = runtime.find("issue-audience").expect("the switch");
    let main = runtime.state.main_mut().expect("the main screen");
    main.stop_writing();
    settle(&mut runtime);
    crate::threads::wait_out_a_double_click(&mut runtime);
    for _ in 0..2 {
        runtime.pointer_move(at.0, at.1);
        runtime.pointer_down(at.0, at.1);
        runtime.pointer_up(at.0, at.1);
        crate::double_press::wait(&mut runtime, 0.2);
    }
    settle(&mut runtime);
    assert!(main_of(&runtime).issues.writing(id));
    assert!(!main_of(&runtime).issues.goes_public(id));
}

/// The keyboard leaves the field that is locked while the note is on its way, for what comes next.
#[test]
fn a_key_while_a_note_is_sent_leaves_it_internal() {
    let id = FIRST.trim_start_matches("issue:");
    let mut runtime = scene("issue");
    let mut detail = issues_scenes::detail();
    detail["commentAudiences"] = true.into();
    detail["capabilities"]["reactions"] = false.into();
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_issue(id, true);
    answer(&mut runtime, "issues.detail", Ok(detail));
    press(&mut runtime, "issue-comment");
    comment(&mut runtime, "Only for us");
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "issues.comment")["audience"], "internal");
    runtime.key(KeyEvent::from(Key::Text(" ".to_owned())));
    settle(&mut runtime);
    assert!(!main_of(&runtime).issues.goes_public(id));
    crate::threads::wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "issue-audience");
    let refused = Refusal {
        tag: "IssueOperationError".to_owned(),
        text: r#"{"_tag":"IssueOperationError","operation":"comment","detail":"Down."}"#.to_owned(),
    };
    answer(&mut runtime, "issues.comment", Err(refused));
    assert_eq!(&*main_of(&runtime).issues.comment.text, "Only for us");
    assert!(!main_of(&runtime).issues.goes_public(id));
}

#[test]
fn a_reply_to_the_customer_is_for_one_comment() {
    let id = FIRST.trim_start_matches("issue:");
    let mut runtime = scene("issue");
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_comment_public(id, true);
    press(&mut runtime, "issue-comment");
    comment(&mut runtime, "Fixed now");
    settle(&mut runtime);
    // Without an answer it may be there already.
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".to_owned(),
    };
    answer(&mut runtime, "issues.comment", Err(lost));
    assert!(says(&runtime, "may have been posted"));
    assert!(main_of(&runtime).issues.goes_public(id));
    press(&mut runtime, "issue-send");
    answer(&mut runtime, "issues.comment", Ok(Value::Null));
    assert!(!main_of(&runtime).issues.goes_public(id));
}

#[test]
fn closing_an_issue_and_linking_it_ask_the_server() {
    let mut runtime = scene("issue");
    press(&mut runtime, "issue-state");
    press(&mut runtime, "move:Close as completed");
    let moved = asked(&runtime, "issues.setState");
    assert_eq!(moved["state"], "Close as completed");
    press(&mut runtime, "issue-link");
    press(&mut runtime, "link:t1");
    let command = asked(&runtime, "orchestration.dispatchCommand");
    assert_eq!(command["type"], "thread.issue.link");
    assert_eq!(command["threadId"], "t1");
    assert_eq!(command["key"], "41");
}

#[test]
fn a_session_that_may_not_write_is_offered_no_change_to_an_issue() {
    const CHANGES: [&str; 6] = [
        "issue-edit-title",
        "issue-edit-body",
        "issue-labels",
        "issue-assignees",
        "react-add:c1",
        "issue-link",
    ];
    let mut runtime = scene("issue");
    for key in CHANGES {
        assert!(runtime.find(key).is_some(), "no {key}");
    }
    note_session(&mut runtime, &["orchestration:read"]);
    for key in CHANGES {
        assert!(runtime.find(key).is_none(), "{key} stands");
    }
    // A detail read afterwards is no more open.
    press(&mut runtime, "issue-state");
    assert!(runtime.find("move:Close as completed").is_none());
    press(&mut runtime, "issue-actions");
    press(&mut runtime, "issue-reload");
    answer(&mut runtime, "issues.detail", Ok(issues_scenes::detail()));
    for key in CHANGES {
        assert!(runtime.find(key).is_none(), "{key} is back");
    }
    press(&mut runtime, "issue-comment");
    comment(&mut runtime, "Seen it too");
    assert!(main_of(&runtime).issues.comment.text.is_empty());
    let mut elements = runtime.elements().into_iter();
    let send = elements.find(|one| one.key.as_deref() == Some("issue-send"));
    assert!(send.expect("the button").disabled);

    // Writing to the forge and linking to a thread are two different rights.
    note_session(&mut runtime, &["source-control:write"]);
    assert!(runtime.find("issue-edit-title").is_some());
    assert!(runtime.find("issue-link").is_none());
}

fn note_session(runtime: &mut Runtime<App>, permissions: &[&str]) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.note_pull_session(&json!({"authenticated": true, "permissions": permissions}));
    settle(runtime);
}

#[test]
fn a_linked_issue_opens_beside_its_thread() {
    let mut runtime = scene("issue-linked");
    press(
        &mut runtime,
        "card-issue:github github.com harbour/lighthouse 41",
    );
    assert_eq!(asked(&runtime, "issues.detail")["key"], "41");
    answer(&mut runtime, "issues.detail", Ok(issues_scenes::detail()));
    assert!(runtime.find("comment:c1").is_some());
    press(&mut runtime, "issue-link");
    let command = asked(&runtime, "orchestration.dispatchCommand");
    assert_eq!(command["type"], "thread.issue.unlink");
    assert_eq!(command["threadId"], "t1");
}

#[test]
fn the_list_is_narrowed_by_labels_and_an_assignee() {
    let mut runtime = scene("issues");
    press(&mut runtime, "issue-filters");
    press(&mut runtime, "filter-labels");
    let wanted = asked(&runtime, "issues.candidates");
    assert_eq!(wanted["scope"], "Harbour/Lighthouse");
    assert_eq!(wanted["projectId"], "p1");
    answer(
        &mut runtime,
        "issues.candidates",
        Ok(issues_scenes::candidates()),
    );
    press(&mut runtime, "label:harbour");
    press(&mut runtime, "label:bug");
    let list = asked(&runtime, "issues.list");
    assert_eq!(list["labels"], json!(["harbour", "bug"]));
    // The menu stays for the next one.
    press(&mut runtime, "filter-assignee");
    answer(
        &mut runtime,
        "issues.candidates",
        Ok(issues_scenes::candidates()),
    );
    enter(&mut runtime, "holm");
    settle(&mut runtime);
    assert!(runtime.find("person:juno").is_none());
    press(&mut runtime, "person:mira");
    assert_eq!(asked(&runtime, "issues.list")["assignee"], "mira");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("issue-menu").is_none());
}

#[test]
fn picked_labels_and_people_are_written_when_the_picker_closes() {
    let mut runtime = scene("issue");
    press(&mut runtime, "issue-labels");
    assert_eq!(asked(&runtime, "issues.candidates")["key"], Value::Null);
    answer(
        &mut runtime,
        "issues.candidates",
        Ok(issues_scenes::candidates()),
    );
    press(&mut runtime, "label:harbour");
    press(&mut runtime, "label:bug");
    let before = actions(&runtime).len();
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("issue-menu").is_none());
    assert!(actions(&runtime).len() > before);
    let written = asked(&runtime, "issues.update");
    assert_eq!(written["labels"], json!(["lamp", "harbour"]));
    assert_eq!(written["key"], "41");
    assert!(written.get("assignees").is_none());
    let refused = Refusal {
        tag: "IssueOperationError".to_owned(),
        text: r#"{"_tag":"IssueOperationError","operation":"update","detail":"Not yours."}"#
            .to_owned(),
    };
    answer(&mut runtime, "issues.update", Err(refused));
    assert!(says(&runtime, "Could not change labels: Not yours."));
    press(&mut runtime, "issue-assignees");
    answer(
        &mut runtime,
        "issues.candidates",
        Ok(issues_scenes::candidates()),
    );
    press(&mut runtime, "person:mira");
    press(&mut runtime, "issue-assignees");
    let written = asked(&runtime, "issues.update");
    assert_eq!(written["assignees"], json!(["juno", "mira"]));
}

#[test]
fn a_refusal_that_comes_after_the_issue_was_closed_is_said_on_the_page() {
    let mut runtime = scene("issue-labels");
    press(&mut runtime, "label:harbour");
    press(&mut runtime, "issue-close");
    let refused = Refusal {
        tag: "IssueOperationError".to_owned(),
        text: r#"{"_tag":"IssueOperationError","operation":"update","detail":"Not yours."}"#
            .to_owned(),
    };
    answer(&mut runtime, "issues.update", Err(refused));
    assert!(says(
        &runtime,
        "Harbour/Lighthouse#41: Could not change labels: Not yours."
    ));
    press(&mut runtime, "issues-notice-close");
    assert!(runtime.find("issues-notice").is_none());
}

#[test]
fn a_view_is_saved_applied_renamed_and_deleted() {
    let mut runtime = scene("issues");
    press(&mut runtime, "saved-views");
    assert!(runtime.find("view-rename").is_none());
    press(&mut runtime, "view-save");
    assert!(runtime.find("view-dialog").is_some());
    // Nothing is said of a name not yet written, and nothing is kept without one.
    assert!(runtime.find("view-error").is_none());
    press(&mut runtime, "view-keep");
    assert!(runtime.find("view-dialog").is_some());
    enter(&mut runtime, "Open ones");
    settle(&mut runtime);
    assert!(runtime.find("view-dialog").is_none());
    assert!(says(&runtime, "Saved issue views: Open ones"));
    press(&mut runtime, "issue-filters");
    press(&mut runtime, "filter-state");
    press(&mut runtime, "state:Closed");
    press(&mut runtime, "issue-filters");
    assert!(says(
        &runtime,
        "Saved issue views: Open ones, modified view"
    ));
    // The same name twice is refused in the web app's words.
    press(&mut runtime, "saved-views");
    press(&mut runtime, "view-save");
    for letter in "open ONES".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert!(says(&runtime, "A view with this name already exists."));
    press(&mut runtime, "view-cancel");
    press(&mut runtime, "saved-views");
    press(&mut runtime, "view:Open ones");
    assert_eq!(asked(&runtime, "issues.list")["state"], "open");
    assert!(!says(&runtime, "modified view"));
    press(&mut runtime, "saved-views");
    press(&mut runtime, "view-rename");
    enter(&mut runtime, " now");
    settle(&mut runtime);
    assert!(says(&runtime, "Saved issue views: Open ones now"));
    press(&mut runtime, "saved-views");
    press(&mut runtime, "view-delete");
    // It is asked first, by its name, and "Cancel" keeps it.
    assert_eq!(main_of(&runtime).issues.views.list().len(), 1);
    assert!(says(&runtime, "Delete view “Open ones now”?"));
    press(&mut runtime, "view-delete-no");
    assert!(runtime.find("view-delete-question").is_none());
    assert_eq!(main_of(&runtime).issues.views.list().len(), 1);
    press(&mut runtime, "saved-views");
    press(&mut runtime, "view-delete");
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "view-delete-yes");
    assert!(main_of(&runtime).issues.views.list().is_empty());
    assert!(says(&runtime, "Saved issue views: Views"));
}

#[test]
fn picks_are_written_when_the_person_leaves_with_the_picker_open() {
    // Another thread, as a shortcut or back and forth opens it, and the panel's close button.
    for leave in ["thread", "issue"] {
        let mut runtime = scene("issue-labels");
        press(&mut runtime, "label:harbour");
        let main = runtime.state.main_mut().expect("the main screen");
        match leave {
            "thread" => main.open_thread("t1"),
            _ => main.close_issue(),
        }
        settle(&mut runtime);
        let written = asked(&runtime, "issues.update");
        assert_eq!(
            written["labels"],
            json!(["bug", "lamp", "harbour"]),
            "{leave}"
        );
    }
}

#[test]
fn a_reaction_counts_at_once_and_is_taken_back_when_refused() {
    let mut runtime = scene("issue");
    press(&mut runtime, "reaction::rocket");
    let sent = asked(&runtime, "issues.react");
    assert_eq!(
        (&sent["content"], &sent["reacted"]),
        (&json!("rocket"), &json!(false))
    );
    assert!(sent.get("subjectId").is_none());
    assert!(says(&runtime, "rocket, 1"));
    press(&mut runtime, "react-add:c1");
    press(&mut runtime, "react:eyes");
    let sent = asked(&runtime, "issues.react");
    assert_eq!(
        (&sent["subjectId"], &sent["reacted"]),
        (&json!("c1"), &json!(true))
    );
    assert!(runtime.find("issue-menu").is_none());
    assert!(says(&runtime, "eyes, 2"));
    let refused = Refusal {
        tag: "IssueOperationError".to_owned(),
        text: r#"{"_tag":"IssueOperationError","operation":"react","detail":"No."}"#.to_owned(),
    };
    answer(&mut runtime, "issues.react", Err(refused));
    assert!(says(&runtime, "eyes, 1"));
    assert!(says(&runtime, "The reaction could not be saved"));
}

#[test]
fn a_title_and_a_text_are_rewritten_and_stay_when_refused() {
    let mut runtime = scene("issue");
    press(&mut runtime, "issue-edit-title");
    enter(&mut runtime, " again");
    settle(&mut runtime);
    let sent = asked(&runtime, "issues.update");
    assert_eq!(sent["title"], "The lamp stays dark after a power cut again");
    assert!(sent.get("body").is_none());
    let refused = Refusal {
        tag: "IssueOperationError".to_owned(),
        text: r#"{"_tag":"IssueOperationError","operation":"update","detail":"Too late."}"#
            .to_owned(),
    };
    answer(&mut runtime, "issues.update", Err(refused));
    assert!(says(&runtime, "The issue could not be updated: Too late."));
    // What was written is still there to send again.
    assert!(runtime.find("issue-title-field").is_some());
    press(&mut runtime, "title-save");
    answer(&mut runtime, "issues.update", Ok(Value::Null));
    assert!(runtime.find("issue-title-field").is_none());
    assert!(says(&runtime, "power cut again"));
    press(&mut runtime, "issue-edit-body");
    enter(&mut runtime, "");
    settle(&mut runtime);
    // Enter alone is a new line; with the command key it saves.
    assert!(runtime.find("issue-body-field").is_some());
    command_enter(&mut runtime);
    settle(&mut runtime);
    let sent = asked(&runtime, "issues.update");
    assert!(sent.get("title").is_none());
    let body = sent["body"].as_str().unwrap_or_default();
    assert!(body.ends_with('\n'), "{body:?}");
}

#[test]
fn a_narrow_window_shows_the_issue_alone_with_a_way_back() {
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), || scenes::NOW);
    let mut runtime = host.headless_runtime((900.0, 800.0), Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "issue")
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    assert!(runtime.find("issues-beside").is_some());
    assert!(runtime.find("issues-column").is_none());
    assert!(says(&runtime, "Back to issues"));
    press(&mut runtime, "issue-close");
    assert!(runtime.find("issues-column").is_some());
    assert!(runtime.find("issues-beside").is_none());
}

/// The invented GitHub on a socket: the answers of the server's issue tests, and what was asked.
pub(crate) struct GitHub {
    asked: Arc<Mutex<Vec<(String, Value)>>>,
}

/// What the invented GitHub answers to the request of this name, after those asked before.
pub(crate) type Says = fn(&str, &[(String, Value)]) -> Option<Value>;

impl GitHub {
    pub(crate) fn start(socket: &Path, says: Says) -> Self {
        let listener = UnixListener::bind(socket).expect("a socket");
        let asked = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&asked);
        // Ends with the test's process.
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let record = Arc::clone(&record);
                std::thread::spawn(move || serve(&stream, &record, says));
            }
        });
        Self { asked }
    }

    pub(crate) fn sent(&self, name: &str) -> Option<Value> {
        let asked = self.asked.lock().expect("no test panicked holding it");
        let mut asked = asked.iter().rev();
        asked.find(|one| one.0 == name).map(|one| one.1.clone())
    }
}

/// One request and its answer; the connection ends with it. One for a patch is named
/// `DIFF <path>`, and a text is answered as it is.
fn serve(stream: &UnixStream, record: &Mutex<Vec<(String, Value)>>, says: Says) -> Option<()> {
    let mut from = BufReader::new(stream);
    let mut first = String::new();
    from.read_line(&mut first).ok()?;
    let mut length = 0;
    let mut patch = false;
    loop {
        let mut line = String::new();
        from.read_line(&mut line).ok()?;
        let line = line.trim().to_ascii_lowercase();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse().ok()?;
        }
        patch |= line == "accept: application/vnd.github.diff";
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body).ok()?;
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let mut words = first.split_whitespace();
    let method = words.next()?;
    let request = format!("{} {}", if patch { "DIFF" } else { method }, words.next()?);
    let name = body["operationName"]
        .as_str()
        .map_or(request, str::to_owned);
    let answer = {
        let mut asked = record.lock().ok()?;
        asked.push((name.clone(), body));
        says(&name, &asked)
    };
    let (status, answer) = match answer {
        Some(answer) => ("200 OK", answer),
        None => ("404 Not Found", json!({"message": "Not Found"})),
    };
    let answer = match answer {
        Value::String(patch) => patch,
        answer => answer.to_string(),
    };
    let mut to = stream;
    write!(
        to,
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{answer}",
        answer.len()
    )
    .ok()
}

/// The recorded answer, with what was written and closed since.
fn github_says(name: &str, asked: &[(String, Value)]) -> Option<Value> {
    const RECORDED: &str = include_str!("../upstream/issues.json");
    if name.starts_with("POST /repos/") || name.starts_with("PATCH /repos/") {
        return Some(json!({}));
    }
    if name == "IssueCandidates" {
        let page = |nodes: Value| json!({"pageInfo": {"hasNextPage": false}, "nodes": nodes});
        let labels = json!([{"name": "harbour", "color": "0e8a16", "description": null}]);
        return Some(json!({"data": {"rateLimit": {"cost": 1}, "repository": {
            "labels": page(labels),
            "assignableUsers": page(json!([{"login": "mira", "name": "Mira", "avatarUrl": ""}])),
        }}}));
    }
    let recorded: Value = serde_json::from_str(RECORDED).expect("the recorded answers");
    let mut answer = recorded.get(name)?.clone();
    if name == "IssueDetailWithStatus" {
        let issue = &mut answer["data"]["repository"]["issue"];
        for (request, body) in asked {
            if request.starts_with("POST ") && request.ends_with("/issues/7/comments") {
                let nodes = issue["comments"]["nodes"].as_array_mut()?;
                nodes.push(json!({"__typename": "IssueComment", "id": "IC_said",
                    "author": {"__typename": "User", "login": "octo"}, "body": body["body"],
                    "createdAt": "2026-01-03T10:00:00Z", "url": "", "reactionGroups": []}));
            }
            if request.starts_with("PATCH ") && body["labels"].is_array() {
                let names = body["labels"].as_array()?.iter();
                let nodes = names.map(|name| json!({"name": name, "color": "0e8a16"}));
                issue["labels"]["nodes"] = nodes.collect();
            }
            if request.starts_with("PATCH ") && body["state"].is_string() {
                let closed = body["state"] == "closed";
                issue["state"] = json!(if closed { "CLOSED" } else { "OPEN" });
                issue["stateReason"] = json!(closed.then_some("COMPLETED"));
                issue["viewerCanReopen"] = json!(closed);
            }
        }
    }
    Some(answer)
}

pub(crate) fn script(path: &Path, words: &str) {
    std::fs::write(path, words).expect("a script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(path, run).expect("a program");
}

/// A `gh` that is signed in as `octo` and talks to the socket, an `ssh` that reaches nothing, and
/// the project as a clone of the invented `Acme/App`.
pub(crate) fn scripted_gh(home: &Home, says: Says) -> GitHub {
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("a folder");
    let socket = home.path().join("gh.sock");
    script(
        &bin.join("gh"),
        &format!(
            "#!/bin/sh\ncase \"$1 $2\" in\n  \"auth token\") echo test-token ;;\n  \
             \"config get\")\n    case \"$3\" in\n      http_unix_socket) echo '{}' ;;\n      \
             user) echo octo ;;\n      *) exit 1 ;;\n    esac ;;\n  *) exit 1 ;;\nesac\n",
            socket.display()
        ),
    );
    // Nothing of this test may reach the real host.
    script(
        &bin.join("ssh"),
        "#!/bin/sh\necho 'no ssh in this test' >&2\nexit 255\n",
    );
    let project = home.path().join("project");
    for args in [
        &["init", "--quiet"][..],
        &["remote", "add", "origin", "git@github.com:Acme/App.git"],
    ] {
        let done = std::process::Command::new("git")
            .args(args)
            .current_dir(&project)
            .env("HOME", home.path().join("home"))
            .status();
        assert!(done.is_ok_and(|status| status.success()), "git {args:?}");
    }
    GitHub::start(&socket, says)
}

#[test]
fn an_issue_is_read_commented_closed_and_linked_on_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let github = scripted_gh(&home, github_says);
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(
        &mut runtime,
        "opening the thread",
        |runtime| matches!(&runtime.state.screen, Screen::Main(main) if main.thread().is_some()),
    );

    let shows = |key: &'static str| move |runtime: &Runtime<App>| runtime.find(key).is_some();
    let row = "issue:github github.com acme/app 7";
    until(&mut runtime, "the entry", shows("open-issues"));
    runtime.click("open-issues");
    until(&mut runtime, "the list", shows(row));
    // What is typed is searched for a moment after the last letter, without return.
    runtime.click("issue-search");
    for letter in "lamp".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    until(&mut runtime, "the search", |_| {
        let sent = github.sent("IssueSearchWithStatus");
        sent.is_some_and(|sent| sent["variables"].to_string().contains("lamp"))
    });
    until(&mut runtime, "what was found", shows(row));
    runtime.click(row);
    until(&mut runtime, "the issue", shows("comment:IC_1"));

    until(&mut runtime, "the comment button", shows("issue-comment"));
    runtime.click("issue-comment");
    runtime.frame(FRAME);
    comment(&mut runtime, "Seen it too");
    until(&mut runtime, "the comment", shows("comment:IC_said"));
    let sent = github.sent("POST /repos/Acme/App/issues/7/comments");
    assert_eq!(sent, Some(json!({"body": "Seen it too"})));

    runtime.click("issue-state");
    runtime.frame(FRAME);
    until(&mut runtime, "the choice", shows("move:Completed"));
    runtime.click("move:Completed");
    until(&mut runtime, "a closed issue", |runtime| {
        says(runtime, "Issue state, Completed") || says(runtime, "Issue state, Closed")
    });
    runtime.click("issue-state");
    runtime.frame(FRAME);
    until(&mut runtime, "the way back", shows("move:Open"));
    runtime.click("move:Open");
    until(&mut runtime, "an open issue", |runtime| {
        says(runtime, "Issue state, Open")
    });
    let patched = github.sent("PATCH /repos/Acme/App/issues/7");
    assert_eq!(patched.expect("a change")["state"], "open");

    // The labels: picked in the list, written when it closes.
    runtime.click("issue-labels");
    until(&mut runtime, "the labels", shows("label:harbour"));
    runtime.click("label:harbour");
    runtime.frame(FRAME);
    runtime.key(KeyEvent::from(Key::Escape));
    until(&mut runtime, "the change", |_| {
        let sent = github.sent("PATCH /repos/Acme/App/issues/7");
        sent.is_some_and(|sent| sent["labels"] == json!(["bug", "harbour"]))
    });
    // The list closed, and the issue read again carries it.
    until(&mut runtime, "the new label", |runtime| {
        runtime.find("issue-menu").is_none() && says(runtime, "harbour")
    });

    // And the list narrowed to it is asked of the host.
    runtime.click("issue-filters");
    until(&mut runtime, "the filters", shows("filter-labels"));
    runtime.click("filter-labels");
    until(&mut runtime, "the labels to pick", shows("label:harbour"));
    runtime.click("label:harbour");
    until(&mut runtime, "a narrowed search", |_| {
        let sent = github.sent("IssueSearchWithStatus");
        sent.is_some_and(|sent| sent["variables"].to_string().contains("label:"))
    });
    runtime.key(KeyEvent::from(Key::Escape));
    until(&mut runtime, "the menu gone", |runtime| {
        runtime.find("issue-menu").is_none()
    });

    runtime.click("issue-link");
    until(&mut runtime, "the threads", shows("link:one"));
    runtime.click("link:one");
    until(&mut runtime, "the link", shows("issue-linked"));

    // Beside the thread it is linked to, the card has it.
    let card = "card-issue:github github.com acme/app 7";
    runtime.click("issue-linked");
    until(&mut runtime, "the linked threads", shows("linked:one"));
    runtime.click("linked:one");
    until(&mut runtime, "the card", shows(card));
    runtime.click(card);
    until(&mut runtime, "the issue beside", shows("comment:IC_said"));
    drop(runtime);
    tokio.block_on(server.kill());
}
