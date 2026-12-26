//! The Timeline tab of a pull request's page.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::pull_code::Tab;
use talia_native::pull_timeline_scenes;

use crate::pull_review::typed;
use crate::pulls::{asked, heard, press, says};
use crate::window::main_of;
use crate::{scene, settle};

#[test]
fn the_timeline_shows_the_life_of_the_request_newest_first_and_turns_round() {
    let mut runtime = scene("pull-timeline");
    let keys = |runtime: &_| {
        let rows = main_of(runtime).pull_timeline_rows().expect("rows");
        rows.iter().map(|row| row.key()).collect::<Vec<_>>()
    };
    let newest = [
        "commit:2222222bbbb",
        "review:r1",
        "thread:t1",
        "comments:11",
        "review-request:request:2026-12-20T11:00:00.000Z:bea",
        "commit:1111111aaaa",
        "opened:created",
    ];
    assert_eq!(keys(&runtime), newest);
    assert!(says(&runtime, "requested changes"));
    // Pushed to after the verdict.
    assert!(says(&runtime, "Changes requested earlier changes"));
    assert!(says(&runtime, "src/lamp.ts:4"));
    press(&mut runtime, "pull-timeline-order");
    let mut oldest = newest;
    oldest.reverse();
    assert_eq!(keys(&runtime), oldest);
}

#[test]
fn comments_open_from_their_line_and_a_conversation_is_resolved_there() {
    let mut runtime = scene("pull-timeline");
    for words in ["4 comments", "2 commits", "2 comments, 2 authors"] {
        assert!(says(&runtime, words), "{words}");
    }
    assert!(runtime.find("comment:11").is_none());
    press(&mut runtime, "pull-timeline-comments:comments:11");
    assert!(runtime.find("comment:11").is_some() && runtime.find("comment:12").is_some());
    press(&mut runtime, "pull-timeline-comments:comments:11");
    assert!(runtime.find("comment:11").is_none());
    press(&mut runtime, "pull-resolve:t1");
    let sent = asked(&runtime, "pullRequests.setThreadResolution");
    assert_eq!((sent.len(), &sent[0]["threadId"]), (1, &"t1".into()));
}

#[test]
fn what_came_since_the_last_look_stands_over_a_line() {
    let mut runtime = scene("pull-timeline");
    settle(&mut runtime);
    assert!(says(&runtime, "New since you looked"));
}

#[test]
fn a_review_text_opens_and_its_lines_lead_to_the_code() {
    let mut runtime = scene("pull-timeline");
    assert!(!says(&runtime, "Hide review text"));
    press(&mut runtime, "pull-timeline-toggle:review:r1");
    assert!(says(&runtime, "Hide review text"));
    press(&mut runtime, "pull-timeline-lines:r1");
    assert_eq!(main_of(&runtime).pull_tab(), Tab::Code);
}

#[test]
fn a_commit_row_reads_that_commit_on_the_code_tab() {
    let mut runtime = scene("pull-timeline");
    press(&mut runtime, "commit:1111111aaaa");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).pull_tab(), Tab::Code);
    let code = main_of(&runtime).pull_code().expect("the Code tab");
    assert_eq!(code.commit(), Some("1111111aaaa"));
}

fn read(runtime: &mut Runtime<App>, detail: &Value, activity: &Value) {
    runtime.state.main_mut().expect("main").refresh_pull();
    settle(runtime);
    heard(runtime, "pullRequests.invalidate", Value::Null);
    heard(runtime, "pullRequests.detail", detail.clone());
    heard(runtime, "pullRequests.activity", activity.clone());
}

#[test]
fn what_is_read_stays_put_when_something_newer_arrives_above_it() {
    let mut runtime = scene("pull-timeline");
    runtime.set_viewport((1360.0, 480.0), 1.0);
    settle(&mut runtime);
    let height = |runtime: &Runtime<App>| {
        runtime
            .find("pull-timeline-toggle:review:r1")
            .expect("a row")
            .1
    };
    let before = height(&runtime);
    runtime.wheel(1100.0, 400.0, -30.0);
    settle(&mut runtime);
    let read_at = height(&runtime);
    assert!(before - read_at > 1.0, "{before} {read_at}");
    let mut more = pull_timeline_scenes::talked();
    let threads = more["reviewThreads"].as_array_mut().expect("threads");
    threads.push(
        json!({"id": "t9", "path": "src/lamp.ts", "line": 9, "isResolved": false,
        "comments": [{"id": "c9", "author": {"login": "cal"}, "body": "And this?",
            "createdAt": "2026-12-24T10:00:00.000Z"}]}),
    );
    read(&mut runtime, &pull_timeline_scenes::detail(), &more);
    let keys = main_of(&runtime).pull_timeline_rows().expect("rows");
    assert_eq!(keys[0].key(), "thread:t9");
    let now = height(&runtime);
    assert!((now - read_at).abs() < 1.0, "{read_at} {now}");
}

/// Few rows show their comments; one more must not fold away or move the field being written in.
#[test]
fn a_comment_being_rewritten_stays_when_more_is_said() {
    let mut runtime = scene("pull-timeline");
    let mut detail = pull_timeline_scenes::detail();
    detail["capabilities"]["edit"] = json!({"changeRequest": false, "comment": true});
    let all = pull_timeline_scenes::talked();
    let mut few = all.clone();
    for list in ["commits", "reviewRequests", "reviewThreads"] {
        few[list] = json!([]);
    }
    let mut one = all["comments"][1].clone();
    one["canEdit"] = true.into();
    few["comments"] = json!([one]);
    read(&mut runtime, &detail, &few);
    let main = runtime.state.main_mut().expect("main");
    main.rewrite_pull_comment("11", "Tried it at the pier.");
    settle(&mut runtime);
    typed(&mut runtime, "pull-comment-edit", "Once");
    let mut more = all;
    more["comments"][1]["canEdit"] = true.into();
    read(&mut runtime, &detail, &more);
    for letter in " more".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    let words = main_of(&runtime).pull_rewriting().expect("the field").1;
    assert!(words.text.contains("Once more"), "{}", &*words.text);
    assert!(runtime.find("pull-comment-edit").is_some());
}

#[test]
fn turned_round_the_timeline_is_read_from_its_start() {
    let mut runtime = scene("pull-timeline");
    runtime.set_viewport((1360.0, 480.0), 1.0);
    settle(&mut runtime);
    // How far the rows stand below the top of what scrolls them.
    let down = |runtime: &Runtime<App>| {
        let shown = runtime.elements();
        let top = |key: &str| {
            let mut shown = shown.iter();
            let found = shown.find(|one| one.key.as_deref() == Some(key));
            found.expect("the timeline").rect[1]
        };
        top("pull-timeline-rows") - top("pull-timeline-scroll")
    };
    let start = down(&runtime);
    for _ in 0..2 {
        runtime.wheel(1100.0, 400.0, -400.0);
        settle(&mut runtime);
        assert!(start - down(&runtime) > 1.0, "it does not scroll");
        press(&mut runtime, "pull-timeline-order");
        settle(&mut runtime);
        assert!((down(&runtime) - start).abs() < 1.0);
    }
}
