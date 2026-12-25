//! Comments on lines of the diff, from "+" beside a line to the message that takes them.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::right::Surface;
use talia_native::app::settings::Page;
use talia_native::app::{App, Main};
use talia_native::{dictation_scenes, diff_scenes};
use talia_native_client::dictation::{Ask, Chosen, Heard, Offer};
use talia_native_client::send::Outgoing;
use talia_native_client::thread::Kind;
use talia_native_client::{Action, Event};

use crate::environments_page::lost_on_removal;
use crate::window::{actions, main_of};
use crate::{beside, enter, scene, settle};

const LINE: &str = "const LIMIT: u32 = 900;";

pub(crate) fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    let found = |one: &&rune::ElementInfo| {
        one.label.as_deref() == Some(words) || one.text.as_deref() == Some(words)
    };
    elements
        .iter()
        .filter(|one| !one.exiting)
        .any(|one| found(&one))
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn command_enter() -> KeyEvent {
    let mac = cfg!(target_os = "macos");
    let mut event = KeyEvent::from(Key::Enter);
    event.mods = Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        ..Mods::default()
    };
    event
}

/// "+" beside the line that ends with `words`.
pub(crate) fn plus(runtime: &mut Runtime<App>, words: &str) {
    let row = { runtime.elements().into_iter() }
        .find(|one| one.label.as_deref().is_some_and(|l| l.ends_with(words)))
        .unwrap_or_else(|| panic!("{words}"))
        .path;
    let (x, y) = runtime.find(&format!("{row}/gutter/nn")).expect("a number");
    runtime.pointer_move(x, y);
    settle(runtime);
    let button = { runtime.elements().into_iter() }
        .find(|one| {
            one.label.as_deref() == Some("Comment on this line") && one.path.starts_with(&row)
        })
        .expect("the button")
        .path;
    click(runtime, &button);
}

/// A comment on [`LINE`] that says `words`.
pub(crate) fn comment(runtime: &mut Runtime<App>, words: &str) {
    plus(runtime, LINE);
    enter_field(runtime, words);
    runtime.key(command_enter());
    settle(runtime);
}

