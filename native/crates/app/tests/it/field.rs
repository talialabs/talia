//! The message field: several lines, pictures, and what it does while a turn runs.

use rune::{ClipboardContent, ClipboardImage, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use std::sync::Arc;
use talia_native::SIZE;
use talia_native::app::App;
use talia_native_client::forks::Origins;
use talia_native_client::send::Picture;
use talia_native_client::shell::{ShellFold, ThreadRow, ThreadState};
use talia_native_client::threads::Ref;
use talia_native_client::wire::ShellItem;
use talia_native_client::{Action, Event};

use crate::starts::{ALL_RIGHTS, permits};
use crate::threads::asked;
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

fn command(key: Key) -> KeyEvent {
    let mut event = KeyEvent::from(key);
    event.mods = Mods {
        cmd: true,
        ..Mods::NONE
    };
    event
}

fn type_in(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
}

fn sent(runtime: &Runtime<App>) -> &talia_native_client::send::Outgoing {
    match actions(runtime).last() {
        Some(Action::Send { message, .. }) => message,
        last => panic!("nothing was sent: {last:?}"),
    }
}

/// The server answers a request.
fn answered(runtime: &mut Runtime<App>, number: u64, value: serde_json::Value) {
    let answer = Ok(value);
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

fn png() -> Picture {
    Picture::new("pasted.png", b"\x89PNG\r\n\x1a\n".to_vec()).expect("a picture")
}

#[test]
fn shift_return_begins_a_line_and_return_sends_all_of_them() {
    let mut runtime = scene("tools");
    runtime.click("message");
    type_in(&mut runtime, "one");
    let mut shift = KeyEvent::from(Key::Enter);
    shift.mods = Mods {
        shift: true,
        ..Mods::NONE
    };
    runtime.key(shift);
    enter(&mut runtime, "two");
    settle(&mut runtime);
    assert_eq!(sent(&runtime).text, "one\ntwo");
    assert!(!sent(&runtime).queue);
}

#[test]
fn while_a_turn_runs_return_steers_and_command_return_queues() {
    let mut runtime = scene("streaming");
    runtime.click("message");
    enter(&mut runtime, "Now");
    settle(&mut runtime);
    assert!(!sent(&runtime).queue);
    type_in(&mut runtime, "Later");
    runtime.key(command(Key::Enter));
    settle(&mut runtime);
    assert!(sent(&runtime).queue);
    assert_eq!(sent(&runtime).text, "Later");
}

#[test]
fn a_pasted_picture_goes_with_the_next_message() {
    let mut runtime = scene("tools");
    runtime.state.clipboard = || Some(png());
    runtime.click("message");
    runtime.key(command(Key::Text("v".into())));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).pictures().len(), 1);
    assert!(runtime.find("remove-picture").is_some());
    // With a picture there is something to send, and no words are needed.
    runtime.click("send");
    settle(&mut runtime);
    assert_eq!(sent(&runtime).pictures.len(), 1);
    assert!(main_of(&runtime).pictures().is_empty());
}

#[test]
fn a_dropped_picture_is_attached_and_another_kind_of_picture_is_refused() {
    let folder = tempfile::tempdir().expect("a folder");
    let picture = folder.path().join("lamp.png");
    let scan = folder.path().join("scan.tiff");
    std::fs::write(&picture, &png().bytes).expect("a file");
    std::fs::write(&scan, "no agent takes this").expect("a file");
    let mut runtime = scene("tools");
    let main = runtime.state.main_mut().expect("the main screen");
    main.attach_files(&[picture, scan]);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).pictures().len(), 1);
    assert_eq!(main_of(&runtime).pictures()[0].name, "lamp.png");
    assert!(main_of(&runtime).notice.is_some());
    runtime.click("remove-picture");
    settle(&mut runtime);
    assert!(main_of(&runtime).pictures().is_empty());
}

