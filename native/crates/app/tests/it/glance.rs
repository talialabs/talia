//! What a row of the thread list says at a glance: state, pull request, terminal, worktree, drafts.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use std::sync::Arc;
use talia_native::app::pages::Page;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main, Server};
use talia_native_client::send::Picture;
use talia_native_client::settings::Machine;
use talia_native_client::shell::{ThreadRow, ThreadState};
use talia_native_client::time::Millis;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::threads::choose;
use crate::{scene, scene_in, scene_timed, settle};
use std::cell::Cell;
use talia_native::app::poll;
use talia_native::app::row_layout::Edit;
use talia_native::scenes;
use talia_native_client::row_layout::{Form, Layout, Line};

fn asked(runtime: &Runtime<App>, method: &str) -> Vec<Value> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    { actions.iter() }
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
            _ => None,
        })
        .collect()
}

fn surface(runtime: &Runtime<App>) -> Option<Surface> {
    runtime
        .state
        .main()
        .expect("the main screen")
        .surface()
        .cloned()
}

#[test]
fn the_marks_of_a_row_open_what_they_stand_for() {
    let mut runtime = scene("marks");
    runtime.click("m1/card/row-terminal");
    settle(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.held_terminal(), Some("t-1"));
    runtime.click("m0/card/row-pull");
    settle(&mut runtime);
    assert!(matches!(
        surface(&runtime),
        Some(Surface::PullRequest { number: 12, .. })
    ));
    // The list of what is linked, for one issue too, with the issue in it.
    runtime.click("m0/card/row-issue");
    settle(&mut runtime);
    assert!(matches!(surface(&runtime), Some(Surface::PullRequests)));
    assert!(
        { runtime.elements().into_iter() }.any(|one| one.path.contains("linked-issues")),
        "the issue is in the list"
    );
    runtime.click("m3/card/row-issue");
    settle(&mut runtime);
    assert!(matches!(surface(&runtime), Some(Surface::PullRequests)));
    assert_eq!(
        runtime.state.main().and_then(Main::thread_id),
        Some("m3"),
        "of the thread whose row was pressed"
    );
    // A badge that stands for several pull requests has no page to open: a stack, and two apart.
    for (row, thread) in [("m4/card/row-pull", "m4"), ("m5/card/row-pull", "m5")] {
        runtime.click("m0/card/row-pull");
        settle(&mut runtime);
        runtime.click(row);
        settle(&mut runtime);
        assert!(matches!(surface(&runtime), Some(Surface::PullRequests)));
        assert_eq!(runtime.state.main().and_then(Main::thread_id), Some(thread));
    }
}

#[test]
fn an_issue_whose_question_got_no_answer_is_asked_again_on_a_new_connection() {
    let mut runtime = scene("marks");
    // The rows are drawn, so their issues have been asked for.
    let first = asked(&runtime, "issues.detail").len();
    assert!(first > 1, "{first}");
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".into(),
    };
    reply(&mut runtime, "issues.detail", Err(lost));
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "issues.detail").len(), first);
    change(&mut runtime, |main| main.set_config(&json!({})));
    let again = asked(&runtime, "issues.detail");
    assert_eq!(again.len(), first + 1, "{again:?}");
    // And no more than once, however often the connection is new.
    change(&mut runtime, |main| main.set_config(&json!({})));
    assert_eq!(asked(&runtime, "issues.detail").len(), first + 1);
}

#[test]
fn a_card_and_a_draft_show_the_kind_of_machine_of_their_server() {
    let mut runtime = drafted();
    let signs = |runtime: &Runtime<App>, kind: &str| -> Vec<String> {
        let end = format!("/machine-{kind}");
        { runtime.elements().into_iter() }
            .filter(|one| one.path.ends_with(&end))
            .map(|one| one.path.clone())
            .collect()
    };
    // The server says nothing of its machine.
    let drawn = signs(&runtime, "server");
    assert!(
        drawn.iter().any(|path| path.contains("/draft-")),
        "{drawn:?}"
    );
    assert!(
        drawn.iter().any(|path| !path.contains("/draft-")),
        "{drawn:?}"
    );
    change(&mut runtime, |main| {
        main.set_config(&json!({ "settings": { "environmentIcon": "mac-mini" } }));
    });
    assert_eq!(signs(&runtime, "server"), Vec::<String>::new());
    let changed = signs(&runtime, "mac-mini");
    assert!(
        drawn.iter().all(|path| {
            let card = path.trim_end_matches("/machine-server");
            changed.iter().any(|now| now.starts_with(card))
        }),
        "{drawn:?} {changed:?}"
    );
}

#[test]
fn issues_of_the_drawn_rows_are_asked_for_once() {
    let mut runtime = scene("marks");
    let now = talia_native::scenes::NOW;
    let main = runtime.state.main_mut().expect("the main screen");
    main.glance_tick(now);
    main.glance_tick(now + 120_000);
    // Three issues in two rows.
    assert_eq!(asked(&runtime, "issues.detail").len(), 3);
    assert!(
        asked(&runtime, "pullRequests.summary").is_empty(),
        "it was given"
    );
}

#[test]
fn a_server_that_can_is_asked_for_gitlabs_issues_together() {
    let mut runtime = scene("marks");
    let main = runtime.state.main_mut().expect("the main screen");
    let config = json!({"environment": {"capabilities": {"gitLabIssueSummaries": true}}});
    main.configured(&json!({"version": 1, "type": "snapshot", "config": config}));
    for row in &mut Arc::make_mut(&mut main.view.shell).threads {
        for link in Arc::make_mut(&mut Arc::make_mut(row).issues) {
            link.tracker = "gitlab".to_owned();
        }
    }
    main.glance_tick(talia_native::scenes::NOW);
    let detail = asked(&runtime, "issues.detail");
    assert!(
        detail.iter().all(|one| one["tracker"] != "gitlab"),
        "{detail:?}"
    );
    let read = asked(&runtime, "issues.summaries");
    assert_eq!(read.len(), 1, "one tracker project, one read");
    assert_eq!(read[0]["keys"].as_array().map(Vec::len), Some(3));
    assert_eq!(read[0]["scope"], "keeper/lamp");
    assert_eq!(read[0]["key"], Value::Null);
}

const PAINT: &str = "Paint the lantern room before the inspection";
const ASK: &str = "Ask the harbour master why the night bell rings twice\nand what the log says";