fn enter_field(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn draft(runtime: &Runtime<App>) -> String {
    beside::talk(runtime, Main::draft_words)
}

/// What the field shows of it.
fn shown_draft(runtime: &Runtime<App>) -> String {
    beside::talk(runtime, |main| main.draft.text.to_string())
}

fn sent(runtime: &Runtime<App>) -> &Outgoing {
    let found = actions(runtime).iter().rev().find_map(|one| match one {
        Action::Send { message, .. } => Some(message),
        _ => None,
    });
    found.expect("a message")
}

const LINK: &str = "[signal.rs L2](t3-context://v1/review-comment/review-comment_comment-1)";

#[test]
fn a_comment_on_a_line_is_shown_under_it_and_goes_with_the_message() {
    let mut runtime = scene("diff");
    plus(&mut runtime, LINE);
    assert!(says(&runtime, "Comment on lines +2"));
    // Nothing to say yet.
    runtime.key(command_enter());
    settle(&mut runtime);
    assert_eq!(draft(&runtime), "");

    enter_field(&mut runtime, "Why 900?");
    runtime.key(command_enter());
    settle(&mut runtime);
    assert_eq!(draft(&runtime), format!("{LINK} "));
    assert!(!says(&runtime, "Comment on lines +2"));
    assert!(says(&runtime, "Why 900?"));
    // The field shows the chip, not the link.
    assert_eq!(shown_draft(&runtime), "signal.rs L2 ");

    let card = "comment-delete:review-comment_comment-1";
    assert!(runtime.find(card).is_some());
    click(&mut runtime, "message");
    enter(&mut runtime, "please");
    settle(&mut runtime);
    let message = sent(&runtime);
    assert_eq!(message.text, format!("{LINK} please"));
    let records = &message.context.as_ref().expect("context")["records"];
    assert_eq!(records.as_array().map(Vec::len), Some(1));
    let record = &records[0];
    for (field, value) in [
        ("contextId", json!("review-comment_comment-1")),
        ("kind", json!("review-comment")),
        ("filePath", json!("src/signal.rs")),
        ("sectionId", json!("branch")),
        ("sectionTitle", json!("Branch changes")),
        ("rangeLabel", json!("+2")),
        ("diff", json!(format!("@@ -0,0 +2,1 @@\n+{LINE}"))),
        ("text", json!("Why 900?")),
    ] {
        assert_eq!(record[field], value, "{field}");
    }
    // The chip has gone with the words, and the card with it. The comment stands in the sent
    // message.
    assert!(runtime.find(card).is_none());
    assert!(says(&runtime, "Why 900?"));
}

/// A page stands in the place of the conversation, whose changes stay beside it.
#[test]
fn a_comment_beside_a_page_goes_to_the_thread_of_the_changes() {
    let mut runtime = scene("diff");
    let thread = beside::talk(&runtime, |main| main.thread_id().map(str::to_owned));
    let thread = thread.expect("a thread");
    click(&mut runtime, "message");
    click(&mut runtime, "open-issues");
    comment(&mut runtime, "Why 900?");
    runtime.update(|app, _| app.main_mut().expect("main").open_thread("t2"));
    settle(&mut runtime);
    assert_eq!(draft(&runtime), "");
    runtime.update(|app, _| app.main_mut().expect("main").open_thread(&thread));
    settle(&mut runtime);
    assert_eq!(draft(&runtime), format!("{LINK} "));
}

#[test]
fn the_bin_takes_a_comment_out_and_nothing_covers_the_lines() {
    let mut runtime = scene("diff");
    comment(&mut runtime, "one");
    assert!(!says(&runtime, "Keep reviewing"));
    click(&mut runtime, "comment-delete:review-comment_comment-1");
    assert_eq!(draft(&runtime), "");
    assert!(!says(&runtime, "one"));
}

fn told(runtime: &mut Runtime<App>, words: &str) {
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::told(main, Heard::Transcript(words.to_owned()));
    settle(runtime);
}

fn written(runtime: &Runtime<App>) -> Option<String> {
    let writing = main_of(runtime).writing_line_comment();
    writing.map(|one| one.text.text.to_string())
}

#[test]
fn a_comment_is_spoken_and_done_waits_for_the_words() {
    let mut runtime = scene("diff");
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::able(main, dictation_scenes::microphone());
    settle(&mut runtime);
    plus(&mut runtime, LINE);
    click(&mut runtime, "dictate:diff-comment");
    // Escape drops what is being said, and not the comment.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(written(&runtime).as_deref(), Some(""));
    told(&mut runtime, "Too late.");
    assert_eq!(written(&runtime).as_deref(), Some(""));

    click(&mut runtime, "dictate:diff-comment");
    click(&mut runtime, "comment-done");
    assert_eq!(draft(&runtime), "");
    told(&mut runtime, "Why 900?");
    assert_eq!(written(&runtime), None);
    assert!(says(&runtime, "Why 900?"));
    assert!(draft(&runtime).contains("](t3-context://v1/review-comment/"));
}

/// The server has no speech model: the microphone leads to where one is downloaded, and what is
/// written waits in the box.
#[test]
fn without_a_model_the_microphone_of_a_comment_leads_to_the_settings() {
    let mut runtime = scene("diff");
    let main = runtime.state.main_mut().expect("the main screen");
    let microphone = dictation_scenes::microphone();
    main.dictation
        .set_up(Some(microphone), true, Chosen::Nothing);
    main.set_config(&dictation_scenes::config());
    let number = { dictation_scenes::asked(main).iter().rev() }
        .find_map(|ask| match ask {
            Ask::Offer { number, .. } => Some(*number),
            _ => None,
        })
        .expect("asked");
    let offer = Offer {
        no_model: true,
        ..Offer::default()
    };
    let heard = Heard::Offer(Ok(offer));
    main.heard(Event::Voice { number, heard });
    settle(&mut runtime);
    plus(&mut runtime, LINE);
    enter_field(&mut runtime, "Why");
    assert!(says(&runtime, "Set up voice input"));
    click(&mut runtime, "dictate:diff-comment");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Voice));
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_settings();
    settle(&mut runtime);
    assert_eq!(written(&runtime).as_deref(), Some("Why"));
    assert!(runtime.find("dictate:diff-comment").is_some());
}