#[test]
fn of_several_refused_files_every_one_is_named() {
    let folder = tempfile::tempdir().expect("a folder");
    let scan = folder.path().join("scan.tiff");
    let blank = folder.path().join("blank.txt");
    let notes = folder.path().join("notes.txt");
    std::fs::write(&scan, "no agent takes this").expect("a file");
    std::fs::write(&blank, "").expect("a file");
    std::fs::write(&notes, "Oil the lamp.").expect("a file");
    let mut runtime = scene("tools");
    let main = runtime.state.main_mut().expect("the main screen");
    main.attach_files(&[scan, blank, notes]);
    let said = main.notice.clone().expect("said");
    assert!(said.contains("'scan.tiff'"), "{said}");
    assert!(said.contains("'blank.txt'"), "{said}");
    assert_eq!(main.files().len(), 1);
}

#[test]
fn a_queued_message_can_be_taken_away_or_steered() {
    let mut runtime = scene("field");
    for _ in 0..3 {
        runtime.frame(FRAME);
    }
    runtime.click("send-queued");
    settle(&mut runtime);
    let last = actions(&runtime).last();
    assert!(
        matches!(last, Some(Action::Queued { run, into: Some(into), .. }) if run == "r2" && into == "r1"),
        "{last:?}"
    );
    runtime.click("remove-queued");
    settle(&mut runtime);
    let last = actions(&runtime).last();
    assert!(
        matches!(last, Some(Action::Queued { run, into: None, .. }) if run == "r2"),
        "{last:?}"
    );
}

#[test]
fn model_effort_and_access_are_chosen_for_the_next_message() {
    let mut runtime = scene("tools");
    runtime.click("model");
    settle(&mut runtime);
    runtime.click("model:claude-sonnet-5-5");
    settle(&mut runtime);
    assert!(
        runtime.find("model:claude-sonnet-5-5").is_none(),
        "the list closed"
    );
    runtime.click("effort");
    settle(&mut runtime);
    runtime.click("option:effort:High");
    settle(&mut runtime);
    runtime.click("access");
    settle(&mut runtime);
    runtime.click("access:approval-required");
    settle(&mut runtime);
    runtime.click("message");
    enter(&mut runtime, "Go");
    settle(&mut runtime);
    let message = sent(&runtime);
    assert_eq!(message.access, Some("approval-required"));
    let model = message.model.as_ref().expect("a model");
    assert_eq!(model["model"], "claude-sonnet-5-5");
    assert_eq!(model["options"][0]["value"], "high");
}

#[test]
fn escape_closes_a_list_and_a_branch_is_switched_at_once() {
    let mut runtime = scene("tools");
    runtime.click("access");
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("access:full-access").is_none());
    runtime.click("branch");
    settle(&mut runtime);
    assert!(
        matches!(actions(&runtime).last(), Some(Action::Branches { cwd }) if cwd == "/work/lighthouse")
    );
    permits(&mut runtime, &ALL_RIGHTS);
    // One that is checked out elsewhere is listed with its mark.
    let elsewhere = runtime.elements().into_iter();
    let mut elsewhere =
        elsewhere.filter(|one| one.key.as_deref() == Some("branch:feat/tide-tables"));
    let words = elsewhere.next().and_then(|one| one.accessible_name);
    assert_eq!(words.as_deref(), Some("feat/tide-tables, worktree"));
    runtime.click("branch:main");
    settle(&mut runtime);
    let (_, call) = asked(&runtime, "vcs.switchRef").expect("a checkout");
    assert_eq!(call.payload["refName"], "main");
    assert!(runtime.find("ref-search").is_none());
}

#[test]
fn while_a_turn_runs_the_thread_is_not_moved_to_another_worktree() {
    let mut runtime = scene("streaming");
    runtime.click("branch");
    settle(&mut runtime);
    permits(&mut runtime, &ALL_RIGHTS);
    let elements = runtime.elements();
    let of = |key: &str| elements.iter().find(|one| one.key.as_deref() == Some(key));
    assert!(of("branch:feat/tide-tables").expect("listed").disabled);
    assert!(!of("branch:main").expect("listed").disabled);
    assert!(of("refs-blocked").is_some());
}

/// The branches of the open list that take a press.
fn taking(runtime: &Runtime<App>) -> Vec<String> {
    let lines = runtime.elements().into_iter().filter(|one| !one.disabled);
    let keys = lines.filter_map(|one| one.key);
    keys.filter(|key| key.starts_with("branch:")).collect()
}

