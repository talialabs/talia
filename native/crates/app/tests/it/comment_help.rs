//! The list after `@` and `#` in the markdown fields of a pull request's page.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::comment_help::Field;
use talia_native::app::pull_code::Tab;
use talia_native::app::pull_edit::Part;
use talia_native::pull_review_scenes::talk_activity;
use talia_native::{
    comment_help_scenes, dictation_scenes, issues_scenes, pull_code_scenes, scenes,
};
use talia_native_client::dictation::{Ask, Failure, Heard};

use crate::pulls::{asked, press, says};
use crate::window::{main_of, toasted};
use crate::{scene, scene_timed, settle};

const OPTIONS: &str = "pullRequests.filterOptions";

thread_local! {
    static LATER: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

fn timed(name: &str) -> Runtime<App> {
    scene_timed(name, || scenes::NOW + LATER.get())
}

fn pass(runtime: &mut Runtime<App>, time: i64) {
    LATER.set(LATER.get() + time);
    // For the pointer too: what comes sooner than a double click at one place is not heard.
    crate::double_press::wait(runtime, time.min(2_000) as f64 / 1_000.0);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// Turns the panel until this control is in the window, and presses it.
fn reach(runtime: &mut Runtime<App>, key: &str) {
    let found = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    if !(100.0..750.0).contains(&found.1) {
        runtime.wheel(1100.0, 450.0, 450.0 - found.1);
        settle(runtime);
    }
    press(runtime, key);
}

/// Presses the field and types.
fn typed(runtime: &mut Runtime<App>, key: &str, words: &str) {
    reach(runtime, key);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn key(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    settle(runtime);
}

fn answered(runtime: &mut Runtime<App>, value: Value) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, OPTIONS, Ok(value));
    settle(runtime);
}

fn draft(runtime: &Runtime<App>) -> String {
    main_of(runtime).pull_draft().text.to_string()
}

fn open(runtime: &Runtime<App>, login: &str) -> bool {
    runtime
        .find(&format!("comment-suggestion:@{login}"))
        .is_some()
}

#[test]
fn an_at_lists_the_users_and_return_puts_one_in_without_sending() {
    let mut runtime = timed("pull-help");
    typed(&mut runtime, "pull-draft", "Thanks @");
    assert_eq!(
        asked(&runtime, OPTIONS),
        [json!({"kind": "authors", "projectId": "p1"})]
    );
    assert!(says(&runtime, "Searching users..."));
    answered(&mut runtime, comment_help_scenes::options());
    assert!(open(&runtime, "mira") && open(&runtime, "oskar"));

    typed(&mut runtime, "pull-draft", "mi");
    // Narrowed at once; the host is searched when the typing rests.
    assert!(open(&runtime, "mira") && !open(&runtime, "oskar"));
    assert_eq!(asked(&runtime, OPTIONS).len(), 1);
    pass(&mut runtime, 250);
    assert_eq!(
        asked(&runtime, OPTIONS).last(),
        Some(&json!({"kind": "authors", "projectId": "p1", "query": "mi"}))
    );

    key(&mut runtime, Key::Down);
    key(&mut runtime, Key::Enter);
    assert_eq!(draft(&runtime), "Thanks @milo ");
    assert!(!open(&runtime, "mira"));
    assert!(asked(&runtime, "pullRequests.comment").is_empty());
    // The keyboard stays in the field.
    typed(&mut runtime, "pull-draft", "@o");
    assert!(open(&runtime, "oskar"));
    press(&mut runtime, "comment-suggestion:@oskar");
    assert_eq!(draft(&runtime), "Thanks @milo @oskar ");
}

#[test]
fn escape_closes_the_list_and_leaves_the_comment_on_the_line() {
    let mut runtime = scene("pull-help-lines");
    typed(&mut runtime, "pull-line-comment", "see #");
    answered(&mut runtime, comment_help_scenes::options());
    assert!(says(&runtime, "A log for the keeper"));
    key(&mut runtime, Key::Escape);
    assert!(!says(&runtime, "A log for the keeper"));
    let words = |runtime: &Runtime<App>| {
        main_of(runtime)
            .pull_writing()
            .map(|one| one.text.text.to_string())
    };
    assert_eq!(words(&runtime).as_deref(), Some("see #"));
    // The next letter opens it again, and Tab chooses.
    typed(&mut runtime, "pull-line-comment", "4");
    assert!(says(&runtime, "Write the state on every change"));
    key(&mut runtime, Key::Tab);
    assert_eq!(words(&runtime).as_deref(), Some("see #41 "));
    // With no list, Escape is the field's again.
    key(&mut runtime, Key::Escape);
    assert_eq!(words(&runtime), None);
}

#[test]
fn the_description_a_reply_and_a_rewritten_comment_complete_too() {
    for field in [Field::Body, Field::Reply, Field::Rewrite] {
        let mut runtime = scene("pull-help");
        let main = runtime.state.main_mut().expect("the main screen");
        let at = match field {
            Field::Body => {
                main.edit_pull(Part::Body);
                "pull-body-field"
            }
            Field::Reply => {
                main.toggle_pull_reply("t1");
                "pull-reply"
            }
            _ => {
                main.rewrite_pull_comment("c1", "Seen again tonight.");
                "pull-comment-edit"
            }
        };
        settle(&mut runtime);
        typed(&mut runtime, at, " #1");
        answered(&mut runtime, comment_help_scenes::options());
        assert!(
            runtime.find("comment-suggestion:#12").is_some(),
            "{field:?}"
        );
        key(&mut runtime, Key::Enter);
        let main = main_of(&runtime);
        let text = main.help_edit(field).expect("the field").text.to_string();
        assert!(text.contains("#12 "), "{field:?}: {text}");
    }
}

#[test]
fn a_host_that_completes_nothing_opens_no_list() {
    let mut runtime = scene("pull-talk");
    typed(&mut runtime, "pull-draft", "@mi #1");
    assert!(asked(&runtime, OPTIONS).is_empty());
    assert!(!says(&runtime, "Searching users..."));
}

/// The page of a device that can be dictated to, with a made-up microphone.
fn speaking(name: &str) -> Runtime<App> {
    let mut runtime = scene(name);
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::able(main, dictation_scenes::microphone());
    settle(&mut runtime);
    runtime
}

fn told(runtime: &mut Runtime<App>, heard: Heard) {
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::told(main, heard);
    settle(runtime);
}

fn cancelled(runtime: &Runtime<App>) -> bool {
    let asks = dictation_scenes::asked(main_of(runtime));
    asks.iter().any(|ask| matches!(ask, Ask::Cancel { .. }))
}

#[test]
fn a_comment_is_dictated_and_sent_only_by_the_button() {
    let mut runtime = speaking("pull-help");
    reach(&mut runtime, "dictate:pull-draft");
    told(&mut runtime, Heard::Transcript("Seen.".to_owned()));
    assert_eq!(draft(&runtime), "Seen.");
    assert!(asked(&runtime, "pullRequests.comment").is_empty());

    // Pressed while it records, the button sends once the words are there, once.
    reach(&mut runtime, "dictate:pull-draft");
    reach(&mut runtime, "pull-send");
    assert!(asked(&runtime, "pullRequests.comment").is_empty());
    told(&mut runtime, Heard::Transcript("Twice.".to_owned()));
    let sent = asked(&runtime, "pullRequests.comment");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["body"], "Seen. Twice.");
}