/// The box leaves the screen: the microphone closes, and the words wait in the comment.
#[test]
fn a_comment_that_leaves_the_screen_keeps_what_was_said() {
    let mut runtime = scene("diff");
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::able(main, dictation_scenes::microphone());
    settle(&mut runtime);
    plus(&mut runtime, LINE);
    click(&mut runtime, "dictate:diff-comment");
    click(&mut runtime, "diff-all");
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    let asks = dictation_scenes::asked(main_of(&runtime));
    assert!(asks.iter().any(|ask| matches!(ask, Ask::Finish { .. })));
    told(&mut runtime, "Why 900?");
    assert_eq!(written(&runtime).as_deref(), Some("Why 900?"));
    assert!(says(&runtime, "Your words are in the comment"));
}

#[test]
fn cancel_and_escape_leave_nothing_and_a_quote_needs_no_words() {
    let mut runtime = scene("diff");
    plus(&mut runtime, LINE);
    click(&mut runtime, "comment-cancel");
    assert!(!says(&runtime, "Comment on lines +2"));
    plus(&mut runtime, LINE);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!says(&runtime, "Comment on lines +2"));
    assert_eq!(draft(&runtime), "");

    plus(&mut runtime, LINE);
    click(&mut runtime, "comment-quote");
    assert_eq!(draft(&runtime), format!("{LINK} "));
    // The lines are only quoted: nothing is shown under them.
    let card = "diff-comment:review-comment_comment-1";
    assert!(runtime.find(card).is_none());
}

#[test]
fn a_second_comment_does_not_throw_a_half_written_one_away() {
    let mut runtime = scene("diff");
    plus(&mut runtime, LINE);
    enter_field(&mut runtime, "half");
    // One on a file, while that of the diff waits.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File("src/lamp.rs".into()));
        let read = json!({"relativePath": "src/lamp.rs", "truncated": false,
            "contents": "one\ntwo\n"});
        diff_scenes::answer(main, "projects.readFile", read);
        main.start_file_comment("src/lamp.rs", 1, 1);
    });
    settle(&mut runtime);
    click(&mut runtime, "diff-comment");
    enter_field(&mut runtime, "of the file");
    runtime.update(|app, _| {
        // There is one here already.
        let main = app.main_mut().expect("the main screen");
        main.start_file_comment("src/lamp.rs", 2, 2);
    });
    settle(&mut runtime);
    let written = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        let writing = main.writing_line_comment().expect("one being written");
        (
            writing.range_label().to_owned(),
            writing.text.text.to_string(),
        )
    };
    assert_eq!(written(&mut runtime).1, "of the file");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::Diff);
    });
    settle(&mut runtime);
    assert_eq!(written(&mut runtime), ("+2".to_owned(), "half".to_owned()));
    assert!(says(&runtime, "Comment on lines +2"));
}

#[test]
fn comments_stay_with_their_thread_and_follow_their_lines() {
    let mut runtime = scene("diff");
    comment(&mut runtime, "Why 900?");
    let draft_before = draft(&runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_thread("t2");
    });
    settle(&mut runtime);
    assert_eq!(draft(&runtime), "");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_thread("t1");
    });
    settle(&mut runtime);
    assert_eq!(draft(&runtime), draft_before);
    assert_eq!(shown_draft(&runtime), "signal.rs L2 ");
}