/// Nothing was asked of git and nothing of the thread.
fn nothing_was_changed(runtime: &Runtime<App>) {
    let all = actions(runtime).iter();
    let changes = all.filter(|action| match action {
        Action::Switch { .. } => true,
        Action::Call { call, .. } => ["vcs.switchRef", "vcs.createRef"].contains(&call.method),
        _ => false,
    });
    assert_eq!(changes.count(), 0);
    assert!(commands(runtime).is_empty());
}

#[test]
fn a_session_that_may_not_change_threads_takes_no_branch() {
    let mut runtime = scene("tools");
    runtime.click("branch");
    settle(&mut runtime);
    // Nothing before the server has said what the session may do.
    assert!(taking(&runtime).is_empty());
    enter(&mut runtime, "");
    nothing_was_changed(&runtime);
    permits(&mut runtime, &["source-control:write"]);
    assert!(taking(&runtime).is_empty());
    type_in(&mut runtime, "lamp");
    settle(&mut runtime);
    let (number, _) = asked(&runtime, "vcs.listRefs").expect("a search");
    let refs = json!({"refs": [{"name": "lamp-room"},
        {"name": "old-lamp", "worktreePath": "/work/elsewhere"}], "totalCount": 2});
    answered(&mut runtime, number, refs);
    assert!(runtime.find("branch:old-lamp").is_some());
    assert!(runtime.find("create-ref").is_none());
    assert!(taking(&runtime).is_empty());
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    nothing_was_changed(&runtime);
}

#[test]
fn without_the_right_to_write_only_a_branch_of_a_worktree_is_taken() {
    let mut runtime = scene("tools");
    runtime.click("branch");
    settle(&mut runtime);
    permits(&mut runtime, &["orchestration:operate"]);
    assert_eq!(taking(&runtime), ["branch:feat/tide-tables"]);
    runtime.click("branch:main");
    settle(&mut runtime);
    nothing_was_changed(&runtime);
    // The worktree has it no more: a checkout would be needed, and nothing happens.
    runtime.click("branch:feat/tide-tables");
    settle(&mut runtime);
    let (number, _) = asked(&runtime, "vcs.listRefs").expect("a look into the worktree");
    answered(&mut runtime, number, json!({"isRepo": true, "refs": []}));
    nothing_was_changed(&runtime);
    // It has: the thread goes there, and nothing is checked out.
    runtime.click("branch");
    settle(&mut runtime);
    runtime.click("branch:feat/tide-tables");
    settle(&mut runtime);
    let (number, _) = asked(&runtime, "vcs.listRefs").expect("a look into the worktree");
    let refs = json!({"isRepo": true, "refs": [
        {"name": "feat/tide-tables", "worktreePath": "/work/tide-tables"}]});
    answered(&mut runtime, number, refs);
    assert!(asked(&runtime, "vcs.switchRef").is_none());
    let sent = commands(&runtime);
    let (kind, moved) = sent.last().expect("the thread is moved");
    assert_eq!(kind, "thread.metadata.update");
    assert_eq!(moved["worktreePath"], "/work/tide-tables");
}

/// A later pick wins over one whose worktree is still asked, and one checkout runs at a time.
#[test]
fn a_later_pick_wins_and_one_checkout_runs_at_a_time() {
    let mut runtime = scene("tools");
    runtime.click("branch");
    settle(&mut runtime);
    permits(&mut runtime, &ALL_RIGHTS);
    runtime.click("branch:feat/tide-tables");
    settle(&mut runtime);
    let (first, _) = asked(&runtime, "vcs.listRefs").expect("a look into the worktree");
    runtime.click("branch");
    settle(&mut runtime);
    runtime.click("branch:main");
    settle(&mut runtime);
    let (switch, _) = asked(&runtime, "vcs.switchRef").expect("a checkout");
    // While git is at it, no other is taken, by a press or by Return.
    runtime.click("branch");
    settle(&mut runtime);
    assert!(taking(&runtime).is_empty());
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(
        asked(&runtime, "vcs.switchRef").map(|one| one.0),
        Some(switch)
    );
    answered(&mut runtime, switch, json!({"refName": "main"}));
    let held = json!({"isRepo": true, "refs": [
        {"name": "feat/tide-tables", "worktreePath": "/work/tide-tables"}]});
    answered(&mut runtime, first, held);
    let sent = commands(&runtime);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].1["branch"], "main");
}

