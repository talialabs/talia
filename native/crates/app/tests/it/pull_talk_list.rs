//! The order, the filter and the folded end of a pull request's conversation.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::issues_scenes;
use talia_native::pull_talk_list_scenes::{LINK, activity};
use talia_native_client::Refusal;

use crate::pulls::{asked, press, says};
use crate::window::main_of;
use crate::{scene, settle};

fn shown() -> Runtime<App> {
    scene("pull-conversation")
}

/// Scrolls until the element can be pressed, and presses it.
fn reach(runtime: &mut Runtime<App>, key: &str) {
    for _ in 0..6 {
        let at = runtime.find(key).unwrap_or_else(|| panic!("no {key}")).1;
        if (100.0..750.0).contains(&at) {
            break;
        }
        runtime.wheel(1100.0, 450.0, 450.0 - at);
        settle(runtime);
    }
    press(runtime, key);
}

fn height(runtime: &Runtime<App>, key: &str) -> f32 {
    runtime.find(key).unwrap_or_else(|| panic!("no {key}")).1
}

fn here(runtime: &Runtime<App>, key: &str) -> bool {
    runtime.find(key).is_some()
}

fn link(runtime: &mut Runtime<App>, number: u32) {
    let main = runtime.state.main_mut().expect("main");
    assert!(main.reveal_pull_comment(&format!("{LINK}{number}")));
    settle(runtime);
}

fn refused(runtime: &mut Runtime<App>, method: &str) {
    let main = runtime.state.main_mut().expect("main");
    let refusal = Refusal {
        tag: String::new(),
        text: "The host is busy.".to_owned(),
    };
    issues_scenes::answer(main, method, Err(refusal));
    settle(runtime);
}

#[test]
fn what_needs_an_answer_leads_and_ten_of_the_rest_follow_newest_first() {
    let mut runtime = shown();
    // Counted: the pinned request, two open threads and thirteen comments.
    assert!(says(&runtime, "16"));
    assert!(says(&runtime, "1 change request"));
    assert!(says(&runtime, "2 unresolved"));
    assert!(says(&runtime, "1 thread below"));
    assert!(says(&runtime, "Re-requested"));
    assert!(says(&runtime, "only partially loaded"));
    let order = |runtime: &Runtime<App>, keys: &[&str]| {
        let heights: Vec<f32> = keys.iter().map(|key| height(runtime, key)).collect();
        assert!(heights.is_sorted(), "{keys:?} at {heights:?}");
    };
    // The oldest open thread first, then the others from the newest.
    order(
        &runtime,
        &[
            "talk-pinned:v1",
            "talk:t2",
            "talk:t1",
            "talk:c13",
            "talk:c6",
        ],
    );
    assert!(here(&runtime, "talk:c6"));
    assert!(!here(&runtime, "talk:c5"));
    // Ten conversations are shown, of which two are the threads.
    assert!(!here(&runtime, "talk:b1"));
    reach(&mut runtime, "pull-talk-more");
    assert!(here(&runtime, "talk:c1"));
    assert!(!here(&runtime, "pull-talk-more"));
    reach(&mut runtime, "pull-talk-fewer");
    assert!(!here(&runtime, "talk:c1"));

    reach(&mut runtime, "pull-talk-order");
    order(
        &runtime,
        &[
            "talk-pinned:v1",
            "talk:t2",
            "talk:t1",
            "talk:c6",
            "talk:c13",
        ],
    );
    assert!(height(&runtime, "pull-talk-more") < height(&runtime, "talk:c6"));
}

#[test]
fn a_reply_being_written_stays_through_order_and_filter() {
    let mut runtime = shown();
    reach(&mut runtime, "pull-reply:t1");
    for letter in "Half".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    reach(&mut runtime, "pull-talk-order");
    reach(&mut runtime, "pull-talk-filter");
    press(&mut runtime, "pull-talk-bots");
    assert_eq!(main_of(&runtime).pull_reply().text, "Half");
    assert!(here(&runtime, "pull-reply-box"));
}

#[test]
fn the_filter_says_what_it_hides_and_is_kept() {
    let mut runtime = shown();
    // A bot's comment, a resolved thread and a dismissed review.
    assert!(says(&runtime, "3 hidden"));
    assert!(!here(&runtime, "talk:b1"));
    reach(&mut runtime, "pull-talk-filter");
    press(&mut runtime, "pull-talk-bots");
    press(&mut runtime, "pull-talk-resolved");
    // The list stays open for the next choice.
    assert!(here(&runtime, "pull-talk-menu"));
    assert!(says(&runtime, "Filter"));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!here(&runtime, "pull-talk-menu"));
    let filter = main_of(&runtime).pull_talk_filter();
    assert!(filter.bots && filter.resolved);
    // Both are finished or a bot's, so they are folded at the end.
    assert!(says(
        &runtime,
        "3 resolved or automatic, mira, harbour-bot, ada"
    ));
    assert!(!here(&runtime, "talk:t3"));
    reach(&mut runtime, "pull-talk-fold");
    assert!(here(&runtime, "talk:t3"));
    assert!(here(&runtime, "talk:b1"));
}