#[test]
fn a_recording_is_dropped_with_its_field_and_by_escape() {
    let mut runtime = speaking("pull-help-lines");
    press(&mut runtime, "dictate:pull-line-comment");
    key(&mut runtime, Key::Escape);
    assert!(cancelled(&runtime));
    // The comment is still there.
    assert!(main_of(&runtime).pull_writing().is_some());
    press(&mut runtime, "dictate:pull-line-comment");
    let main = runtime.state.main_mut().expect("the main screen");
    main.choose_pull_tab(Tab::Summary);
    settle(&mut runtime);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    assert!(!main_of(&runtime).field_is_held(Field::Line));
    told(&mut runtime, Heard::Transcript("Too late.".to_owned()));
    let main = main_of(&runtime);
    assert_eq!(
        main.pull_writing().map(|one| one.text.text.to_string()),
        Some(String::new())
    );
    assert_eq!(draft(&runtime), "");
}

const COMMENT: &str = "pullRequests.comment";

/// The page of [`speaking`], with a clock that [`pass`] turns.
fn speaking_in_time(name: &str) -> Runtime<App> {
    let mut runtime = timed(name);
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::able(main, dictation_scenes::microphone());
    settle(&mut runtime);
    runtime
}

/// Records into the comment and presses Send while it records.
fn send_while_recording(runtime: &mut Runtime<App>, words: &str) {
    typed(runtime, "pull-draft", words);
    reach(runtime, "dictate:pull-draft");
    reach(runtime, "pull-send");
    assert!(asked(runtime, COMMENT).is_empty());
}

fn said(runtime: &Runtime<App>) -> String {
    toasted(runtime).map(|(title, _)| title).unwrap_or_default()
}