/// A new ref is a later pick as well.
#[test]
fn a_new_ref_wins_over_a_pick_whose_worktree_is_still_asked() {
    let mut runtime = scene("tools");
    runtime.click("branch");
    settle(&mut runtime);
    permits(&mut runtime, &ALL_RIGHTS);
    runtime.click("branch:feat/tide-tables");
    settle(&mut runtime);
    let (first, _) = asked(&runtime, "vcs.listRefs").expect("a look into the worktree");
    runtime.click("branch");
    settle(&mut runtime);
    type_in(&mut runtime, "lamp");
    settle(&mut runtime);
    // The line to create it waits for the search.
    let (search, _) = asked(&runtime, "vcs.listRefs").expect("a search");
    answered(&mut runtime, search, json!({"refs": [], "totalCount": 0}));
    runtime.click("create-ref");
    settle(&mut runtime);
    let (create, _) = asked(&runtime, "vcs.createRef").expect("a new ref");
    answered(&mut runtime, create, json!({"refName": "lamp"}));
    let held = json!({"isRepo": true, "refs": [
        {"name": "feat/tide-tables", "worktreePath": "/work/tide-tables"}]});
    answered(&mut runtime, first, held);
    let sent = commands(&runtime);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].1["branch"], "lamp");
}

/// The scene's thread as the server would now have it.
fn thread_is(runtime: &mut Runtime<App>, change: impl FnOnce(&mut ThreadRow)) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let row = shell.threads.iter_mut().find(|row| row.id == "t1");
        change(Arc::make_mut(row.expect("the scene's thread")));
        main.show_at_once(view);
    });
    settle(runtime);
}

/// The one ref the folder `cwd` has, a default one; the thread's agent has a session.
fn folder_has(runtime: &mut Runtime<App>, cwd: &str, name: &str, worktree: Option<&str>) {
    let one = Ref {
        name: name.into(),
        is_default: true,
        worktree: worktree.map(str::to_owned),
        ..Ref::default()
    };
    let cwd = cwd.to_owned();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.branches = Arc::new((cwd, vec![one]));
        let thread = Arc::make_mut(view.thread.as_mut().expect("the thread"));
        let mut origins = Origins::default();
        let session = ("session-1".into(), "ready".into());
        origins.sessions.sessions.push(session);
        thread.origins = Arc::new(origins);
        main.show_at_once(view);
    });
    settle(runtime);
}

/// The commands sent so far, by their type.
fn commands(runtime: &Runtime<App>) -> Vec<(String, Value)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.method == "orchestration.dispatchCommand" => Some(call),
        _ => None,
    });
    calls
        .map(|call| {
            let kind = call.payload["type"].as_str().unwrap_or_default();
            (kind.to_owned(), call.payload.clone())
        })
        .collect()
}

/// A thread in a worktree takes the default branch: it is checked out in the project's folder,
/// and the thread goes there. With `turn`, a turn begins while git is at it.
fn default_branch_from_a_worktree(turn: bool) -> Runtime<App> {
    let mut runtime = scene("tools");
    thread_is(&mut runtime, |row| {
        row.worktree = true;
        row.root = "/work/harbour".into();
    });
    folder_has(&mut runtime, "/work/lighthouse", "main", None);
    runtime.click("branch");
    settle(&mut runtime);
    permits(&mut runtime, &ALL_RIGHTS);
    runtime.click("branch:main");
    settle(&mut runtime);
    let (number, call) = asked(&runtime, "vcs.switchRef").expect("a checkout");
    assert_eq!(call.payload["cwd"], "/work/harbour");
    if turn {
        thread_is(&mut runtime, |row| row.state = ThreadState::Working);
    }
    answered(&mut runtime, number, json!({"refName": "main"}));
    runtime
}