/// The scene with new threads, and the head of its list.
fn drafted() -> Runtime<App> {
    let mut runtime = scene("drafts");
    to_the_head(&mut runtime);
    runtime
}

/// The list starts at the open thread, which is further down.
fn to_the_head(runtime: &mut Runtime<App>) {
    let list = runtime.elements().into_iter();
    let mut list = list.filter(|one| one.key.as_deref() == Some("thread-list"));
    let [x, y, width, height] = list.next().expect("the list").rect;
    runtime.wheel(x + width / 2.0, y + height / 2.0, 9000.0);
    runtime.pointer_move(900.0, 400.0);
    settle(runtime);
}

fn main(runtime: &Runtime<App>) -> &Main {
    runtime.state.main().expect("the main screen")
}

/// The rows of new threads at the head of the list, from the top: what each says, and its path.
fn drafts(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let mut rows: Vec<(f32, String, String)> = runtime
        .elements()
        .into_iter()
        .filter_map(|one| {
            let name = one.accessible_name.as_deref()?;
            let says = name.strip_suffix(", Unsent draft, Lighthouse")?;
            Some((one.rect[1], says.to_owned(), one.path.clone()))
        })
        .collect();
    rows.sort_by(|one, other| one.0.total_cmp(&other.0));
    { rows.into_iter() }
        .map(|(_, says, path)| (says, path))
        .collect()
}

fn says(runtime: &Runtime<App>) -> Vec<String> {
    drafts(runtime).into_iter().map(|(says, _)| says).collect()
}

/// The path of the element of that name.
fn named(runtime: &Runtime<App>, name: &str) -> String {
    let found = runtime
        .elements()
        .into_iter()
        .find(|one| one.accessible_name.as_deref() == Some(name));
    found.unwrap_or_else(|| panic!("no {name}")).path.clone()
}

fn press(runtime: &mut Runtime<App>, path: &str) {
    runtime.click(path);
    settle(runtime);
}

/// Presses "Discard draft" of the draft's row that says that.
fn discard(runtime: &mut Runtime<App>, words: &str) {
    let found = drafts(runtime).into_iter().find(|(says, _)| says == words);
    let (_, path) = found.unwrap_or_else(|| panic!("no draft {words}"));
    let card = path.strip_suffix("/card").unwrap_or(&path);
    let button = runtime
        .elements()
        .into_iter()
        .find(|one| one.path.starts_with(card) && one.path.ends_with("draft-discard"))
        .map(|one| one.path.clone());
    press(runtime, &button.expect("its button"));
}

/// Presses the row of the draft that says that.
fn open(runtime: &mut Runtime<App>, words: &str) {
    let found = drafts(runtime).into_iter().find(|(says, _)| says == words);
    press(
        runtime,
        &found.unwrap_or_else(|| panic!("no draft {words}")).1,
    );
}

fn enter(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// ⌘Z on a Mac and Ctrl+Z elsewhere.
fn undo_key(runtime: &mut Runtime<App>) {
    let mac = cfg!(target_os = "macos");
    runtime.key(KeyEvent {
        key: Key::Command('z'),
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            ..Mods::default()
        },
    });
    settle(runtime);
}

#[test]
fn drafts_stand_at_the_head_of_the_list_and_open() {
    let mut runtime = drafted();
    let first = ASK.lines().next().expect("a line");
    // The latest begun first, each with its first line.
    assert_eq!(says(&runtime), [first, PAINT]);
    open(&mut runtime, PAINT);
    assert_eq!(main(&runtime).draft_words(), PAINT);
    enter(&mut runtime, "!");
    // The row of the open one stays as it was when it was opened.
    assert_eq!(says(&runtime), [first, PAINT]);
    open(&mut runtime, first);
    assert_eq!(main(&runtime).draft_words(), ASK);
    assert_eq!(says(&runtime), [first.to_owned(), format!("{PAINT}!")]);
    // "New thread" takes only an empty one, so both stay.
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    settle(&mut runtime);
    let new = main(&runtime).thread_id().map(str::to_owned);
    assert_eq!(main(&runtime).draft_words(), "");
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    settle(&mut runtime);
    assert_eq!(main(&runtime).thread_id().map(str::to_owned), new);
    assert_eq!(drafts(&runtime).len(), 2);
}

#[test]
fn a_draft_thrown_away_comes_back_and_no_other_is_touched() {
    let mut runtime = drafted();
    let first = ASK.lines().next().expect("a line");
    open(&mut runtime, first);
    let asking = main(&runtime).thread_id().map(str::to_owned);
    discard(&mut runtime, PAINT);
    assert_eq!(says(&runtime), [first]);
    assert_eq!(main(&runtime).draft_words(), ASK);
    assert_eq!(main(&runtime).thread_id().map(str::to_owned), asking);
    assert!(
        main(&runtime).unsent_mark("t3", true),
        "it has its own words"
    );
    let back = named(&runtime, "Undo");
    press(&mut runtime, &back);
    assert_eq!(says(&runtime), [first, PAINT]);
    open(&mut runtime, PAINT);
    assert_eq!(main(&runtime).draft_words(), PAINT);

    // The open one too: the field is emptied, and both come back where the keyboard is.
    discard(&mut runtime, PAINT);
    assert_eq!(says(&runtime), [first]);
    assert_eq!(main(&runtime).draft_words(), "");
    undo_key(&mut runtime);
    assert_eq!(says(&runtime), [first, PAINT]);
    assert_eq!(main(&runtime).draft_words(), PAINT);
}

#[test]
fn a_thread_loses_only_what_is_not_sent_and_newer_words_are_kept() {
    let mut runtime = drafted();
    let row = |runtime: &Runtime<App>| {
        let found = runtime
            .elements()
            .into_iter()
            .find(|one| one.path.contains("/t3/card/") && one.path.ends_with("row-discard"));
        found.map(|one| one.path.clone())
    };
    let button = row(&runtime).expect("a thread with words says so");
    press(&mut runtime, &button);
    assert!(!main(&runtime).unsent_mark("t3", true));
    assert!(row(&runtime).is_none());
    assert_eq!(drafts(&runtime).len(), 2);
    // Words written since are not written over.
    let main_mut = runtime.state.main_mut().expect("the main screen");
    main_mut.open_row("t3");
    settle(&mut runtime);
    press(&mut runtime, "composer");
    enter(&mut runtime, "Newer");
    let back = named(&runtime, "Undo");
    press(&mut runtime, &back);
    assert_eq!(main(&runtime).draft_words(), "Newer");
    named(&runtime, "Undo");
}