#[test]
fn a_waiting_send_is_not_made_of_no_words() {
    let mut runtime = speaking("pull-help");
    send_while_recording(&mut runtime, "Seen.");
    told(&mut runtime, Heard::Transcript(String::new()));
    assert!(asked(&runtime, COMMENT).is_empty());
    assert_eq!(said(&runtime), "Not sent: no speech was heard.");
    assert_eq!(draft(&runtime), "Seen.");

    let mut runtime = speaking("pull-help");
    send_while_recording(&mut runtime, "Seen.");
    told(
        &mut runtime,
        Heard::Failed(Failure {
            message: "The provider refused.".to_owned(),
            again: true,
        }),
    );
    assert!(
        said(&runtime).starts_with("Not sent: "),
        "{}",
        said(&runtime)
    );
    // Words that a retry brings are for the person to send.
    reach(&mut runtime, "dictate:pull-draft");
    told(&mut runtime, Heard::Transcript("Again.".to_owned()));
    assert_eq!(draft(&runtime), "Seen. Again.");
    assert!(asked(&runtime, COMMENT).is_empty());
}

#[test]
fn a_waiting_send_can_be_cancelled_and_does_not_wait_for_ever() {
    let mut runtime = speaking_in_time("pull-help");
    send_while_recording(&mut runtime, "Seen.");
    reach(&mut runtime, "dictate-cancel:pull-draft");
    assert!(cancelled(&runtime));
    told(&mut runtime, Heard::Transcript("Too late.".to_owned()));
    assert!(asked(&runtime, COMMENT).is_empty());
    assert_eq!(draft(&runtime), "Seen.");

    reach(&mut runtime, "dictate:pull-draft");
    reach(&mut runtime, "pull-send");
    pass(&mut runtime, 61_000);
    told(&mut runtime, Heard::Transcript("Slowly.".to_owned()));
    assert_eq!(draft(&runtime), "Seen. Slowly.");
    assert!(asked(&runtime, COMMENT).is_empty());
    assert!(
        said(&runtime).starts_with("Not sent yet"),
        "{}",
        said(&runtime)
    );
}

#[test]
fn return_with_the_command_key_sends_once_the_words_are_there() {
    let mut runtime = speaking("pull-help");
    typed(&mut runtime, "pull-draft", "Seen.");
    reach(&mut runtime, "dictate:pull-draft");
    for _ in 0..2 {
        runtime.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                cmd: true,
                ctrl: true,
                ..Mods::default()
            },
        });
        settle(&mut runtime);
    }
    assert!(asked(&runtime, COMMENT).is_empty());
    told(&mut runtime, Heard::Transcript("Twice.".to_owned()));
    let sent = asked(&runtime, COMMENT);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["body"], "Seen. Twice.");
}

#[test]
fn close_with_comment_goes_after_the_words() {
    let mut runtime = speaking_in_time("pull-help");
    reach(&mut runtime, "dictate:pull-draft");
    reach(&mut runtime, "pull-comment-close");
    assert!(says(&runtime, "Confirm close?"));
    pass(&mut runtime, 800);
    reach(&mut runtime, "pull-comment-close");
    assert!(asked(&runtime, COMMENT).is_empty());
    told(&mut runtime, Heard::Transcript("Done with it.".to_owned()));
    let sent = asked(&runtime, COMMENT);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["body"], "Done with it.");
}

#[test]
fn a_recording_ends_with_a_reply_that_is_folded_away() {
    // The thread is shut, or the folded end it stands in.
    for end in [false, true] {
        let mut runtime = speaking("pull-help");
        let main = runtime.state.main_mut().expect("the main screen");
        let page = main.pull_key().expect("a page");
        main.set_pull_talk_fold(&page, true);
        main.toggle_pull_unfolded("t2");
        main.toggle_pull_reply("t2");
        settle(&mut runtime);
        reach(&mut runtime, "dictate:pull-reply");
        let main = runtime.state.main_mut().expect("the main screen");
        assert!(main.field_is_held(Field::Reply), "{end}");
        if end {
            main.set_pull_talk_fold(&page, false);
        } else {
            main.toggle_pull_unfolded("t2");
        }
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(&mut runtime);
        assert!(cancelled(&runtime), "{end}");
    }
}