#[test]
fn a_turn_that_begins_during_the_checkout_keeps_the_thread_where_it_is() {
    let idle = default_branch_from_a_worktree(false);
    let sent = commands(&idle);
    let kinds: Vec<&str> = sent.iter().map(|(kind, _)| kind.as_str()).collect();
    assert_eq!(kinds, ["provider-session.detach", "thread.metadata.update"]);
    assert_eq!(sent[1].1["worktreePath"], Value::Null);

    let running = default_branch_from_a_worktree(true);
    assert_eq!(commands(&running), []);
    let said = main_of(&running).notices_said();
    let blocked = "Stop the current turn to switch worktrees.";
    assert!(said.iter().any(|one| one.1 == blocked), "{said:?}");
}

/// The project is a folder of a worktree that lies inside the repository's own checkout: what
/// that outer checkout has is somewhere else, and only git's word on the project's checkout says
/// so.
#[test]
fn a_branch_of_the_checkout_around_a_project_in_a_subfolder_takes_the_thread_there() {
    let project = "/work/lighthouse/trees/oil/tower";
    let mut runtime = scene("tools");
    thread_is(&mut runtime, |row| {
        row.cwd = project.into();
        row.root = project.into();
    });
    folder_has(&mut runtime, project, "main", Some("/work/lighthouse"));
    runtime.click("branch");
    settle(&mut runtime);
    if let Some((number, call)) = asked(&runtime, "vcs.refreshStatus") {
        assert_eq!(call.payload["cwd"], project);
        let status = json!({"isRepo": true,
            "workingTree": {"rootPath": "/work/lighthouse/trees/oil"}});
        answered(&mut runtime, number, status);
    }
    permits(&mut runtime, &ALL_RIGHTS);
    runtime.click("branch:main");
    settle(&mut runtime);
    let (number, call) = asked(&runtime, "vcs.listRefs").expect("the worktree is asked");
    assert_eq!(call.payload["cwd"], "/work/lighthouse");
    let refs = json!({"refs": [{"name": "main", "isDefault": true,
        "worktreePath": "/work/lighthouse"}]});
    answered(&mut runtime, number, refs);
    let sent = commands(&runtime);
    let moved = sent
        .iter()
        .find(|(kind, _)| kind == "thread.metadata.update");
    let (_, moved) = moved.expect("the thread is moved");
    assert_eq!(moved["worktreePath"], "/work/lighthouse");
    assert_eq!(moved["branch"], "main");
}

/// Settings › Appearance › Composer context: the branch stays under the field beside the details
/// card, and the list of the button that was pressed is the only one.
#[test]
fn the_branch_stays_under_the_field_when_asked_for() {
    let mut runtime = scene("tools");
    let lists = |runtime: &Runtime<App>| {
        let elements = runtime.elements().into_iter();
        elements
            .filter(|one| one.key.as_deref() == Some("ref-search"))
            .count()
    };
    assert!(runtime.find("context-branch").is_none());
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_preference("persistComposerContextStrip", json!(true));
    settle(&mut runtime);
    assert!(runtime.find("context-checkout").is_some());

    let left = |runtime: &Runtime<App>, key: &str| {
        let mut elements = runtime.elements().into_iter();
        let found = elements.find(|one| one.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect[0]
    };
    let card = left(&runtime, "branch");
    runtime.click("context-branch");
    settle(&mut runtime);
    assert_eq!(lists(&runtime), 1);
    assert!(left(&runtime, "ref-search") < card - 100.0, "by the field");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(lists(&runtime), 0);

    // The card's own row still opens its list in the card, and one press under the field
    // brings the list there.
    runtime.click("branch");
    settle(&mut runtime);
    assert_eq!(lists(&runtime), 1);
    assert!(left(&runtime, "ref-search") > card - 100.0, "in the card");
    runtime.click("context-branch");
    settle(&mut runtime);
    assert_eq!(lists(&runtime), 1);
    assert!(left(&runtime, "ref-search") < card - 100.0, "by the field");
}

#[test]
fn the_branches_of_a_started_thread_are_searched_and_a_new_ref_is_made() {
    let mut runtime = scene("tools");
    runtime.click("branch");
    settle(&mut runtime);
    permits(&mut runtime, &ALL_RIGHTS);
    type_in(&mut runtime, "lamp");
    settle(&mut runtime);
    let (number, call) = asked(&runtime, "vcs.listRefs").expect("a search");
    assert_eq!(call.payload["cwd"], "/work/lighthouse");
    assert_eq!(call.payload["query"], "lamp");
    let refs = json!({"refs": [{"name": "lamp-room"},
        {"name": "old-lamp", "worktreePath": "/work/elsewhere"}], "totalCount": 2});
    answered(&mut runtime, number, refs);
    assert!(runtime.find("branch:lamp-room").is_some());
    assert!(runtime.find("branch:old-lamp").is_some());
    assert!(runtime.find("branch:main").is_none());

    runtime.click("create-ref");
    settle(&mut runtime);
    assert!(runtime.find("ref-search").is_none());
    let (number, call) = asked(&runtime, "vcs.createRef").expect("a new ref");
    let wanted = json!({"cwd": "/work/lighthouse", "refName": "lamp", "switchRef": true});
    assert_eq!(call.payload, wanted);
    answered(&mut runtime, number, json!({"refName": "lamp"}));
    let (_, call) = asked(&runtime, "orchestration.dispatchCommand").expect("recorded");
    assert_eq!(call.payload["type"], "thread.metadata.update");
    assert_eq!(call.payload["branch"], "lamp");
    let switched = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::Switch { .. }));
    assert!(!switched, "the web asks for nothing more");
}