#[test]
fn the_menu_of_a_draft_throws_it_away() {
    let mut runtime = drafted();
    let first = ASK.lines().next().expect("a line");
    let path = drafts(&runtime)[1].1.clone();
    let found = runtime.elements().into_iter().find(|one| one.path == path);
    let [x, y, w, h] = found.expect("the row").rect;
    runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    named(&runtime, "Project settings");
    choose(&mut runtime, "Discard draft");
    assert_eq!(says(&runtime), [first]);
}

thread_local! {
    /// What the app's clock says; each test has its own thread.
    static NOW: std::cell::Cell<Millis> = const { std::cell::Cell::new(talia_native::scenes::NOW) };
}

#[test]
fn what_is_thrown_away_is_gone_with_the_offer() {
    let mut runtime = crate::scene_timed("drafts", || NOW.get());
    to_the_head(&mut runtime);
    discard(&mut runtime, PAINT);
    named(&runtime, "Undo");
    NOW.set(NOW.get() + 60_000);
    runtime.update(|_, _| ());
    settle(&mut runtime);
    assert!(
        runtime
            .elements()
            .iter()
            .all(|one| one.accessible_name.as_deref() != Some("Undo")),
        "the offer is over"
    );
    undo_key(&mut runtime);
    assert_eq!(says(&runtime).len(), 1);
}

fn change(runtime: &mut Runtime<App>, what: impl FnOnce(&mut Main)) {
    what(runtime.state.main_mut().expect("the main screen"));
    settle(runtime);
}

/// Whether a message that comes back still has the comment on the diff that it links to.
fn comment_comes_back(discarded: bool) -> bool {
    let mut runtime = scene("diff");
    crate::diff_comments::comment(&mut runtime, "Why 900?");
    press(&mut runtime, "message");
    enter(&mut runtime, "please");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let sent = |runtime: &Runtime<App>| {
        let Server::Scripted(actions) = &main(runtime).server else {
            panic!("a scripted server");
        };
        let found = actions.iter().rev().find_map(|action| match action {
            Action::Send { thread, message } => Some((thread.clone(), message.clone())),
            _ => None,
        });
        found.expect("a message")
    };
    let (thread, message) = sent(&runtime);
    assert!(message.context.is_some());
    // While it is under way something else is begun, and thrown away from another thread.
    enter(&mut runtime, "later");
    change(&mut runtime, |main| main.open_thread("t2"));
    if discarded {
        let of = thread.clone();
        change(&mut runtime, |main| main.discard_draft(&of));
    }
    let of = thread.clone();
    change(&mut runtime, |main| {
        main.heard(Event::NotSent {
            thread: of,
            message,
            reason: "The connection broke.".into(),
            maybe_arrived: false,
        });
    });
    change(&mut runtime, |main| main.open_thread(&thread));
    assert!(main(&runtime).draft_words().contains("t3-context:"));
    press(&mut runtime, "message");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    sent(&runtime).1.context.is_some()
}

#[test]
fn a_message_that_comes_back_has_its_comment() {
    assert!(comment_comes_back(false));
}

#[test]
fn a_message_under_way_keeps_its_comment_when_a_later_draft_is_discarded() {
    assert!(comment_comes_back(true));
}

/// The thread's own words and picture go and come back while the field holds a queued message.
#[test]
fn a_queued_message_that_is_edited_is_not_the_draft() {
    let mut runtime = scene("queue");
    let thread = main(&runtime).thread_id().expect("a thread").to_owned();
    let run = main(&runtime).thread().expect("loaded").queued[1]
        .run
        .clone();
    change(&mut runtime, |main| {
        main.draft.replace_text("My own");
        let picture = Picture::new("lamp.png", b"\x89PNG\r\n\x1a\n".to_vec());
        main.attach(picture.expect("a picture"));
        main.edit_queued(&run);
    });
    let edited = main(&runtime).draft_words();
    assert_ne!(edited, "My own");
    change(&mut runtime, |main| main.discard_draft(&thread));
    assert_eq!(main(&runtime).draft_words(), edited);
    assert!(main(&runtime).pictures().is_empty());
    change(&mut runtime, |main| {
        assert!(main.undo_last_thread_action());
    });
    assert_eq!(main(&runtime).draft_words(), edited);
    assert_eq!(main(&runtime).pictures().len(), 1);
    change(&mut runtime, Main::cancel_queued_edit);
    let own = crate::attached_words::told(&main(&runtime).draft_words());
    assert_eq!(own, "My own <lamp.png> ");
}

fn reply(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let (number, _) = crate::threads::asked(runtime, method).expect("asked");
    change(runtime, |main| {
        main.heard(Event::Answered { number, answer })
    });
}

/// "Open draft" of a message that outlives the draft: words written there would have no thread.
#[test]
fn open_draft_of_a_discarded_draft_opens_nothing() {
    let mut runtime = scene("tools");
    press(&mut runtime, "new-thread");
    crate::take_the_current(&mut runtime);
    let id = main(&runtime).thread_id().expect("a new one").to_owned();
    enter(&mut runtime, "Light the lamp");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    change(&mut runtime, |main| main.open_thread("t1"));
    let full = Refusal {
        tag: String::new(),
        text: "The server is full.".into(),
    };
    reply(&mut runtime, "orchestration.launchThread", Err(full));
    discard(&mut runtime, "Light the lamp");
    press(&mut runtime, "notice-1/content/words/actions/action");
    assert_ne!(main(&runtime).thread_id(), Some(id.as_str()));
}

/// The only thread on the screen: its tab goes with it.
#[test]
fn the_tab_of_the_open_draft_goes_when_it_is_discarded() {
    for page in [false, true] {
        let mut runtime = drafted();
        open(&mut runtime, PAINT);
        let id = main(&runtime).thread_id().expect("a draft").to_owned();
        if page {
            change(&mut runtime, Main::new_tab);
            change(&mut runtime, |main| {
                main.open_page_from_launcher(Page::Issues);
            });
        }
        change(&mut runtime, |main| main.discard_draft(&id));
        let layout = main(&runtime).layout().expect("tabs");
        let of = layout.tabs().filter_map(|tab| tab.content.thread());
        assert_eq!(of.filter(|of| of.thread == id).count(), 0, "{page}");
    }
}