#[test]
fn words_spoken_while_a_read_takes_the_field_are_said() {
    let mut runtime = speaking("pull-help");
    reach(&mut runtime, "pull-reply:t1");
    reach(&mut runtime, "dictate:pull-reply");
    let mut resolved = talia_native::pull_review_scenes::talk_activity();
    resolved["reviewThreads"][0]["isResolved"] = true.into();
    runtime.state.main_mut().expect("main").refresh_pull();
    for (method, value) in [
        ("pullRequests.invalidate", Value::Null),
        ("pullRequests.detail", comment_help_scenes::detail()),
        ("pullRequests.activity", resolved),
    ] {
        let main = runtime.state.main_mut().expect("main");
        talia_native::issues_scenes::answer(main, method, Ok(value));
        settle(&mut runtime);
    }
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    assert!(!cancelled(&runtime));
    told(
        &mut runtime,
        Heard::Transcript("The lamp is out.".to_owned()),
    );
    let said = main_of(&runtime).notices_said();
    let (_, title, words) = said.first().expect("a notice");
    assert_eq!(
        title,
        "The field you were dictating into is gone. Your words:"
    );
    assert_eq!(words.as_deref(), Some("The lamp is out."));
    assert!(asked(&runtime, "pullRequests.replyToThread").is_empty());
}

#[test]
fn a_waiting_approval_and_a_waiting_reply_go_once_with_the_words() {
    let mut runtime = speaking("pull-help");
    reach(&mut runtime, "pull-mode:approve");
    reach(&mut runtime, "dictate:pull-draft");
    reach(&mut runtime, "pull-send");
    assert!(asked(&runtime, "pullRequests.submitReview").is_empty());
    told(&mut runtime, Heard::Transcript("Good to go.".to_owned()));
    let sent = asked(&runtime, "pullRequests.submitReview");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["verdict"], "approve");
    assert_eq!(sent[0]["body"], "Good to go.");

    let mut runtime = speaking("pull-help");
    let main = runtime.state.main_mut().expect("the main screen");
    main.toggle_pull_reply("t1");
    settle(&mut runtime);
    reach(&mut runtime, "dictate:pull-reply");
    reach(&mut runtime, "pull-reply-send");
    assert!(asked(&runtime, "pullRequests.replyToThread").is_empty());
    told(&mut runtime, Heard::Transcript("Done.".to_owned()));
    let sent = asked(&runtime, "pullRequests.replyToThread");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["body"], "Done.");
}

/// What the host answers for a list after `sigil`, and the row that is clicked.
fn offered(sigil: &str) -> (Value, &'static str) {
    let mut options = comment_help_scenes::options();
    if sigil == "!" {
        options["references"] = json!([{"reference": "!5", "kind": "change-request",
            "number": 5, "title": "Trim the wick", "state": "open"}]);
    }
    let token = match sigil {
        "@" => "@oskar",
        "!" => "!5",
        _ => "#12",
    };
    (options, token)
}

/// What is drawn of the pull request's page, each with its place.
fn of_the_page(runtime: &Runtime<App>) -> Vec<(String, [f32; 4])> {
    let all = runtime.elements().into_iter();
    all.filter_map(|one| {
        let key = one.key?;
        key.starts_with("pull-").then_some((key, one.rect))
    })
    .collect()
}

/// A place across the window that is on the page.
fn page_across(runtime: &Runtime<App>) -> f32 {
    let across = |(_, [x, _, width, _]): &(String, [f32; 4])| x + width / 2.0;
    of_the_page(runtime).iter().map(across).fold(0.0, f32::max)
}

/// A field that opens the list, as a test comes to it.
#[derive(Clone, Copy, Debug)]
enum At {
    Comment,
    /// The same field as the summary of a review.
    Summary,
    Reply,
    Rewrite,
    Gone,
    Body,
    Line,
    /// On the last line of a file, with the next file's row under the field.
    LastLine,
    Guide,
}

/// The fields of the Summary tab.
const TALK: [At; 6] = [
    At::Comment,
    At::Summary,
    At::Reply,
    At::Rewrite,
    At::Gone,
    At::Body,
];