#[test]
fn clear_arms_a_fresh_session_for_the_next_message() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["freshContext"] = true.into();
        main.set_config(&config);
    });
    settle(&mut runtime);
    runtime.click("message");

    // Chosen from the list.
    type_in(&mut runtime, "/cle");
    settle(&mut runtime);
    runtime.click("suggestion:slash:clear");
    settle(&mut runtime);
    assert_eq!(words(&runtime), "");
    assert!(runtime.find("fresh-session").is_some());
    crate::stands(&mut runtime);
    runtime.click("fresh-keep");
    settle(&mut runtime);
    assert!(runtime.find("fresh-session").is_none());

    // Written as the whole message: it arms and nothing is sent.
    runtime.click("message");
    enter(&mut runtime, "/clear ");
    settle(&mut runtime);
    assert_eq!(words(&runtime), "");
    assert!(runtime.find("fresh-session").is_some());
    let sends = |runtime: &Runtime<App>| {
        let all = actions(runtime).iter();
        all.filter(|action| matches!(action, Action::Send { .. }))
            .count()
    };
    assert_eq!(sends(&runtime), 0);

    enter(&mut runtime, "Go");
    settle(&mut runtime);
    assert!(sent(&runtime).fresh);
    assert!(runtime.find("fresh-session").is_none());

    // It did not get there: the arm comes back with the words.
    let Some(Action::Send { thread, message }) = actions(&runtime).last().cloned() else {
        panic!("nothing was sent");
    };
    runtime.update(|app, _| {
        app.main_mut().expect("main").heard(Event::NotSent {
            thread,
            message,
            reason: "Not connected.".to_owned(),
            maybe_arrived: false,
        });
    });
    settle(&mut runtime);
    assert_eq!(words(&runtime), "Go");
    assert!(runtime.find("fresh-session").is_some());
}

#[test]
fn the_branch_is_in_the_card_and_under_the_field_without_it() {
    let mut runtime = scene("tools");
    let height = |runtime: &Runtime<App>, key| runtime.find(key).expect(key).1;
    assert!(height(&runtime, "branch") < height(&runtime, "message"));
    runtime.click("details-toggle");
    settle(&mut runtime);
    assert!(height(&runtime, "branch") > height(&runtime, "message"));
}

const MANUAL: &str = r#"<p>see <a href="https://example.com/manual">the manual</a> now</p>"#;

fn copied(text: &str, html: &str) -> ClipboardContent {
    ClipboardContent::new(text).with_html(html)
}