/// Behind a new tab the discarded thread is not kept as the open one.
#[test]
fn a_draft_behind_a_new_tab_is_left_when_discarded() {
    let mut runtime = drafted();
    open(&mut runtime, PAINT);
    let id = main(&runtime).thread_id().expect("a draft").to_owned();
    change(&mut runtime, |main| main.open_row(&id));
    change(&mut runtime, Main::new_tab);
    let of = main(&runtime).thread_id().map(str::to_owned);
    change(&mut runtime, |main| main.discard_draft(&id));
    assert_ne!(main(&runtime).thread_id(), Some(id.as_str()), "was {of:?}");
    change(&mut runtime, |main| {
        assert!(main.undo_last_thread_action());
    });
    change(&mut runtime, |main| main.open_thread(&id));
    assert_eq!(main(&runtime).draft_words(), PAINT);
}

/// A launch whose answer was lost is thrown away; the list has the thread; "Undo".
#[test]
fn undo_does_not_bring_back_words_that_the_started_thread_has() {
    let mut runtime = scene("tools");
    press(&mut runtime, "new-thread");
    crate::take_the_current(&mut runtime);
    let id = main(&runtime).thread_id().expect("a new one").to_owned();
    enter(&mut runtime, "Light the lamp");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".into(),
    };
    reply(&mut runtime, "orchestration.launchThread", Err(lost));
    assert_eq!(main(&runtime).draft_words(), "Light the lamp");
    let of = id.clone();
    change(&mut runtime, |main| main.discard_draft(&of));
    let of = id.clone();
    change(&mut runtime, |main| {
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        let row = ThreadRow::sample(&of, "Light", "Lighthouse", ThreadState::Working, 0);
        shell.threads.insert(0, Arc::new(row));
        view.shell = Arc::new(shell);
        main.show_at_once(view);
    });
    change(&mut runtime, |main| {
        assert!(main.undo_last_thread_action());
    });
    change(&mut runtime, |main| main.open_thread(&id));
    let main = main(&runtime);
    assert_eq!(
        (main.draft_words().as_str(), main.notice.as_deref()),
        ("", None),
        "the thread was started with these words"
    );
}

/// The late failure of an upload from before "Undo" spoils the file that arrived after it.
#[test]
fn an_upload_from_before_the_discard_does_not_spoil_the_file() {
    let mut runtime = scene("tools");
    let thread = main(&runtime).thread_id().expect("a thread").to_owned();
    change(&mut runtime, |main| {
        main.attach_file("notes.txt", b"the lamp".to_vec());
    });
    let method = "attachments.createUploadUrl";
    let (first, _) = crate::threads::asked(&runtime, method).expect("asked");
    change(&mut runtime, |main| main.discard_draft(&thread));
    change(&mut runtime, |main| {
        assert!(main.undo_last_thread_action());
    });
    let (second, _) = crate::threads::asked(&runtime, method).expect("asked");
    assert_ne!(first, second);
    let address =
        serde_json::json!({"attachmentId": "a2", "relativeUrl": "/api/attachments/upload/u.s"});
    reply(&mut runtime, method, Ok(address));
    let Server::Scripted(actions) = &main(&runtime).server else {
        panic!("a scripted server");
    };
    let upload = actions.iter().rev().find_map(|action| match action {
        Action::Upload { number, .. } => Some(*number),
        _ => None,
    });
    let number = upload.expect("an upload");
    change(&mut runtime, |main| {
        main.heard(Event::Answered {
            number,
            answer: Ok(Value::Null),
        });
    });
    assert!(main(&runtime).files_ready());
    let late = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".into(),
    };
    change(&mut runtime, |main| {
        main.heard(Event::Answered {
            number: first,
            answer: Err(late),
        });
    });
    assert!(main(&runtime).files_ready());
}

/// The folder's branches were answered while the draft was thrown away: it still gets them.
#[test]
fn a_draft_that_comes_back_knows_the_branches_of_its_folder() {
    let mut runtime = scene("tools");
    press(&mut runtime, "new-thread");
    crate::take_the_current(&mut runtime);
    let id = main(&runtime).thread_id().expect("a new one").to_owned();
    enter(&mut runtime, "Light the lamp");
    settle(&mut runtime);
    let (number, _) = crate::threads::asked(&runtime, "vcs.listRefs").expect("asked");
    change(&mut runtime, |main| main.open_thread("t1"));
    discard(&mut runtime, "Light the lamp");
    let answer = Ok(serde_json::json!({"isRepo": true, "hasPrimaryRemote": false, "refs": []}));
    change(&mut runtime, |main| {
        main.heard(Event::Answered { number, answer })
    });
    change(&mut runtime, |main| {
        assert!(main.undo_last_thread_action());
    });
    change(&mut runtime, |main| main.open_thread(&id));
    let (again, _) = crate::threads::asked(&runtime, "vcs.listRefs").expect("asked");
    let draft = main(&runtime).new_draft().expect("the draft");
    assert!(draft.refs.is_some() || again != number, "never asked again");
}

/// The checkout of a pull request was answered while the draft was thrown away.
#[test]
fn a_draft_that_comes_back_has_the_pull_request_checked_out_for_it() {
    let mut runtime = scene("tools");
    press(&mut runtime, "new-thread");
    crate::take_the_current(&mut runtime);
    let id = main(&runtime).thread_id().expect("a new one").to_owned();
    enter(&mut runtime, "Light the lamp");
    let address = "https://github.com/keeper/lamp/pull/42";
    change(&mut runtime, |main| main.open_checkout(address));
    let status = serde_json::json!({"isRepo": true, "workingTree": {"files": []}});
    reply(&mut runtime, "vcs.refreshStatus", Ok(status));
    let found = serde_json::json!({"pullRequest": {"number": 42, "title": "Trim the wick",
        "url": address, "baseBranch": "main", "headBranch": "wick-trim", "state": "open"}});
    reply(&mut runtime, "git.resolvePullRequest", Ok(found));
    change(&mut runtime, |main| main.confirm_checkout(false));
    let method = "git.preparePullRequestThread";
    let (number, _) = crate::threads::asked(&runtime, method).expect("asked");
    change(&mut runtime, |main| main.open_thread("t1"));
    let of = id.clone();
    change(&mut runtime, |main| main.discard_draft(&of));
    let prepared = serde_json::json!({"branch": "wick-trim", "worktreePath": "/w/wick-trim",
        "pullRequest": {"url": address}});
    change(&mut runtime, |main| {
        main.heard(Event::Answered {
            number,
            answer: Ok(prepared),
        });
    });
    change(&mut runtime, |main| {
        assert!(main.undo_last_thread_action());
    });
    change(&mut runtime, |main| main.open_thread(&id));
    let refs = serde_json::json!({"isRepo": true, "hasPrimaryRemote": false,
        "refs": [{"name": "main", "current": true, "isDefault": true}]});
    reply(&mut runtime, "vcs.listRefs", Ok(refs));
    assert!(
        runtime
            .elements()
            .into_iter()
            .any(|one| { one.accessible_name.as_deref() == Some("Work in: Current worktree") })
    );
}