#[test]
fn a_chip_that_is_typed_away_takes_its_card() {
    let mut runtime = scene("diff");
    comment(&mut runtime, "Why 900?");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let talk = main.talk_pane();
        main.in_pane(talk, |main| main.draft.replace_text(""));
    });
    settle(&mut runtime);
    assert!(!says(&runtime, "Why 900?"));
}

/// A press on the chip that the message field begins with.
fn press_first_chip(runtime: &mut Runtime<App>) {
    let field = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("message"))
        .expect("the field")
        .rect;
    let [x, y] = [field[0] + 30.0, field[1] + field[3] / 2.0];
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

#[test]
fn a_press_on_a_comments_chip_shows_the_comment_and_its_lines() {
    let mut runtime = scene("diff");
    comment(&mut runtime, "Why 900?");
    assert!(runtime.find("comment-peek").is_none());
    press_first_chip(&mut runtime);
    assert!(runtime.find("comment-peek").is_some());
    for words in ["src/signal.rs", "+2\nBranch changes", LINE, "Quoted lines"] {
        assert!(says(&runtime, words), "{words}");
    }
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("comment-peek").is_none());
    assert_eq!(draft(&runtime), format!("{LINK} "));
    // Another thread does not show it.
    press_first_chip(&mut runtime);
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_thread("t2");
    });
    settle(&mut runtime);
    assert!(runtime.find("comment-peek").is_none());
}

#[test]
fn a_sent_message_names_its_comments_and_shows_them() {
    let mut runtime = scene("long");
    let context = json!({"version": 1, "records": [{
        "version": 1, "contextId": "review-comment_c1", "kind": "review-comment",
        "label": "signal.rs L2", "filePath": "src/signal.rs", "text": "Why 900?",
        "rangeLabel": "+2", "sectionTitle": "Branch changes", "fenceLanguage": "diff",
        "diff": format!("@@ -0,0 +2,1 @@\n+{LINE}"),
    }, {"kind": "terminal", "contextId": "t_1", "label": "Terminal"}]});
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let thread = view.thread.as_mut().expect("a thread");
        let thread = std::sync::Arc::make_mut(thread);
        let mut items = thread.items.to_vec();
        let last = { items.iter_mut() }
            .rev()
            .find(|item| matches!(item.kind, Kind::User { .. }))
            .expect("a message");
        if let Kind::User {
            text,
            context: stored,
            ..
        } = &mut std::sync::Arc::make_mut(last).kind
        {
            *text = "See [signal.rs L2](t3-context://v1/review-comment/review-comment_c1) and \
                     [Terminal](t3-context://v1/terminal/t_1)."
                .to_owned();
            *stored = context.clone();
        }
        thread.items = items.into();
        main.show_at_once(view);
    });
    settle(&mut runtime);
    // The words are Markdown: a chip has the Markdown's own marks and spaces around its name.
    let plain = |words: &str| {
        let marks = ['\u{202f}', '\u{2066}', '\u{2068}', '\u{2069}'];
        words.replace(marks, "")
    };
    let mut elements = runtime.elements().into_iter();
    assert!(elements.any(|one| {
        one.text
            .is_some_and(|words| plain(&words) == "See signal.rs L2 and Terminal.")
    }));
    assert!(says(&runtime, "Comment on signal.rs L2"));
    assert!(says(&runtime, "Why 900?"));
    assert!(says(&runtime, "src/signal.rs"));
    assert!(says(&runtime, LINE), "the quoted line");
}