fn image() -> ClipboardImage {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend([0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
    ClipboardImage::from_png(bytes).expect("a picture")
}

fn pasted(runtime: &mut Runtime<App>, content: ClipboardContent) {
    runtime.paste_content(content);
    settle(runtime);
}

fn words(runtime: &Runtime<App>) -> &str {
    &main_of(runtime).draft.text
}

#[test]
fn a_pasted_link_keeps_its_address() {
    let mut runtime = scene("tools");
    runtime.click("message");
    pasted(&mut runtime, copied("see the manual now", MANUAL));
    let linked = "see [the manual](https://example.com/manual) now";
    assert_eq!(words(&runtime), linked);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(sent(&runtime).text, linked);
}

#[test]
fn what_is_no_web_address_and_what_goes_into_code_stays_as_copied() {
    let mut runtime = scene("tools");
    runtime.click("message");
    let script = r#"<p>see <a href="javascript:alert(1)">the manual</a> now</p>"#;
    pasted(&mut runtime, copied("see the manual now", script));
    assert_eq!(words(&runtime), "see the manual now");

    let mut runtime = scene("tools");
    runtime.click("message");
    type_in(&mut runtime, "```");
    let mut line = KeyEvent::from(Key::Enter);
    line.mods = Mods {
        shift: true,
        ..Mods::NONE
    };
    runtime.key(line);
    pasted(&mut runtime, copied("see the manual now", MANUAL));
    assert_eq!(words(&runtime), "```\nsee the manual now\n```");
}

/// As a Mac makes HTML of a clipboard that has the words as RTF only.
const FORMATTED: &str = r#"<html><head><style type="text/css">p.p1 {margin: 0.0px}</style></head><body>
<p class="p1"><b>One</b><span class="Apple-converted-space">&nbsp;</span>line</p>
<p class="p1">and <a href="https://example.com/manual">the manual</a></p>
</body></html>"#;

#[test]
fn words_that_are_only_there_as_formatted_text_are_pasted() {
    let linked = "One line\nand [the manual](https://example.com/manual)";
    let mut runtime = scene("tools");
    runtime.click("message");
    pasted(&mut runtime, copied("", FORMATTED));
    assert_eq!(words(&runtime), linked);

    // Without a link too, and once.
    let mut runtime = scene("tools");
    runtime.click("message");
    pasted(&mut runtime, copied("", "<p>Two</p>\n<p>lines</p>"));
    assert_eq!(words(&runtime), "Two\nlines");

    // A clipboard with nothing to read pastes nothing.
    pasted(&mut runtime, copied("", "<p></p>"));
    assert_eq!(words(&runtime), "Two\nlines");
}

#[test]
fn a_picture_copied_with_words_goes_with_them() {
    let mut runtime = scene("tools");
    runtime.click("message");
    let html = r#"<p>look at this <img src="https://example.com/p.png"></p>"#;
    pasted(
        &mut runtime,
        copied("look at this", html).with_image(image()),
    );
    assert_eq!(words(&runtime), "look at this");
    assert_eq!(main_of(&runtime).pictures().len(), 1);

    // One that the text only names is pasted instead of it.
    let only = r#"<img src="https://example.com/q.png">"#;
    let mut runtime = scene("tools");
    runtime.click("message");
    let named = copied("https://example.com/q.png", only).with_image(image());
    pasted(&mut runtime, named);
    assert_eq!(words(&runtime), "");
    assert_eq!(main_of(&runtime).pictures().len(), 1);

    // A picture of the text itself, as a word processor adds it, is left.
    let mut runtime = scene("tools");
    runtime.click("message");
    let rich = copied("see the manual now", MANUAL).with_image(image());
    pasted(&mut runtime, rich);
    assert!(words(&runtime).contains("](https://example.com/manual)"));
    assert_eq!(main_of(&runtime).pictures().len(), 0);
}

#[test]
fn a_link_pasted_into_a_side_chat_keeps_its_address() {
    let mut runtime = scene("side-pictures");
    runtime.click("side-field-aside");
    pasted(&mut runtime, copied("see the manual now", MANUAL));
    let chat = main_of(&runtime).side_chat("aside").expect("the side chat");
    assert_eq!(
        chat.field.text,
        "see [the manual](https://example.com/manual) now"
    );
    assert_eq!(words(&runtime), "");
}

#[test]
fn a_card_that_waits_after_its_turn_leaves_the_field_idle() {
    let mut runtime = scene("tools");
    // The server lists such a card as a question, whatever became of the run.
    let mut hears = |status: &str| {
        let at = "2026-03-01T10:00:00Z";
        let item = json!({"kind": "snapshot", "snapshot": {
            "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
            "projects": [{"id": "p1", "title": "Lighthouse", "workspaceRoot": "/work/lighthouse"}],
            "threads": [{
                "id": "t1", "projectId": "p1", "title": "Fog signal starts too late",
                "status": status,
                "activityRunStatus": (status != "completed").then_some(status),
                "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
                "runtimeMode": "full-access", "interactionMode": "default",
                "createdAt": at, "updatedAt": at,
                "pendingRuntimeRequest": {"id": "card", "kind": "user_input", "createdAt": at},
            }],
        }});
        let item = serde_json::from_value::<ShellItem>(item).expect("a snapshot");
        let mut fold = ShellFold::default();
        fold.apply(item);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            view.shell = Arc::new(fold.view());
            main.show_at_once(view);
        });
        settle(&mut runtime);
        let elements = runtime.elements();
        elements
            .iter()
            .any(|one| one.key.as_deref() == Some("stop"))
    };
    assert!(hears("waiting"));
    assert!(!hears("completed"));
}