thread_local! {
    static PASSED: Cell<i64> = const { Cell::new(0) };
}

fn timed() -> Runtime<App> {
    scene_timed("marks", || scenes::NOW + PASSED.get())
}

fn pass(runtime: &mut Runtime<App>, wait: i64) {
    PASSED.set(PASSED.get() + wait);
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// Rests the pointer on an element until its card is up.
fn rest_on(runtime: &mut Runtime<App>, id: &str) {
    let (x, y) = runtime.find(id).unwrap_or_else(|| panic!("{id} is there"));
    runtime.pointer_move(x, y);
    settle(runtime);
    pass(runtime, 600);
}

fn labelled(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|one| {
        let said = one.accessible_name.as_deref();
        one.label.as_deref() == Some(words) || said == Some(words)
    })
}

#[test]
fn a_row_under_a_resting_pointer_says_what_its_thread_does() {
    let mut runtime = timed();
    let (x, y) = runtime.find("m4/card").expect("the row of the stack");
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    pass(&mut runtime, 599);
    assert!(!labelled(&runtime, "About this thread"));
    pass(&mut runtime, 1);
    assert!(labelled(&runtime, "About this thread"));
    assert!(labelled(&runtime, "Stack of 2 pull requests"));
    // A press takes it away, and it stays away while the pointer rests there.
    runtime.click("m4/card");
    settle(&mut runtime);
    pass(&mut runtime, 700);
    assert!(!labelled(&runtime, "About this thread"));
}

#[test]
fn the_card_of_a_badge_lists_what_it_stands_for_and_opens_it() {
    let mut runtime = timed();
    rest_on(&mut runtime, "m4/card/row-pull");
    assert!(labelled(&runtime, "Pull requests"));
    let line = "#17 Trim the wick";
    assert!(labelled(&runtime, line));
    let (x, y) = runtime.find("card-pull:keeper~lamp:17").expect("its line");
    // The way to the card crosses nothing that takes it away.
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    pass(&mut runtime, 300);
    assert!(labelled(&runtime, "Pull requests"), "the card stays");
    runtime.click("card-pull:keeper~lamp:17");
    settle(&mut runtime);
    assert!(matches!(
        surface(&runtime),
        Some(Surface::PullRequest { number: 17, .. })
    ));
    assert_eq!(runtime.state.main().and_then(Main::thread_id), Some("m4"));
    // The card is gone; what is beside the thread may be headed the same.
    assert!(!drawn(&runtime, "card-pull:keeper~lamp:17"));

    rest_on(&mut runtime, "m3/card/row-issue");
    assert!(labelled(&runtime, "Linked issues"));
    assert!(labelled(&runtime, "#9 The lamp flickers"));
}

/// Whether an element of this path is drawn.
fn drawn(runtime: &Runtime<App>, path: &str) -> bool {
    runtime.find(path).is_some()
}

fn edit(runtime: &mut Runtime<App>, edit: &Edit) {
    runtime.update(|app, _| app.edit_rows(edit));
    settle(runtime);
}

#[test]
fn a_card_is_drawn_as_the_row_layout_says() {
    let mut runtime = scene("marks");
    assert!(drawn(&runtime, "m0/card/row-pull"));
    assert!(!drawn(&runtime, "m0/card/branch"));
    edit(
        &mut runtime,
        &Edit::Move("pullRequest".into(), Line::Hidden, 0),
    );
    assert!(!drawn(&runtime, "m0/card/row-pull"));
    edit(&mut runtime, &Edit::Move("branch".into(), Line::Bottom, 0));
    edit(&mut runtime, &Edit::Form("branch".into(), Form::Compact));
    assert!(drawn(&runtime, "m0/card/branch"));
    edit(
        &mut runtime,
        &Edit::Form("environment".into(), Form::Compact),
    );
    assert!(drawn(&runtime, "m0/card/environment"));
    // The settled lines hide what a card does.
    edit(&mut runtime, &Edit::Reset);
    assert!(drawn(&runtime, "m0/card/row-pull"));
    assert!(!drawn(&runtime, "m0/card/branch"));
}

/// Where the first draft's card writes these words, and the card's height; none where the card
/// does not write them.
fn in_draft(runtime: &Runtime<App>, words: &str) -> (Option<[f32; 4]>, f32) {
    let card = drafts(runtime).swap_remove(0).1;
    let elements = runtime.elements();
    let whole = elements.iter().find(|one| one.path == card);
    let height = whole.expect("the draft's card").rect[3];
    let within = format!("{card}/");
    let written = elements
        .iter()
        .find(|one| one.path.starts_with(&within) && one.text.as_deref() == Some(words));
    (written.map(|one| one.rect), height)
}

#[test]
fn a_drafts_card_is_drawn_as_the_row_layout_says() {
    let mut runtime = drafted();
    let server = main(&runtime).environment.clone();
    let says = drafts(&runtime).swap_remove(0).0;
    let top = |runtime: &Runtime<App>, words: &str| in_draft(runtime, words).0.map(|at| at[1]);
    let title = top(&runtime, &says).expect("what is written");
    assert!(top(&runtime, "Lighthouse").expect("the project") < title);
    // The mark stands at the end of the bottom line, where the default card has the time.
    assert!(top(&runtime, "Draft").expect("the mark") > title);
    assert_eq!(in_draft(&runtime, &server).1, 78.0);

    edit(
        &mut runtime,
        &Edit::Move("projectName".into(), Line::Bottom, 0),
    );
    let title = top(&runtime, &says).expect("what is written");
    assert!(top(&runtime, "Lighthouse").expect("the project") > title);

    edit(
        &mut runtime,
        &Edit::Move("environment".into(), Line::Hidden, 0),
    );
    edit(
        &mut runtime,
        &Edit::Move("projectName".into(), Line::Hidden, 0),
    );
    assert_eq!(top(&runtime, &server), None);
    assert_eq!(top(&runtime, "Lighthouse"), None);
    // The bottom line has nothing for a draft any more: it folds, and the mark takes the corner.
    let title = top(&runtime, &says).expect("what is written");
    assert!(top(&runtime, "Draft").expect("the mark") < title);
    assert_eq!(in_draft(&runtime, "Draft").1, 60.0);
}