/// A pull request's page with that field empty of the list and in the window: the field, the key
/// it has and the scene. `right` shows the page in the right one of two panes.
fn at(field: At, right: bool) -> (Runtime<App>, Field, String) {
    let scene_name = match (field, right) {
        (At::Line | At::LastLine, false) => "pull-help-lines",
        (At::Line | At::LastLine, true) => "pull-help-right-lines",
        (At::Guide, false) => "pull-help-guide",
        (At::Guide, true) => "pull-help-right-guide",
        (_, false) => "pull-help",
        (_, true) => "pull-help-right",
    };
    let mut runtime = timed(scene_name);
    let main = runtime.state.main_mut().expect("the main screen");
    let pane = comment_help_scenes::page_pane(main).expect("the page's pane");
    let (of, key) = main
        .in_pane(pane, |main| match field {
            At::Comment => (Field::Draft, "pull-draft"),
            At::Summary => {
                main.set_pull_mode("approve");
                (Field::Draft, "pull-draft")
            }
            At::Reply => {
                main.toggle_pull_reply("t1");
                (Field::Reply, "pull-reply")
            }
            At::Rewrite => {
                main.rewrite_pull_comment("c1", "Seen again tonight.");
                (Field::Rewrite, "pull-comment-edit")
            }
            At::Gone => (Field::Gone, "pull-comment-gone-field"),
            At::Body => {
                main.edit_pull(Part::Body);
                (Field::Body, "pull-body-field")
            }
            At::Line => (Field::Line, "pull-line-comment"),
            At::LastLine => {
                main.cancel_pull_comment();
                // The new file's sixth line is the last of `src/lamp.ts`.
                pull_code_scenes::comment_on(main, 6, 6, "");
                (Field::Line, "pull-line-comment")
            }
            // The number of the first draft.
            At::Guide => (Field::Guide(1), "pull-guide-line:"),
        })
        .expect("the pane");
    settle(&mut runtime);
    if matches!(field, At::Gone) {
        delete_while_rewritten(&mut runtime);
    }
    let key = if matches!(field, At::Guide) {
        // Lines are chosen on the diff, which opens the field under them.
        let long = { runtime.elements().into_iter() }
            .filter_map(|one| one.accessible_name)
            .find(|name| name.starts_with("added line 4: "))
            .expect("the line");
        crate::pull_guide::choose(&mut runtime, &long);
        { runtime.elements().into_iter() }
            .filter_map(|one| one.key)
            .filter(|one| one.starts_with(key) && !one.contains(":pane:"))
            .min_by_key(String::len)
            .expect("the field under the lines")
    } else {
        key.to_owned()
    };
    // Down the page until the field is there. In two panes the page is the rightmost thing.
    let across = page_across(&runtime);
    for _ in 0..40 {
        let found = runtime.find(&key);
        match found {
            Some((_, y)) if (100.0..700.0).contains(&y) => break,
            Some((_, y)) => runtime.wheel(across, 450.0, 450.0 - y),
            None => runtime.wheel(across, 450.0, -300.0),
        }
        settle(&mut runtime);
    }
    assert!(
        runtime.find(&key).is_some(),
        "{field:?} {scene_name}: no {key} at {across}: {:?}",
        of_the_page(&runtime)
    );
    (runtime, of, key)
}

/// The first comment rewritten, and gone from the host when the save looks for it.
fn delete_while_rewritten(runtime: &mut Runtime<App>) {
    reach(runtime, "pull-edit:c1");
    typed(runtime, "pull-comment-edit", " Mine.");
    reach(runtime, "pull-comment-save");
    let mut without = talk_activity();
    let comments = without["comments"].as_array_mut().expect("comments");
    comments.remove(0);
    for (method, value) in [
        ("pullRequests.invalidate", Value::Null),
        ("pullRequests.activity", without.clone()),
        ("pullRequests.invalidate", Value::Null),
        ("pullRequests.detail", comment_help_scenes::detail()),
        ("pullRequests.activity", without),
    ] {
        crate::pulls::heard(runtime, method, value);
    }
}

fn rect_of(runtime: &Runtime<App>, key: &str) -> Option<[f32; 4]> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .map(|one| one.rect)
}

/// The rows of the open list, the top one first.
fn rows(runtime: &Runtime<App>) -> Vec<(String, [f32; 4])> {
    let all = runtime.elements().into_iter();
    let mut rows: Vec<_> = all
        .filter_map(|one| {
            let key = one.key?;
            let row = key.starts_with("comment-suggestion:") && !key.contains('/');
            row.then_some((key, one.rect))
        })
        .collect();
    rows.sort_by(|a, b| a.1[1].total_cmp(&b.1[1]));
    rows
}

fn written(runtime: &Runtime<App>, field: Field) -> (String, (usize, usize)) {
    let main = main_of(runtime);
    let pane = comment_help_scenes::page_pane(main).expect("the page's pane");
    let edit = main.with_pane(pane, |main| {
        let edit = main.help_edit(field).expect("the field");
        (edit.text.to_string(), edit.range())
    });
    edit.expect("the pane")
}

