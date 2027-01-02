//! What the Code and Timeline tabs say and keep: a long conversation, a file's comments and the
//! place a reader was at.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{issues_scenes, scenes};
use talia_native_client::{Refusal, pull_talk};

use crate::pulls::{press, says};
use crate::window::toasted;
use crate::{SIZE, scene, scene_in, settle};

fn answered(runtime: &mut Runtime<App>, value: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, pull_talk::MORE, value);
    settle(runtime);
}

#[test]
fn the_rest_of_a_long_conversation_is_read_when_asked_for() {
    let mut runtime = scene("pull-code-long");
    settle(&mut runtime);
    assert!(says(&runtime, "1 comment on this file"));
    press(&mut runtime, "pull-more:t1");
    assert!(says(&runtime, "Loading..."));
    let more = json!({"comments": [{"id": "t1-2", "author": {"login": "cal"},
        "body": "It does, on a full disk.", "createdAt": "2026-12-21T13:00:00.000Z"}],
        "nextCursor": null});
    answered(&mut runtime, Ok(more));
    assert!(says(&runtime, "on a full disk"));
    assert!(runtime.find("pull-more:t1").is_none());
    // The host gave one of three; the last is seen there.
    assert!(says(&runtime, "1 more reply"));
}

#[test]
fn a_read_of_more_comments_that_fails_says_so_and_can_be_asked_again() {
    let mut runtime = scene("pull-code-long");
    settle(&mut runtime);
    press(&mut runtime, "pull-more:t1");
    answered(
        &mut runtime,
        Err(Refusal {
            tag: "PullRequestOperationError".to_owned(),
            text: "no".to_owned(),
        }),
    );
    // In its place, without the forge's own words.
    assert!(toasted(&runtime).is_none());
    assert!(says(
        &runtime,
        "Couldn't load more comments: GitHub gave no reason"
    ));
    press(&mut runtime, "pull-more:t1");
    assert!(says(&runtime, "Retrying\u{2026}"));
}

#[test]
fn the_timeline_is_where_it_was_left_when_the_tab_comes_back() {
    let mut runtime = scene_in("pull-timeline", (SIZE.0, 480.0), || scenes::NOW);
    settle(&mut runtime);
    let row = "commit:1111111aaaa";
    let at = runtime.find(row).expect("a row");
    runtime.wheel(at.0 + 10.0, 420.0, -120.0);
    settle(&mut runtime);
    let left = runtime.find(row).expect("the row").1;
    assert!(left < at.1, "it scrolled");
    press(&mut runtime, "pull-tab-summary");
    press(&mut runtime, "pull-tab-timeline");
    settle(&mut runtime);
    let back = runtime.find(row).expect("the row").1;
    assert!((back - left).abs() < 1.0, "{back} {left}");
}

#[test]
fn the_timeline_comes_back_as_it_was_left_under_a_short_header() {
    let mut runtime = scene_in("pull-timeline", (SIZE.0, 420.0), || scenes::NOW);
    settle(&mut runtime);
    let row = "commit:1111111aaaa";
    let high = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| one.key.as_deref() == Some(row));
        one.expect("the row").rect[1]
    };
    let x = runtime.find("pull-timeline-scroll").expect("the rows").0;
    runtime.wheel(x, 360.0, -240.0);
    settle(&mut runtime);
    assert!(runtime.find("pull-short").is_some(), "it is short");
    let left = high(&runtime);
    press(&mut runtime, "pull-tab-summary");
    assert!(runtime.find("pull-short").is_none());
    press(&mut runtime, "pull-tab-timeline");
    settle(&mut runtime);
    assert!(runtime.find("pull-short").is_some(), "it is short again");
    let back = high(&runtime);
    assert!((back - left).abs() < 1.0, "{back} {left}");
    // Scrolled to the top it is whole, as ever.
    runtime.wheel(x, 360.0, 900.0);
    settle(&mut runtime);
    assert!(runtime.find("pull-short").is_none());
}