fn editor() -> Runtime<App> {
    let mut runtime = scene_in("appearance", (1200.0, 2400.0), || scenes::NOW);
    // Down to the editor, however much of the page stands above it.
    let y = point(&runtime, "row-customize", 0.5)[1];
    runtime.wheel(800.0, 450.0, 200.0 - y);
    settle(&mut runtime);
    runtime.click("row-customize");
    settle(&mut runtime);
    let y = point(&runtime, "row-customize", 0.5)[1];
    runtime.wheel(800.0, 450.0, 200.0 - y);
    settle(&mut runtime);
    runtime
}

fn layout(runtime: &Runtime<App>) -> Layout {
    let now = runtime.state.main().map(Main::row_layout);
    now.expect("a layout")
}

/// The keys of a line's items, as they stand.
fn line(runtime: &Runtime<App>, line: Line) -> Vec<String> {
    let layout = layout(runtime);
    layout.line(line).iter().map(|token| token.key()).collect()
}

/// A point of an element, `across` of its width from its left.
fn point(runtime: &Runtime<App>, id: &str, across: f32) -> [f32; 2] {
    let elements = runtime.elements();
    let found = { elements.iter() }.find(|one| one.path.ends_with(id));
    let [x, y, w, h] = found.unwrap_or_else(|| panic!("no {id}")).rect;
    [x + w * across, y + h / 2.0]
}

/// Takes an item by its chip and holds it over a place.
fn hold(runtime: &mut Runtime<App>, item: &str, to: [f32; 2]) {
    let from = point(runtime, &format!("row-item:{item}"), 0.5);
    runtime.pointer_move(from[0], from[1]);
    runtime.pointer_down(from[0], from[1]);
    settle(runtime);
    for [x, y] in [[from[0] + 8.0, from[1]], to] {
        runtime.pointer_move(x, y);
        settle(runtime);
    }
}

fn let_go(runtime: &mut Runtime<App>, [x, y]: [f32; 2]) {
    runtime.pointer_up(x, y);
    settle(runtime);
}

#[test]
fn an_item_of_a_row_is_dragged_within_a_line_to_another_and_off_the_card() {
    let mut runtime = editor();
    // From the shelf to before the title.
    let to = point(&runtime, "row-item:title", 0.2);
    hold(&mut runtime, "branch", to);
    assert!(drawn(&runtime, "row-drop-mark"));
    let_go(&mut runtime, to);
    assert_eq!(line(&runtime, Line::Middle), ["branch", "title"]);
    assert!(!drawn(&runtime, "row-drop-mark"));
    // Within a line.
    let to = point(&runtime, "row-item:projectName", 0.8);
    hold(&mut runtime, "projectIcon", to);
    let_go(&mut runtime, to);
    assert_eq!(
        line(&runtime, Line::Top)[..2],
        ["projectName", "projectIcon"]
    );
    // Off the card hides.
    let to = point(&runtime, "row-same-height", 0.5);
    hold(&mut runtime, "branch", to);
    assert!(labelled(&runtime, "Release to hide"));
    let_go(&mut runtime, to);
    assert_eq!(line(&runtime, Line::Hidden), ["branch"]);
    // The title stays.
    hold(&mut runtime, "title", to);
    assert!(labelled(&runtime, "The title always shows"));
    let_go(&mut runtime, to);
    assert_eq!(line(&runtime, Line::Middle), ["title"]);
    // The shelf's spacer adds one where it is let go; a spacer that leaves the card is gone.
    let to = point(&runtime, "row-item:environment", 0.2);
    hold(&mut runtime, "new-spacer", to);
    let_go(&mut runtime, to);
    let bottom = line(&runtime, Line::Bottom);
    assert!(bottom[0].starts_with("spacer-"), "{bottom:?}");
    let to = point(&runtime, "row-same-height", 0.5);
    hold(&mut runtime, &bottom[0], to);
    assert!(labelled(&runtime, "Release to remove"));
    let_go(&mut runtime, to);
    assert_eq!(line(&runtime, Line::Bottom)[0], "environment");
    assert_eq!(line(&runtime, Line::Hidden), ["branch"]);
}

#[test]
fn an_item_of_a_row_is_moved_with_the_keyboard_and_keeps_it() {
    let mut runtime = editor();
    let press = |runtime: &mut Runtime<App>, key: Key| {
        let mods = Mods::default();
        runtime.key(KeyEvent { key, mods });
        settle(runtime);
    };
    runtime.click("row-item:projectName");
    settle(&mut runtime);
    press(&mut runtime, Key::Left);
    assert_eq!(line(&runtime, Line::Top)[0], "projectName");
    press(&mut runtime, Key::Down);
    assert_eq!(line(&runtime, Line::Middle), ["projectName", "title"]);
    press(&mut runtime, Key::Right);
    assert_eq!(line(&runtime, Line::Middle), ["title", "projectName"]);
    press(&mut runtime, Key::Delete);
    assert_eq!(line(&runtime, Line::Hidden), ["branch", "projectName"]);
    press(&mut runtime, Key::Up);
    assert_eq!(
        layout(&runtime).find("projectName").map(|at| at.0),
        Some(Line::Bottom)
    );
    // A spacer pressed on the shelf ends the bottom line and takes the keyboard there.
    runtime.click("row-item:new-spacer");
    settle(&mut runtime);
    let before = line(&runtime, Line::Bottom);
    let spacer = before.last().cloned().expect("an item");
    assert!(spacer.starts_with("spacer-"), "{before:?}");
    press(&mut runtime, Key::Left);
    let after = line(&runtime, Line::Bottom);
    assert!(after[after.len() - 2].starts_with("spacer-"), "{after:?}");
    press(&mut runtime, Key::Backspace);
    assert_eq!(line(&runtime, Line::Bottom).len(), before.len() - 1);
}