/// Types the sign at the end of the field's line, with a space behind it: in a wrapped text
/// `End` is the end of the line in sight, and the caret may stand within the text.
fn typed_sign(runtime: &mut Runtime<App>, key: &str, sigil: &str) {
    reach(runtime, key);
    runtime.key(KeyEvent::from(Key::End));
    for letter in [" ", sigil, " "] {
        runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    }
    runtime.key(KeyEvent::from(Key::Left));
    settle(runtime);
}

/// The sign typed and the host's answer to it.
fn listed(runtime: &mut Runtime<App>, key: &str, sigil: &str, options: Value) {
    typed_sign(runtime, key, sigil);
    answered(runtime, options);
}

/// Where across a row it is pressed: its left end, its middle and its right end.
const ACROSS: [f32; 3] = [0.0, 0.5, 1.0];

/// Presses the first row of the open list at its place: the word is in the field, the keyboard
/// stays and nothing else happened.
fn first_row_is_pressed(runtime: &mut Runtime<App>, field: Field, across: f32, context: &str) {
    let (row, [x, y, width, height]) = rows(runtime)
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("{context}: no list"));
    let token = row.trim_start_matches("comment-suggestion:").to_owned();
    let (before, (caret, _)) = written(runtime, field);
    let asked = crate::window::actions(runtime).len();
    // A few points inside its box.
    let place = (x + 3.0 + (width - 6.0) * across, y + height / 2.0);
    let context = format!("{context} at {place:?}");
    press_at(runtime, place.0, place.1);
    let (head, tail) = (&before[..caret - 1], &before[caret..]);
    let gap = if tail.starts_with(' ') { "" } else { " " };
    let put = format!("{head}{token}{gap}{tail}");
    let end = head.len() + token.len() + 1;
    assert_eq!(
        written(runtime, field),
        (put.clone(), (end, end)),
        "{context}"
    );
    assert!(rows(runtime).is_empty(), "{context}: the list stays");
    assert_eq!(
        crate::window::actions(runtime).len(),
        asked,
        "{context}: sent"
    );
    // The keyboard is still the field's, with the caret behind the word.
    runtime.key(KeyEvent::from(Key::Text("x".to_owned())));
    settle(runtime);
    let typed = format!("{}x{}", &put[..end], &put[end..]);
    assert_eq!(written(runtime, field).0, typed, "{context}: typing");
}

fn a_click_puts_it_in(field: At, right: bool, sigil: &str, across: f32) {
    let (mut runtime, of, key) = at(field, right);
    let (options, token) = offered(sigil);
    listed(&mut runtime, &key, sigil, options);
    let context = format!("{field:?} right={right} {sigil} {across}");
    let first = rows(&runtime).first().map(|(key, _)| key.clone());
    let wanted = if sigil == "@" { "@mira" } else { token };
    assert_eq!(
        first,
        Some(format!("comment-suggestion:{wanted}")),
        "{context}"
    );
    first_row_is_pressed(&mut runtime, of, across, &context);
}

/// Every sign in the middle of the row, and `@` at both ends too.
fn presses() -> impl Iterator<Item = (&'static str, f32)> {
    let ends = [("@", ACROSS[0]), ("@", ACROSS[2])];
    let middle = ["@", "#", "!"].map(|sigil| (sigil, ACROSS[1]));
    middle.into_iter().chain(ends)
}

#[test]
fn a_click_on_a_row_puts_the_word_into_the_comment_and_the_reply() {
    for right in [false, true] {
        for field in TALK {
            for (sigil, across) in presses() {
                a_click_puts_it_in(field, right, sigil, across);
            }
        }
    }
}

#[test]
fn a_click_on_a_row_puts_the_word_into_a_comment_on_a_line() {
    for right in [false, true] {
        for field in [At::Line, At::LastLine, At::Guide] {
            for (sigil, across) in presses() {
                a_click_puts_it_in(field, right, sigil, across);
            }
        }
    }
}

/// As many users as a list takes.
fn many() -> Value {
    let mut options = comment_help_scenes::options();
    let authors: Vec<_> = (0..20)
        .map(|n| json!({"login": format!("keeper{n:02}"), "name": null, "avatarUrl": null}))
        .collect();
    options["authors"] = authors.into();
    options
}