#[test]
fn a_patch_that_is_read_again_moves_the_card_with_its_lines() {
    let mut runtime = scene("diff");
    comment(&mut runtime, "Why 900?");
    let moved = format!(
        "diff --git a/src/signal.rs b/src/signal.rs\nnew file mode 100644\n--- /dev/null\n\
         +++ b/src/signal.rs\n@@ -0,0 +1,3 @@\n+// one\n+// two\n+{LINE}\n"
    );
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.toggle_file(2);
        main.toggle_file(2);
        main.refresh_diff();
        diff_scenes::answer(main, "review.getDiffPreview", diff_scenes::listed());
    });
    settle(&mut runtime);
    for _ in 0..2 {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let asked = diff_scenes::asked(main, "review.getDiffPreview").expect("a patch");
            if asked.1["file"]["path"] == "src/signal.rs" {
                let answer = json!({"sources": [{"kind": "branch-range", "diff": moved}]});
                diff_scenes::answer(main, "review.getDiffPreview", answer);
            } else {
                diff_scenes::answer(
                    main,
                    "review.getDiffPreview",
                    json!({"sources": [{"kind": "branch-range", "diff": ""}]}),
                );
            }
        });
        settle(&mut runtime);
    }
    assert!(says(&runtime, "Why 900?"));
    let context = |runtime: &Runtime<App>| -> Value {
        sent(runtime).context.clone().expect("context")["records"][0].clone()
    };
    click(&mut runtime, "message");
    enter(&mut runtime, "Look");
    settle(&mut runtime);
    assert_eq!(context(&runtime)["rangeLabel"], "+3");
}

/// What is in a box that is still open is nowhere but in the box, so it stays while another thread
/// is looked at.
#[test]
fn an_open_comment_box_keeps_its_words_over_another_thread() {
    let mut runtime = scene("diff");
    plus(&mut runtime, LINE);
    enter_field(&mut runtime, "half a thought");
    for thread in ["t2", "t1"] {
        runtime.update(|app, _| app.main_mut().expect("main").open_thread(thread));
        settle(&mut runtime);
    }
    assert!(says(&runtime, "Comment on lines +2"), "the box is gone");
    assert!(says(&runtime, "half a thought"), "its words are gone");
}

#[test]
fn a_quit_asks_before_it_takes_the_words_of_an_open_comment_box() {
    let mut runtime = scene("diff");
    plus(&mut runtime, LINE);
    enter_field(&mut runtime, "half a thought");
    // Whatever is shown when the app is left.
    runtime.update(|app, _| app.main_mut().expect("main").open_thread("t2"));
    settle(&mut runtime);
    let asked = runtime.request_quit(rune::QuitReason::User);
    settle(&mut runtime);
    assert_eq!(asked, rune::QuitResponse::Defer);
    let named = runtime.state.parting_drafts().join("\n");
    assert!(named.contains("src/signal.rs +2"), "{named}");
    click(&mut runtime, "parting-no");
    assert!(runtime.state.parting().is_none());
}

/// An empty box has nothing to lose.
#[test]
fn an_empty_comment_box_holds_no_quit_up() {
    let mut runtime = scene("diff");
    plus(&mut runtime, LINE);
    assert_eq!(
        runtime.request_quit(rune::QuitReason::User),
        rune::QuitResponse::Quit
    );
}

/// The layer behind the card closes it; a press on the card's own padding is not on that layer.
#[test]
fn a_press_on_an_empty_place_of_a_comments_card_keeps_it_open() {
    let mut runtime = scene("diff");
    comment(&mut runtime, "Why 900?");
    press_first_chip(&mut runtime);
    let card = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("comment-peek"))
        .expect("the card")
        .rect;
    let [x, y] = [card[0] + 3.0, card[1] + card[3] / 2.0];
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert!(runtime.find("comment-peek").is_some());
}

/// Removing the server takes a comment being typed on a line of a thread's changes with it.
#[test]
fn the_question_about_removal_names_a_comment_typed_on_a_line() {
    let mut runtime = scene("diff");
    plus(&mut runtime, LINE);
    enter_field(&mut runtime, "half");
    let loses = lost_on_removal(&mut runtime);
    assert!(loses.contains("1 unfinished line comment"), "{loses}");
}