#[test]
fn an_item_of_a_row_says_its_looks_and_the_layout_goes_back() {
    let mut runtime = editor();
    // A press on the shelf adds to the bottom line.
    runtime.click("row-item:branch");
    settle(&mut runtime);
    assert_eq!(
        layout(&runtime).find("branch").map(|at| at.0),
        Some(Line::Bottom)
    );
    runtime.click("row-item:branch");
    settle(&mut runtime);
    runtime.click("row-form-compact");
    settle(&mut runtime);
    runtime.click("row-same-height");
    settle(&mut runtime);
    let now = layout(&runtime);
    assert_eq!(
        now.find("branch").and_then(|at| at.2.form),
        Some(Form::Compact)
    );
    assert!(now.keep[0]);
    runtime.click("row-hide");
    settle(&mut runtime);
    assert_eq!(line(&runtime, Line::Hidden), ["branch"]);
    runtime.click("row-reset");
    settle(&mut runtime);
    assert!(layout(&runtime).is_default());
}

/// What the sample rows of the editor say of themselves, in their order.
fn samples(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    let rows = elements.iter().filter(|one| {
        let last = one.path.rsplit('/').next().unwrap_or_default();
        one.path.contains("row-samples") && last.starts_with("preview-thread-")
    });
    rows.filter_map(|one| one.accessible_name.as_deref().map(str::to_owned))
        .collect()
}

/// Whether a sample row draws this name of a machine.
fn drawn_on(runtime: &Runtime<App>, machine: &str) -> bool {
    runtime.elements().iter().any(|one| {
        one.path.contains("row-samples")
            && [&one.text, &one.label, &one.accessible_name]
                .into_iter()
                .any(|said| said.as_deref() == Some(machine))
    })
}

/// A long name in a sample card gives way to the marks: nothing of the card leaves it.
fn each_card_holds_its_marks(runtime: &Runtime<App>) {
    let elements = runtime.elements();
    let cards = elements.iter().filter(|one| {
        let last = one.path.rsplit('/').next().unwrap_or_default();
        last.starts_with("preview-thread-")
    });
    for card in cards {
        let within = format!("{}/", card.path);
        for one in elements.iter().filter(|one| one.path.starts_with(&within)) {
            let [x, _, w, _] = one.rect;
            assert!(x + w <= card.rect[0] + card.rect[2] + 0.5, "{}", one.path);
        }
    }
}

#[test]
fn the_editor_draws_sample_threads_and_a_new_mix_of_them_when_asked() {
    let mut runtime = editor();
    let fixed = samples(&runtime);
    assert_eq!(fixed.len(), 8);
    assert_eq!(fixed[0], "Add dynamic workflows to mobile, working");
    assert_eq!(fixed[5], "Speed up the build cache, waiting");
    // One server: the samples are on it, until a second machine is asked for.
    assert!(!drawn_on(&runtime, "Studio Mac"));
    runtime.click("row-several");
    settle(&mut runtime);
    assert!(drawn_on(&runtime, "Studio Mac"));
    each_card_holds_its_marks(&runtime);
    runtime.click("row-shuffle");
    settle(&mut runtime);
    let mixed = samples(&runtime);
    assert_eq!(mixed.len(), 8);
    assert_ne!(mixed, fixed);
    each_card_holds_its_marks(&runtime);
}

#[test]
fn a_layout_an_agent_set_is_taken_once_and_an_edit_here_wins_over_it() {
    let mut runtime = scene("marks");
    let said = json!({"settings": {
        "defaultSidebarRowLayout": {"hidden": ["projectName"]},
        "defaultSidebarRowLayoutSetAt": "2026-12-22T10:00:00.000Z",
    }});
    runtime.update(|app, _| app.main_mut().expect("the main screen").set_config(&said));
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    let now = layout(&runtime);
    assert_eq!(now.find("projectName").map(|at| at.0), Some(Line::Hidden));
    edit(&mut runtime, &Edit::Reset);
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    assert!(layout(&runtime).is_default());
}

#[test]
fn the_card_of_a_row_says_what_its_thread_was_handed_off_from() {
    let mut runtime = timed();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        let shell = Arc::make_mut(&mut main.view.shell);
        for row in shell.threads.iter_mut().filter(|row| row.id == "m4") {
            Arc::make_mut(row).handed_off_from = ["codex".to_owned(), "gone".to_owned()].into();
        }
    });
    settle(&mut runtime);
    let (x, y) = runtime.find("m4/card").expect("the row");
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    pass(&mut runtime, 600);
    let elements = runtime.elements();
    let said = elements
        .iter()
        .filter_map(|one| one.accessible_name.as_deref());
    let said: Vec<&str> = said
        .filter(|words| words.starts_with("Handed off from "))
        .collect();
    assert_eq!(said.len(), 1);
    assert!(said[0].ends_with(", gone"), "{}", said[0]);
}

/// How wide the card being arranged and the samples are drawn.
fn sample_widths(runtime: &Runtime<App>) -> [f32; 2] {
    let elements = runtime.elements();
    ["row-stage", "row-samples"].map(|id| {
        let found = { elements.iter() }.find(|one| one.path.ends_with(id));
        found.unwrap_or_else(|| panic!("no {id}")).rect[2].round()
    })
}