/// A picture larger than the 10 MB that is sent, copied with words, is brought down like one
/// pasted alone, not dropped.
#[test]
fn a_large_picture_copied_with_words_is_brought_down() {
    // Noise does not pack: the PNG of it is as large as its pixels.
    let (side, mut seed) = (1800_u32, 0x2545_f491_u32);
    let rgba: Vec<u8> = (0..side * side * 4)
        .map(|at| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            if at % 4 == 3 {
                255
            } else {
                seed.to_le_bytes()[0]
            }
        })
        .collect();
    let large = ClipboardImage::from_rgba(side, side, &rgba).expect("a picture");
    assert!(large.png().len() > 10 * 1024 * 1024);

    let mut runtime = scene("tools");
    runtime.click("message");
    let html = r#"<p>look at this <img src="https://example.com/p.png"></p>"#;
    pasted(&mut runtime, copied("look at this", html).with_image(large));
    assert_eq!(words(&runtime), "look at this");
    let pictures = main_of(&runtime).pictures();
    assert_eq!(pictures.len(), 1, "the picture is gone");
    assert!(pictures[0].bytes.len() <= 10 * 1024 * 1024);
}

#[test]
fn a_file_dropped_on_the_conversation_goes_to_its_message() {
    let mut runtime = scene("tools");
    let folder = tempfile::tempdir().expect("a folder");
    let note = folder.path().join("note.txt");
    std::fs::write(&note, "x").expect("written");
    let shown = runtime.elements();
    let rows = shown.iter().find(|one| one.path.ends_with("/timeline"));
    let [x, _, w, _] = rows.expect("the conversation").rect;
    // In the middle of the window's height, which the conversation fills.
    let middle = (x + w / 2.0, SIZE.1 / 2.0);
    let over = Some(middle);
    // As a drag from outside goes: it comes over, then is let go. A step of it waits for the
    // next build, hence a frame before what settles.
    let says = |runtime: &Runtime<App>| runtime.find("file-drop").is_some();
    assert!(!says(&runtime));
    runtime.drag_files(vec![note.clone()], over);
    runtime.frame(FRAME);
    settle(&mut runtime);
    assert!(says(&runtime));
    // Over the message field too, and no longer where the thread ends.
    let shown = runtime.elements();
    let field = shown.iter().find(|one| one.path.ends_with("/composer"));
    let [left, top, wide, high] = field.expect("the message field").rect;
    for (at, said) in [
        ((left + wide / 2.0, top + high / 2.0), true),
        ((100.0, 26.0), false),
        (middle, true),
    ] {
        runtime.drag_files_to(Some(at));
        runtime.frame(FRAME);
        settle(&mut runtime);
        assert_eq!(says(&runtime), said, "{at:?}");
    }
    runtime.drag_files_leave();
    runtime.frame(FRAME);
    settle(&mut runtime);
    assert!(!says(&runtime));
    runtime.drag_files(vec![note.clone()], over);
    runtime.frame(FRAME);
    settle(&mut runtime);
    runtime.drop_files(vec![note], over);
    runtime.frame(FRAME);
    settle(&mut runtime);
    assert!(!says(&runtime));
    let files: Vec<&str> = { main_of(&runtime).files().iter() }
        .map(|file| file.name.as_str())
        .collect();
    assert_eq!(files, ["note.txt"]);
}
