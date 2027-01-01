//! The Guide tab of a pull request's page: asking for a review guide, waiting for it and the tour.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::pull_code::Tab;
use talia_native::pull_guide_scenes::{failed, writing};
use talia_native::pull_review_scenes::{talk_activity, talk_detail};
use talia_native::{comment_help_scenes, issues_scenes, pull_code_scenes, pull_guide_scenes};
use talia_native_client::pull_code::context;
use talia_native_client::{NOT_REACHED, Refusal};

use crate::beside;
use crate::environments_page::lost_on_removal;
use crate::pulls::{asked, press, says};
use crate::window::main_of;
use crate::{scene_in, scene_timed, settle};

const READ: &str = "pullRequests.reviewGuide";
const WRITE: &str = "pullRequests.generateReviewGuide";

thread_local! {
    static LATER: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

fn timed(name: &str) -> Runtime<App> {
    scene_timed(name, || talia_native::scenes::NOW + LATER.get())
}

fn pass(runtime: &mut Runtime<App>, time: i64) {
    LATER.set(LATER.get() + time);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn answered(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, method, value);
    settle(runtime);
}

fn reach(runtime: &mut Runtime<App>, key: &str) {
    let found = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    if !(250.0..750.0).contains(&found.1) {
        runtime.wheel(1100.0, 450.0, 450.0 - found.1);
        settle(runtime);
    }
    press(runtime, key);
}

fn typed(runtime: &mut Runtime<App>, letter: &str) {
    runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    settle(runtime);
}

fn refusal(tag: &str, text: &str) -> Refusal {
    Refusal {
        tag: tag.to_owned(),
        text: text.to_owned(),
    }
}

fn told(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let notices = main_of(runtime).notices_said().into_iter();
    notices
        .map(|(_, title, text)| (title, text.unwrap_or_default()))
        .collect()
}

#[test]
fn the_tab_is_there_only_where_the_server_has_guides() {
    let runtime = timed("pull-code");
    assert!(runtime.find("pull-tab-guide").is_none());
    let runtime = timed("pull-guide");
    assert!(runtime.find("pull-tab-guide").is_some());
}

#[test]
fn a_guide_is_asked_for_waited_for_and_shown() {
    let mut runtime = timed("pull-guide-none");
    assert!(says(&runtime, "No review guide yet"));
    reach(&mut runtime, "pull-guide-write");
    let wanted = json!({"projectId": "p1", "host": "github.com",
        "repository": "Harbour/Lighthouse", "number": 44});
    assert_eq!(asked(&runtime, WRITE), [wanted]);
    answered(&mut runtime, WRITE, Ok(writing()));
    assert!(says(&runtime, "Writing a review guide"));
    // A second press while it is written sends nothing.
    reach(&mut runtime, "pull-guide-write");
    assert_eq!(asked(&runtime, WRITE).len(), 1);
    let reads = asked(&runtime, READ).len();
    pass(&mut runtime, 5_000);
    assert_eq!(asked(&runtime, READ).len(), reads + 1);
    answered(&mut runtime, READ, Ok(pull_guide_scenes::answer()));
    assert!(says(&runtime, "The lamp keeps its state"));
    // On screen it says itself.
    assert!(told(&runtime).is_empty());
}

#[test]
fn a_run_that_ends_while_looking_elsewhere_is_said() {
    for (end, title) in [
        (pull_guide_scenes::answer(), "Review guide ready"),
        (failed(), "Review guide failed"),
    ] {
        let mut runtime = timed("pull-guide-none");
        reach(&mut runtime, "pull-guide-write");
        answered(&mut runtime, WRITE, Ok(writing()));
        reach(&mut runtime, "pull-tab-summary");
        pass(&mut runtime, 5_000);
        answered(&mut runtime, READ, Ok(end));
        assert_eq!(told(&runtime)[0].0, title);
        assert_eq!(main_of(&runtime).pull_tab(), Tab::Summary);
        press(&mut runtime, "notice-1/content/words/actions/action");
        assert_eq!(main_of(&runtime).pull_tab(), Tab::Guide);
    }
}

#[test]
fn a_failed_run_says_why_and_may_be_tried_again() {
    let mut runtime = timed("pull-guide-none");
    reach(&mut runtime, "pull-guide-write");
    answered(&mut runtime, WRITE, Ok(writing()));
    pass(&mut runtime, 5_000);
    answered(&mut runtime, READ, Ok(failed()));
    assert!(says(&runtime, "Could not write a review guide"));
    // Why stands folded.
    assert!(!says(&runtime, "The model did not answer."));
    reach(&mut runtime, "pull-guide-why-head");
    assert!(says(&runtime, "The model did not answer."));
    assert!(says(&runtime, "Try again"));
    reach(&mut runtime, "pull-guide-write");
    assert_eq!(asked(&runtime, WRITE).len(), 2);
}

#[test]
fn a_refused_run_and_a_lost_one_are_told_apart() {
    for (answer, title, words) in [
        (
            refusal(
                "PullRequestOperationError",
                "Review guides are switched off.",
            ),
            "Could not start a review guide",
            "#44",
        ),
        (
            refusal(NOT_REACHED, "The connection broke."),
            "No answer came; it may have been done",
            "look before asking again",
        ),
    ] {
        let mut runtime = timed("pull-guide-none");
        reach(&mut runtime, "pull-guide-write");
        answered(&mut runtime, WRITE, Err(answer));
        let (said, text) = told(&runtime).remove(0);
        assert_eq!(said, title);
        assert!(text.contains(words), "{text}");
        assert!(says(&runtime, "No review guide yet"));
    }
}

#[test]
fn an_older_guide_says_so_and_can_be_rewritten() {
    let mut runtime = timed("pull-guide-none");
    let mut older = pull_guide_scenes::answer();
    older["currentHeadSha"] = "def5678".into();
    reach(&mut runtime, "pull-tab-summary");
    reach(&mut runtime, "pull-tab-guide");
    answered(&mut runtime, READ, Ok(older));
    assert!(says(&runtime, "Written before the latest push."));
    reach(&mut runtime, "pull-guide-write");
    assert_eq!(asked(&runtime, WRITE).len(), 1);
}

#[test]
fn the_stops_quote_the_code_and_are_walked_to_the_review() {
    let mut runtime = timed("pull-guide");
    assert!(says(&runtime, "Stop 1 of 2"));
    // The list of stops is folded away in a panel this narrow.
    assert!(runtime.find("pull-stop:1").is_none());
    assert!(says(&runtime, "A risk to judge"));
    // Each line of the excerpt is read whole, and the letters of the notes stand under theirs.
    assert!(says(&runtime, "added line 2:   private on = this.read();"));
    assert!(says(&runtime, "showing 4 of 7 diff lines"));
    assert!(runtime.find("pull-excerpt-code:0").is_some());
    assert!(says(&runtime, "Notes on this stop"));
    assert!(says(&runtime, "1 note"));
    assert!(says(&runtime, "lamp.ts:4"));
    assert!(says(&runtime, "What if the write fails?"));
    reach(&mut runtime, "pull-stop-on");
    assert!(says(&runtime, "Stop 2 of 2"));
    assert!(says(&runtime, "added line 1: # The keeper"));
    assert!(says(&runtime, "added line 2: The lamp keeps its state."));
    assert!(!says(&runtime, "added line 2:   private on = this.read();"));
    reach(&mut runtime, "pull-stop-back");
    assert!(says(&runtime, "Stop 1 of 2"));
    typed(&mut runtime, "j");
    assert!(says(&runtime, "Stop 2 of 2"));
    typed(&mut runtime, "k");
    assert!(says(&runtime, "Stop 1 of 2"));
    reach(&mut runtime, "pull-stop-list");
    assert!(says(
        &runtime,
        "Stop 1: The lamp keeps its state, look closely, read"
    ));
    reach(&mut runtime, "pull-stop:1");
    // Choosing a stop closes the list again.
    assert!(runtime.find("pull-stop:1").is_none());
    reach(&mut runtime, "pull-stop-finish");
    assert_eq!(main_of(&runtime).pull_tab(), Tab::Summary);
    reach(&mut runtime, "pull-tab-guide");
    reach(&mut runtime, "pull-stop-list");
    assert!(says(
        &runtime,
        "Stop 1: The lamp keeps its state, look closely, read"
    ));
}

#[test]
fn a_wide_tab_keeps_the_stops_beside_and_the_notes_in_a_column() {
    let mut runtime = scene_in("pull-guide", (3600.0, 900.0), || talia_native::scenes::NOW);
    assert!(says(&runtime, "0 of 2 read"));
    assert!(runtime.find("pull-stop-list").is_none());
    assert!(runtime.find("pull-notes-beside").is_some());
    let named = |runtime: &Runtime<App>, key: &str| {
        let mut all = runtime.elements().into_iter();
        let stop = all.find(|one| one.key.as_deref() == Some(key));
        stop.and_then(|one| one.accessible_name).unwrap_or_default()
    };
    let first = named(&runtime, "pull-stop:0");
    assert!(first.ends_with(", look closely"), "{first}");
    reach(&mut runtime, "pull-stop:1");
    assert!(says(&runtime, "1 of 2 read"));
    let first = named(&runtime, "pull-stop:0");
    assert!(first.ends_with(", look closely, read"), "{first}");
    assert!(says(&runtime, "Stop 2 of 2"));
    typed(&mut runtime, "k");
    assert!(says(&runtime, "Stop 1 of 2"));
}

#[test]
fn j_and_k_walk_the_tour_before_anything_in_it_is_pressed() {
    let mut runtime = timed("pull-guide");
    assert!(says(&runtime, "Stop 1 of 2"));
    typed(&mut runtime, "j");
    assert!(says(&runtime, "Stop 2 of 2"));
    typed(&mut runtime, "k");
    assert!(says(&runtime, "Stop 1 of 2"));
    // On another tab they are letters like any other.
    reach(&mut runtime, "pull-tab-summary");
    typed(&mut runtime, "j");
    reach(&mut runtime, "pull-tab-guide");
    assert!(says(&runtime, "Stop 1 of 2"));
}

/// The colour of a line goes to the edge of its card, however short the line is.
#[test]
fn a_short_line_of_an_excerpt_is_as_wide_as_its_card() {
    let mut runtime = timed("pull-guide");
    reach(&mut runtime, "pull-stop-on");
    let elements = runtime.elements();
    let card = { elements.iter() }
        .find(|one| one.key.as_deref() == Some("pull-excerpt-code:0"))
        .expect("the excerpt");
    let line = { elements.iter() }
        .find(|one| {
            one.accessible_name.as_deref() == Some("added line 2: The lamp keeps its state.")
        })
        .expect("the line");
    // But for the card's border.
    assert!(
        line.rect[2] >= card.rect[2] - 2.0,
        "{:?} {:?}",
        line.rect,
        card.rect
    );
}

#[test]
fn the_field_under_lines_of_the_guide_completes_a_login() {
    let mut runtime = timed("pull-guide");
    let mut detail = pull_code_scenes::lines_detail();
    detail["capabilities"]["mentions"] = true.into();
    runtime.update(|app, _| {
        pull_guide_scenes::open(app, false, &detail);
        if let Some(main) = app.main_mut() {
            pull_guide_scenes::read(main);
        }
    });
    settle(&mut runtime);
    let long = { runtime.elements().into_iter() }
        .filter_map(|one| one.accessible_name)
        .find(|name| name.starts_with("added line 4: "))
        .expect("the line");
    choose(&mut runtime, &long);
    write(&mut runtime, "@");
    answered(
        &mut runtime,
        "pullRequests.filterOptions",
        Ok(comment_help_scenes::options()),
    );
    assert!(runtime.find("comment-suggestion:@mira").is_some());
    // Return puts the login in; nothing is added or sent by it.
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(waiting(&runtime).is_empty());
    reach(&mut runtime, "pull-guide-add");
    assert_eq!(
        waiting(&runtime),
        [("src/lamp.ts:4".to_owned(), "@mira".to_owned())]
    );
}

#[test]
fn a_file_no_excerpt_shows_unfolds_to_its_diff_and_takes_a_comment() {
    const LINE: &str = "added line 3: test(\"the lamp remembers\", () => new Lamp().remember());";
    let mut runtime = timed("pull-guide");
    assert!(says(&runtime, "Also in this stop"));
    assert!(says(&runtime, "One new test."));
    assert!(says(&runtime, "+1"));
    assert!(!says(&runtime, LINE));
    reach(&mut runtime, "pull-also:0");
    assert_eq!(main_of(&runtime).pull_tab(), Tab::Guide);
    assert!(says(&runtime, LINE));
    choose(&mut runtime, LINE);
    write(&mut runtime, "why");
    reach(&mut runtime, "pull-guide-add");
    assert_eq!(
        waiting(&runtime),
        [("src/lamp.test.ts:3".to_owned(), "why".to_owned())]
    );
    assert!(says(&runtime, "Pending"));
    reach(&mut runtime, "pull-also:0");
    assert!(!says(&runtime, LINE));
    assert!(!says(&runtime, "Pending"));
    // Unfolded again, with the waiting comment under its line.
    reach(&mut runtime, "pull-also:0");
    assert!(says(&runtime, "Pending"));
}

#[test]
fn an_excerpt_opens_its_file_on_the_code_tab() {
    let mut runtime = timed("pull-guide");
    reach(&mut runtime, "pull-excerpt:0");
    assert_eq!(main_of(&runtime).pull_tab(), Tab::Code);
}

#[test]
fn until_the_diff_is_read_the_excerpts_say_so() {
    let mut runtime = timed("pull-guide-none");
    reach(&mut runtime, "pull-tab-summary");
    reach(&mut runtime, "pull-tab-guide");
    answered(&mut runtime, READ, Ok(pull_guide_scenes::answer()));
    assert!(says(&runtime, "Loading src/lamp.ts..."));
    let main = runtime.state.main_mut().expect("main");
    pull_code_scenes::answer(main);
    settle(&mut runtime);
    assert!(says(&runtime, "added line 2:   private on = this.read();"));
}

#[test]
fn without_the_right_to_operate_no_guide_is_offered() {
    let mut runtime = timed("pull-guide-none");
    let main = runtime.state.main_mut().expect("main");
    main.note_pull_session(&json!({"authenticated": true, "permissions": []}));
    settle(&mut runtime);
    assert!(says(&runtime, "No review guide yet"));
    assert!(runtime.find("pull-guide-write").is_none());
}

fn words(runtime: &Runtime<App>) -> String {
    beside::talk(runtime, talia_native::app::Main::draft_words)
}

#[test]
fn a_question_of_a_stop_opens_a_thread_with_the_guide_beside_it() {
    let mut runtime = timed("pull-guide");
    assert!(says(&runtime, "Questions to consider"));
    reach(&mut runtime, "pull-question:0");
    let main = main_of(&runtime);
    assert!(main.page().is_none());
    assert!(main.new_draft().is_some());
    assert_eq!(main.pull_tab(), Tab::Guide);
    let asked = words(&runtime);
    assert!(asked.contains("pull-request-guide-stop"), "{asked}");
    assert_eq!(asked.matches("](").count(), 2, "{asked}");
    let said = told(&runtime);
    let added = "The question is in the composer. Read it over, then send.";
    assert!(said.iter().any(|(_, text)| text == added), "{said:?}");
}

#[test]
fn asking_about_a_stop_goes_into_the_thread_beside() {
    let mut runtime = timed("pull-fix");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_pull();
    main.refresh_pull();
    let mut config = main.settings.config().value().clone();
    config["settings"]["reviewGuidesEnabled"] = true.into();
    main.set_config(&config);
    for (method, answer) in [
        ("pullRequests.invalidate", Value::Null),
        ("pullRequests.detail", talk_detail()),
        ("pullRequests.activity", talk_activity()),
    ] {
        issues_scenes::answer(main, method, Ok(answer));
    }
    main.choose_pull_tab(Tab::Guide);
    issues_scenes::answer(main, READ, Ok(pull_guide_scenes::answer()));
    settle(&mut runtime);
    let thread = main_of(&runtime).thread_id().map(str::to_owned);
    reach(&mut runtime, "pull-stop-ask");
    assert_eq!(main_of(&runtime).thread_id().map(str::to_owned), thread);
    let asked = words(&runtime);
    assert!(asked.contains("pull-request-guide-stop"), "{asked}");
    let said = told(&runtime);
    let added = "The pull request is in the composer. Type your question, then send.";
    assert!(said.iter().any(|(_, text)| text == added), "{said:?}");
}

/// A press on the number of a line of an excerpt, named as it is read out.
pub(crate) fn choose(runtime: &mut Runtime<App>, line: &str) {
    let key = { runtime.elements().into_iter() }
        .find(|one| one.accessible_name.as_deref() == Some(line))
        .and_then(|one| one.key)
        .unwrap_or_else(|| panic!("no line {line}"));
    // Two diffs of a stop have rows of the same keys: the line's own height, the gutter's place.
    // One column of numbers: of a removed line, the old one.
    let (x, _) = { ["nn", "no"].iter() }
        .find_map(|side| runtime.find(&format!("{key}/gutter/{side}")))
        .expect("its number");
    let found = { runtime.elements().into_iter() }
        .find(|one| one.accessible_name.as_deref() == Some(line))
        .expect("the line");
    let y = found.rect[1] + found.rect[3] / 2.0;
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

fn guide_on_lines() -> Runtime<App> {
    let mut runtime = timed("pull-guide");
    // The long line of the scene, as it is read out.
    let long = { runtime.elements().into_iter() }
        .filter_map(|one| one.accessible_name)
        .find(|name| name.starts_with("added line 4: "))
        .expect("the line");
    choose(&mut runtime, &long);
    runtime
}

fn write(runtime: &mut Runtime<App>, words: &str) {
    runtime.key(KeyEvent::from(Key::Text(words.to_owned())));
    settle(runtime);
}

fn waiting(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let held = main_of(runtime).pull_held().iter();
    held.map(|one| (one.place(), one.body.clone())).collect()
}

#[test]
fn a_comment_on_lines_of_the_guide_waits_for_the_review() {
    let mut runtime = guide_on_lines();
    assert!(says(&runtime, "src/lamp.ts:4"));
    // "j" and "k" are letters in the field, not steps of the tour.
    write(&mut runtime, "j");
    write(&mut runtime, "k");
    assert!(says(&runtime, "Stop 1 of 2"));
    // What was typed is there after the tour was left.
    reach(&mut runtime, "pull-stop-on");
    reach(&mut runtime, "pull-stop-back");
    reach(&mut runtime, "pull-tab-summary");
    reach(&mut runtime, "pull-tab-guide");
    reach(&mut runtime, "pull-guide-add");
    assert_eq!(
        waiting(&runtime),
        [("src/lamp.ts:4".to_owned(), "jk".to_owned())]
    );
    assert!(runtime.find("pull-guide-new").is_none());
    assert!(says(&runtime, "Pending"));
    assert!(asked(&runtime, "pullRequests.submitReview").is_empty());
    assert!(asked(&runtime, "pullRequests.comment").is_empty());
    reach(&mut runtime, "pull-held-delete:held-1");
    assert!(waiting(&runtime).is_empty());
}

/// The rows of the code are kept while the tab moves, and a press on one has to reach the pane the
/// guide is in now: it did nothing at all.
#[test]
fn hidden_lines_of_the_guide_are_read_after_it_moved_to_the_side_panel() {
    let mut runtime = timed("pull-help-guide");
    press(&mut runtime, "to-panel");
    let texts = |runtime: &Runtime<App>| asked(runtime, context::CONTENTS).len();
    assert_eq!(texts(&runtime), 0);
    let hidden = { runtime.elements().into_iter() }
        .find(|one| one.accessible_name.as_deref() == Some("Show 1 hidden lines"))
        .expect("the button");
    runtime.click(&hidden.path);
    settle(&mut runtime);
    assert_eq!(texts(&runtime), 1);
}

/// Removing the server takes a comment typed under lines of the guide with it.
#[test]
fn the_question_about_removal_names_a_comment_typed_on_the_guide() {
    let mut runtime = guide_on_lines();
    // Opened and left empty, the box holds no word of the person's.
    let loses = lost_on_removal(&mut runtime);
    assert!(!loses.contains("the comment on"), "{loses}");

    write(&mut runtime, "7");
    let loses = lost_on_removal(&mut runtime);
    assert!(loses.contains("the comment on src/lamp.ts:4"), "{loses}");
}

#[test]
fn an_agent_is_asked_about_lines_of_the_guide_with_the_quote() {
    let mut runtime = guide_on_lines();
    write(&mut runtime, "Is this awaited?");
    reach(&mut runtime, "pull-guide-ask-lines");
    let main = main_of(&runtime);
    assert!(main.new_draft().is_some());
    assert_eq!(main.pull_tab(), Tab::Guide);
    let words = words(&runtime);
    assert!(words.starts_with("Is this awaited?"), "{words}");
    assert!(words.contains("pull-request-selection"), "{words}");
    assert_eq!(words.matches("](").count(), 2, "{words}");
    let added = "The question is in the composer. Read it over, then send.";
    assert!(told(&runtime).iter().any(|(_, text)| text == added));
    // Sent on to the composer: the field is closed and nothing went to the host.
    assert!(runtime.find("pull-guide-new").is_none());
    assert!(waiting(&runtime).is_empty());
}

#[test]
fn without_the_right_to_comment_the_lines_can_still_be_asked_about() {
    let mut runtime = timed("pull-guide");
    let main = runtime.state.main_mut().expect("main");
    main.note_pull_session(&json!({"authenticated": true, "permissions": []}));
    settle(&mut runtime);
    choose(&mut runtime, "removed line 2:   private on = false;");
    assert!(runtime.find("pull-guide-new").is_some());
    assert!(runtime.find("pull-guide-add").is_none());
    assert!(runtime.find("pull-guide-ask-lines").is_some());
    reach(&mut runtime, "pull-guide-cancel");
    assert!(runtime.find("pull-guide-new").is_none());
}

#[test]
fn the_header_beside_the_new_thread_takes_a_press_once_the_notice_is_gone() {
    let mut runtime = timed("pull-guide");
    reach(&mut runtime, "pull-question:0");
    // The notice of what was done stands over the end of the header, as the web app's
    // does.
    let (x, y) = runtime.find("pull-more-actions").expect("the button");
    let [left, top, wide, high] = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("notice-1"))
        .expect("the notice")
        .rect;
    assert!(
        (left..left + wide).contains(&x) && (top..top + high).contains(&y),
        "the button at {x} {y}, the notice at {left} {top} {wide} {high}"
    );
    press(&mut runtime, "notice-1/close");
    // Its place takes the second press of a double one.
    pass(&mut runtime, 250);
    press(&mut runtime, "pull-more-actions");
    assert!(runtime.find("pull-open-host").is_some());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    press(&mut runtime, "pull-tab-code");
    assert_eq!(main_of(&runtime).pull_tab(), Tab::Code);
}

#[test]
fn a_stop_is_read_from_its_top_and_a_diff_that_failed_is_said_once() {
    let mut runtime = timed("pull-guide");
    reach(&mut runtime, "pull-stop-on");
    let (_, high) = runtime.find("pull-stop-title").expect("the title");
    assert!(high < 500.0, "not at its top: {high}");
    let mut runtime = timed("pull-guide-none");
    reach(&mut runtime, "pull-tab-summary");
    reach(&mut runtime, "pull-tab-guide");
    answered(&mut runtime, READ, Ok(pull_guide_scenes::answer()));
    let main = runtime.state.main_mut().expect("main");
    issues_scenes::answer(main, "pullRequests.invalidate", Ok(Value::Null));
    let no = refusal("PullRequestOperationError", "The host did not answer.");
    issues_scenes::answer(main, talia_native_client::pull_code::DIFF, Err(no));
    settle(&mut runtime);
    let once = runtime.elements().into_iter().filter(|one| {
        let name = one.accessible_name.as_deref().unwrap_or_default();
        name.contains("excerpts are missing: ")
    });
    assert_eq!(once.count(), 1);
}

#[test]
fn unchanged_lines_around_an_excerpt_are_read_and_shown() {
    const CONTENTS: &str = "pullRequests.diffFileContents";
    const BELOW: &str = "unchanged line 8: // two";
    let mut runtime = timed("pull-guide");
    assert!(!says(&runtime, BELOW));
    let press_show = |runtime: &mut Runtime<App>| {
        let below = { runtime.elements().into_iter() }
            .rfind(|one| {
                one.accessible_name
                    .as_deref()
                    .is_some_and(|name| name.starts_with("Show "))
            })
            .expect("a button that shows lines");
        let (x, y) = (
            below.rect[0] + below.rect[2] / 2.0,
            below.rect[1] + below.rect[3] / 2.0,
        );
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        settle(runtime);
    };
    press_show(&mut runtime);
    assert_eq!(asked(&runtime, CONTENTS).len(), 1);
    assert_eq!(asked(&runtime, CONTENTS)[0]["newPath"], "src/lamp.ts");
    let tail = "// one\n// two\n// three\n";
    let old = "export class Lamp {\n  private on = false;\n  light() { this.on = true; }\n}\n";
    let new = "export class Lamp {\n  private on = this.read();\n\n  remember() { \
               write(\"lamp\", this.on, { retries: 3, fallback: this.lastKnownState }); }\n  \
               light() { this.on = true; }\n}\n";
    answered(
        &mut runtime,
        CONTENTS,
        Ok(json!({"oldContents": format!("{old}{tail}"), "newContents": format!("{new}{tail}")})),
    );
    press_show(&mut runtime);
    assert!(says(&runtime, BELOW), "{}", words(&runtime));
}

#[test]
fn the_header_menu_offers_a_guide_and_waits_for_the_first_on_its_tab() {
    let mut runtime = timed("pull-guide-none");
    reach(&mut runtime, "pull-tab-summary");
    press(&mut runtime, "pull-more-actions");
    assert!(says(&runtime, "Write guide"));
    press(&mut runtime, "pull-write-guide");
    assert_eq!(asked(&runtime, WRITE).len(), 1);
    assert_eq!(main_of(&runtime).pull_tab(), Tab::Guide);
    reach(&mut runtime, "pull-tab-summary");
    press(&mut runtime, "pull-more-actions");
    assert!(says(&runtime, "Writing guide..."));
}

#[test]
fn the_notes_beside_stay_while_the_stop_is_scrolled() {
    let mut runtime = scene_in("pull-guide", (3600.0, 420.0), || talia_native::scenes::NOW);
    let at = |runtime: &Runtime<App>, key: &str| runtime.find(key).expect("drawn");
    let (title, notes) = (
        at(&runtime, "pull-stop-title"),
        at(&runtime, "pull-notes-beside"),
    );
    runtime.wheel(title.0, 300.0, -150.0);
    settle(&mut runtime);
    let moved = title.1 - at(&runtime, "pull-stop-title").1;
    assert!(moved > 60.0, "the stop was scrolled by {moved}");
    let followed = notes.1 - at(&runtime, "pull-notes-beside").1;
    assert!(followed < 30.0, "the notes went {followed} with it");
}