fn edge_key(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

/// Takes the samples' right edge and holds it this far from where it was taken.
fn pull_edge(runtime: &mut Runtime<App>, by: f32) -> [f32; 2] {
    let [x, y] = point(runtime, "row-samples-edge", 0.5);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    settle(runtime);
    for x in [x + by / 2.0, x + by] {
        runtime.pointer_move(x, y);
        settle(runtime);
    }
    [x + by, y]
}

#[test]
fn the_samples_edge_is_dragged_wider_and_narrower_within_its_limits() {
    let mut runtime = editor();
    // As wide as the thread list.
    assert_eq!(sample_widths(&runtime), [256.0, 256.0]);
    let drag = |runtime: &mut Runtime<App>, by: f32| {
        let to = pull_edge(runtime, by);
        let_go(runtime, to);
        sample_widths(runtime)
    };
    assert_eq!(drag(&mut runtime, 40.0), [296.0, 296.0]);
    assert_eq!(drag(&mut runtime, -60.0), [236.0, 236.0]);
    assert_eq!(drag(&mut runtime, 500.0), [352.0, 352.0]);
    assert_eq!(drag(&mut runtime, -500.0), [208.0, 208.0]);
    // A long name gives way in the narrow row: nothing of a card leaves it.
    each_card_holds_its_marks(&runtime);
    // Past a limit and back again, the edge is where the pointer is.
    let [x, y] = pull_edge(&mut runtime, 400.0);
    runtime.pointer_move(x - 370.0, y);
    settle(&mut runtime);
    assert_eq!(sample_widths(&runtime), [238.0, 238.0]);
    let_go(&mut runtime, [x - 370.0, y]);
    // Escape gives back the width from before the drag.
    let to = pull_edge(&mut runtime, 60.0);
    assert_eq!(sample_widths(&runtime), [298.0, 298.0]);
    edge_key(&mut runtime, Key::Escape);
    assert_eq!(sample_widths(&runtime), [238.0, 238.0]);
    let_go(&mut runtime, to);
    assert_eq!(sample_widths(&runtime), [238.0, 238.0]);
    // Pressed twice it is as wide as the list again.
    runtime.click("row-samples-edge");
    runtime.click("row-samples-edge");
    settle(&mut runtime);
    assert_eq!(sample_widths(&runtime), [256.0, 256.0]);
}

#[test]
fn the_samples_edge_steps_by_the_arrow_keys_and_starts_over_with_the_editor() {
    let mut runtime = editor();
    // A press gives it the keyboard and changes nothing.
    runtime.click("row-samples-edge");
    settle(&mut runtime);
    assert_eq!(sample_widths(&runtime), [256.0, 256.0]);
    edge_key(&mut runtime, Key::Right);
    assert_eq!(sample_widths(&runtime), [272.0, 272.0]);
    for _ in 0..10 {
        edge_key(&mut runtime, Key::Right);
    }
    assert_eq!(sample_widths(&runtime), [352.0, 352.0]);
    for _ in 0..12 {
        edge_key(&mut runtime, Key::Left);
    }
    assert_eq!(sample_widths(&runtime), [208.0, 208.0]);
    // It is not kept.
    runtime.click("row-customize");
    settle(&mut runtime);
    runtime.click("row-customize");
    settle(&mut runtime);
    assert_eq!(sample_widths(&runtime), [256.0, 256.0]);
}

#[test]
fn a_drafts_menu_throws_it_away_in_the_colour_of_danger() {
    let mut runtime = drafted();
    let (_, path) = drafts(&runtime).into_iter().next().expect("a draft");
    let at = runtime.elements().into_iter().find(|one| one.path == path);
    let [x, y, width, height] = at.expect("its row").rect;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(&mut runtime);
    let elements = runtime.elements();
    // The draft's own bar says the same words, so only what the menu holds counts.
    let words = |said: &str| {
        let found = elements
            .iter()
            .find(|one| one.path.contains("draft-menu") && one.text.as_deref() == Some(said));
        found.unwrap_or_else(|| panic!("no {said}")).text_color
    };
    assert_ne!(words("Discard draft"), words("Copy"));
}

#[test]
fn rows_say_which_of_two_accounts_of_a_provider_a_thread_is_on() {
    let mut runtime = scene("two-accounts");
    let badge = |runtime: &Runtime<App>, row: &str| {
        let at = format!("{row}/card/");
        let elements = runtime.elements();
        let mut found = elements
            .iter()
            .filter(|one| one.path.contains(&at) && one.path.ends_with("provider-badge"));
        found.next().and_then(|one| one.accessible_name.clone())
    };
    // A tab on every row of the two that share a logo, which a screen reader hears as the
    // account's name; none where the logo already says it.
    assert_eq!(badge(&runtime, "t1").as_deref(), Some("Claude"));
    assert_eq!(badge(&runtime, "t5").as_deref(), Some("Claude Work"));
    let elements = runtime.elements();
    let faded = |id: &str| elements.iter().any(|one| one.path.ends_with(id));
    assert!(
        faded("earlier:codex"),
        "what the thread was handed off from"
    );
    // A second account that goes: the badges go with it.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        let model = json!({"slug": "claude-opus-5-5", "name": "Claude Opus 5.5"});
        main.set_config(&json!({"providers": [{"instanceId": "claudeAgent",
            "driver": "claudeAgent", "enabled": true, "models": [model]}]}));
    });
    settle(&mut runtime);
    assert_eq!(badge(&runtime, "t1"), None);
}

/// Before a server has said its configuration, the rows are drawn with what was kept of it.
#[test]
fn rows_have_their_signs_before_the_server_has_spoken() {
    let mut runtime = scene("two-accounts");
    let badge = |runtime: &Runtime<App>, row: &str| {
        let at = format!("{row}/card/");
        let elements = runtime.elements();
        let mut found = elements
            .iter()
            .filter(|one| one.path.contains(&at) && one.path.ends_with("provider-badge"));
        found.next().and_then(|one| one.accessible_name.clone())
    };
    let hear = |runtime: &mut Runtime<App>, live: bool, work: &str| {
        let providers = json!([
            {"instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true},
            {"instanceId": "claude_work", "driver": "claudeAgent", "displayName": work,
                "enabled": true},
        ]);
        let config = json!({"providers": providers,
            "environment": {"platform": {"machine": "laptop"}}});
        runtime.update(|app, _| {
            let main = app.main_mut().expect("a screen");
            if live {
                main.set_config(&config);
            } else {
                main.heard(Event::KeptConfig(config));
            }
        });
        settle(runtime);
    };
    // A start: nothing was said yet.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        main.set_config(&serde_json::Value::Null);
    });
    hear(&mut runtime, false, "Kept Work");
    assert_eq!(badge(&runtime, "t1").as_deref(), Some("Claude"));
    assert_eq!(badge(&runtime, "t5").as_deref(), Some("Kept Work"));
    let main = runtime.state.main().expect("a screen");
    assert_eq!(main.drawn_config().machine(), Machine::Laptop);
    assert!(
        !main.server_config().loaded(),
        "nothing may be allowed by it"
    );
    // The server's own word holds, also where a kept one comes late.
    hear(&mut runtime, true, "New Work");
    hear(&mut runtime, false, "Kept Work");
    assert_eq!(badge(&runtime, "t5").as_deref(), Some("New Work"));
}