#[test]
fn near_the_bottom_of_the_window_the_whole_list_is_in_it_and_takes_the_press() {
    const WINDOW: [f32; 2] = [1360.0, 900.0];
    for (field, right) in [At::Reply, At::Rewrite, At::Line]
        .into_iter()
        .flat_map(|field| [false, true].map(|right| (field, right)))
    {
        let context = format!("{field:?} right={right}");
        let (mut runtime, of, key) = at(field, right);
        listed(&mut runtime, &key, "@", many());
        // The field to the bottom edge of what shows it: the window, or the right pane, which ends
        // above the window. A lower window where the page turns no further.
        let across = page_across(&runtime);
        let mut height = WINDOW[1];
        let edge = |runtime: &Runtime<App>, height: f32| {
            rect_of(runtime, "pull-tabbed").map_or(height, |[_, y, _, h]| y + h)
        };
        // Again where the header got whole at the top of the page and moved it down.
        for _ in 0..3 {
            let [_, y, _, tall] = rect_of(&runtime, &key).expect("the field");
            let floor = edge(&runtime, height);
            runtime.wheel(across, floor / 2.0, floor - 8.0 - (y + tall));
            settle(&mut runtime);
        }
        // What lies under the panel differs from tab to tab, so a second turn may be needed.
        for _ in 0..2 {
            let [_, y, _, tall] = rect_of(&runtime, &key).expect("the field");
            let below = edge(&runtime, height) - (y + tall);
            if below > 60.0 {
                height -= below - 40.0;
                runtime.set_viewport((WINDOW[0], height), 1.0);
                settle(&mut runtime);
            }
        }
        let [_, y, _, tall] = rect_of(&runtime, &key).expect("the field");
        let below = edge(&runtime, height) - (y + tall);
        assert!(
            (0.0..=60.0).contains(&below),
            "{context}: {below} below the field, at {y}"
        );

        let [x, top, width, long] = rect_of(&runtime, "comment-suggestions")
            .unwrap_or_else(|| panic!("{context}: no list"));
        assert!(
            x >= 0.0 && top >= 0.0 && x + width <= WINDOW[0] && top + long <= height,
            "{context}: the list at {x},{top} {width}x{long} in {height}"
        );
        assert!(top < y, "{context}: above, {top} over {y}");
        let rows = rows(&runtime);
        assert!(rows.len() > 4, "{context}: {}", rows.len());
        for (row, [_, at, _, high]) in rows {
            assert!(
                at >= top && at + high <= top + long,
                "{context}: {row} at {at} outside {top}+{long}"
            );
        }
        first_row_is_pressed(&mut runtime, of, ACROSS[1], &context);
    }
}

/// The pointer pressed and released at a place.
fn press_at(runtime: &mut Runtime<App>, x: f32, y: f32) {
    runtime.pointer_move(x, y);
    runtime.frame(crate::FRAME);
    runtime.pointer_down(x, y);
    runtime.frame(crate::FRAME);
    settle(runtime);
    runtime.pointer_up(x, y);
    settle(runtime);
}

/// What the presses on a row at [`At::LastLine`] would reach if the list let them through: the way to
/// the lines below, or the next file's row.
#[test]
fn the_list_at_the_last_line_of_a_file_lies_over_a_button_of_the_diff() {
    for right in [false, true] {
        let (mut runtime, _, key) = at(At::LastLine, right);
        listed(&mut runtime, &key, "@", offered("@").0);
        let [_, y, _, tall] = rect_of(&runtime, &key).expect("the field");
        let [left, top, wide, long] = rect_of(&runtime, "comment-suggestions").expect("the list");
        let under = runtime.elements().into_iter().any(|one| {
            let [x, at, width, _] = one.rect;
            let named = one.accessible_name.as_deref();
            let below = |name: &str| {
                name.contains("src/lamp.test.ts")
                    || name.contains("more lines below")
                    || name.contains("unchanged context")
            };
            one.role == "button"
                && named.is_some_and(below)
                && at > y + tall
                && at < top + long
                && x < left + wide
                && x + width > left
        });
        assert!(under, "right={right}: no button of the diff under the list");
    }
}