#[test]
fn a_followed_link_shows_its_comment_and_one_not_read_is_asked_for() {
    let mut runtime = shown();
    assert!(!here(&runtime, "talk:c1"));
    link(&mut runtime, 1);
    assert!(here(&runtime, "talk:c1"));
    assert!(says(&runtime, "Linked comment"));
    assert!(height(&runtime, "talk:c1") < 900.0);

    let reads = asked(&runtime, "pullRequests.invalidate").len();
    link(&mut runtime, 99);
    assert_eq!(asked(&runtime, "pullRequests.invalidate").len(), reads + 1);
    crate::pulls::heard(&mut runtime, "pullRequests.invalidate", Value::Null);
    crate::pulls::heard(
        &mut runtime,
        "pullRequests.detail",
        talia_native::pull_review_scenes::talk_detail(),
    );
    crate::pulls::heard(&mut runtime, "pullRequests.activity", activity());
    assert!(says(
        &runtime,
        "The linked item is not in the loaded activity."
    ));
}

#[test]
fn what_is_closed_after_a_followed_link_stays_closed_through_a_read() {
    let mut runtime = shown();
    let mut read = activity();
    let comments = read["comments"].as_array_mut().expect("comments");
    let review = comments.iter_mut().find(|one| one["id"] == "v1");
    review.expect("the review")["url"] = format!("{LINK}77").into();
    let again = |runtime: &mut Runtime<App>| {
        runtime.state.main_mut().expect("main").refresh_pull();
        crate::pulls::heard(runtime, "pullRequests.invalidate", Value::Null);
        crate::pulls::heard(
            runtime,
            "pullRequests.detail",
            talia_native::pull_review_scenes::talk_detail(),
        );
        crate::pulls::heard(runtime, "pullRequests.activity", read.clone());
    };
    again(&mut runtime);
    link(&mut runtime, 77);
    assert!(main_of(&runtime).pull_unfolded("open:v1"));
    let main = runtime.state.main_mut().expect("main");
    main.toggle_pull_unfolded("open:v1");
    again(&mut runtime);
    assert!(!main_of(&runtime).pull_unfolded("open:v1"));
    // Following it once more opens it once more.
    link(&mut runtime, 77);
    assert!(main_of(&runtime).pull_unfolded("open:v1"));
}

#[test]
fn a_conversation_that_was_not_read_offers_retry() {
    let mut runtime = shown();
    runtime.state.main_mut().expect("main").refresh_pull();
    crate::pulls::heard(&mut runtime, "pullRequests.invalidate", Value::Null);
    crate::pulls::heard(
        &mut runtime,
        "pullRequests.detail",
        talia_native::pull_review_scenes::talk_detail(),
    );
    refused(&mut runtime, "pullRequests.activity");
    assert!(says(&runtime, "The host is busy."));
    // What was read before stays.
    assert!(here(&runtime, "talk-pinned:v1"));
    let reads = asked(&runtime, "pullRequests.invalidate").len();
    reach(&mut runtime, "pull-talk-retry");
    assert_eq!(asked(&runtime, "pullRequests.invalidate").len(), reads + 1);
    crate::pulls::heard(&mut runtime, "pullRequests.invalidate", Value::Null);
    crate::pulls::heard(
        &mut runtime,
        "pullRequests.activity",
        json!({"comments": []}),
    );
    assert!(says(&runtime, "No comments yet."));
}

#[test]
fn the_filter_is_opened_set_and_left_with_the_keys_alone() {
    for press in [Key::Text(" ".to_owned()), Key::Enter] {
        let mut runtime = shown();
        // Scrolled to with the mouse, and closed by a press beside the menu.
        reach(&mut runtime, "pull-talk-filter");
        reach(&mut runtime, "pull-talk-filter");
        assert!(!here(&runtime, "pull-talk-menu"));
        runtime.update(|_, tx| tx.focus("pull-talk-filter", false));
        settle(&mut runtime);
        let held = |runtime: &Runtime<App>| {
            let held = runtime.elements().into_iter().find(|one| one.focused);
            held.and_then(|one| one.key)
        };
        let stroke = |runtime: &mut Runtime<App>, key: &Key| {
            runtime.key(KeyEvent::from(key.clone()));
            settle(runtime);
        };
        stroke(&mut runtime, &press);
        assert_eq!(held(&runtime).as_deref(), Some("pull-talk-bots"));
        for bots in [true, false] {
            stroke(&mut runtime, &press);
            assert_eq!(main_of(&runtime).pull_talk_filter().bots, bots);
        }
        assert!(here(&runtime, "pull-talk-menu"));
        stroke(&mut runtime, &Key::Escape);
        assert!(!here(&runtime, "pull-talk-menu"));
        assert_eq!(held(&runtime).as_deref(), Some("pull-talk-filter"));
    }
}