#[test]
fn a_press_on_an_empty_list_or_its_border_does_nothing_underneath() {
    let cases = [
        (At::Comment, "pull-send"),
        (At::Reply, "pull-reply-send"),
        (At::Rewrite, "pull-comment-save"),
        (At::Gone, "pull-comment-discard"),
        (At::Body, "pull-body-save"),
        (At::Line, "pull-line-add"),
        (At::LastLine, "pull-line-cancel"),
        (At::Guide, "pull-guide-add"),
    ];
    for (field, button) in cases {
        let mut nobody = comment_help_scenes::options();
        nobody["authors"] = json!([]);
        for (said, answer) in [
            ("Searching users...", None),
            ("No matching users", Some(nobody)),
        ] {
            let context = format!("{field:?} {said:?}");
            let (mut runtime, of, key) = at(field, false);
            // Words that are nobody's, and the typing rested, so the host is being asked.
            typed_sign(&mut runtime, &key, "@zz");
            pass(&mut runtime, 1_000);
            if let Some(answer) = answer {
                answered(&mut runtime, answer);
            }
            assert!(says(&runtime, said), "{context}");
            let [x, y, width, height] = rect_of(&runtime, "comment-suggestions")
                .unwrap_or_else(|| panic!("{context}: no list"));
            let mut places = vec![
                (x + width / 2.0, y + height / 2.0),
                (x + 0.5, y + height / 2.0),
                (x + width - 0.5, y + height / 2.0),
                (x + width / 2.0, y + 0.5),
                (x + width / 2.0, y + height - 0.5),
            ];
            // Where the list lies over the button that would send or drop the words.
            if let Some([bx, by, bw, bh]) = rect_of(&runtime, button) {
                let (left, right) = (bx.max(x), (bx + bw).min(x + width));
                let (over, under) = (by.max(y), (by + bh).min(y + height));
                if left < right && over < under {
                    places.push(((left + right) / 2.0, (over + under) / 2.0));
                }
            }
            if matches!(field, At::Reply) {
                assert_eq!(
                    places.len(),
                    6,
                    "{context}: \"Send reply\" is not under the list"
                );
            }
            let before = (
                written(&runtime, of),
                crate::window::actions(&runtime).len(),
            );
            for (x, y) in places {
                press_at(&mut runtime, x, y);
                let now = (
                    written(&runtime, of),
                    crate::window::actions(&runtime).len(),
                );
                assert_eq!(now, before, "{context}: a press at {x},{y}");
                assert!(says(&runtime, said), "{context}: gone after {x},{y}");
                assert!(
                    rect_of(&runtime, button).is_some(),
                    "{context}: {button} went"
                );
            }
            // The keyboard is still the field's.
            runtime.key(KeyEvent::from(Key::Text("m".to_owned())));
            settle(&mut runtime);
            assert!(
                written(&runtime, of).0.contains("@zzm"),
                "{context}: typing"
            );
        }
    }
}

#[test]
fn the_list_is_drawn_only_while_its_field_is() {
    // Low enough that the reply is out of sight at the top of the page.
    let mut runtime = crate::scene_in("pull-help", (1360.0, 760.0), || scenes::NOW);
    let main = runtime.state.main_mut().expect("the main screen");
    main.toggle_pull_reply("t1");
    settle(&mut runtime);
    typed(&mut runtime, "pull-reply", "See @");
    answered(&mut runtime, comment_help_scenes::options());
    assert!(open(&runtime, "oskar"));

    // Scrolled out of sight and back.
    let from = runtime.find("pull-reply").expect("the reply").1;
    runtime.wheel(1100.0, 150.0, 3000.0);
    settle(&mut runtime);
    let away = runtime.find("pull-reply").map(|at| at.1);
    assert!(!open(&runtime, "oskar"), "over other content, {away:?}");
    let back = away.map_or(-3000.0, |away| from - away);
    runtime.wheel(1100.0, 150.0, back);
    settle(&mut runtime);
    assert!(open(&runtime, "oskar"), "back in sight");

    let main = runtime.state.main_mut().expect("the main screen");
    main.toggle_pull_reply("t1");
    settle(&mut runtime);
    assert!(runtime.find("pull-reply").is_none());
    assert!(!open(&runtime, "oskar"), "the reply is closed");
}

#[test]
fn words_spoken_while_the_detail_takes_the_composer_are_said() {
    let mut runtime = speaking("pull-help");
    reach(&mut runtime, "dictate:pull-draft");
    let mut shut = comment_help_scenes::detail();
    shut["viewerPermissions"]["comment"] = false.into();
    shut["viewerPermissions"]["verdicts"] = serde_json::json!([]);
    runtime.state.main_mut().expect("main").refresh_pull();
    for (method, value) in [
        ("pullRequests.invalidate", Value::Null),
        ("pullRequests.detail", shut),
    ] {
        let main = runtime.state.main_mut().expect("main");
        talia_native::issues_scenes::answer(main, method, Ok(value));
        settle(&mut runtime);
    }
    assert!(runtime.find("pull-draft").is_none());
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    assert!(!cancelled(&runtime));
    told(
        &mut runtime,
        Heard::Transcript("The lamp is out.".to_owned()),
    );
    let said = main_of(&runtime).notices_said();
    assert!(said.iter().any(|(_, title, words)| {
        title == "The field you were dictating into is gone. Your words:"
            && words.as_deref() == Some("The lamp is out.")
    }));
}
