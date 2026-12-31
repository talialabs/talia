//! What stands in one row does not lie over its neighbour, does not leave the row, and does not
//! ask for more notice than it should.

use rune::{Color, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::pull_branch_scenes::behind;
use talia_native::scenes::NOW;

use crate::pull_branch::{pass, reach, read, sent, timed};
use crate::pulls::says;
use crate::{scene, scene_in, settle};

const WIDE: (f32, f32) = (1200.0, 800.0);
const NARROW: (f32, f32) = (400.0, 860.0);

fn sized(name: &str, size: (f32, f32)) -> Runtime<App> {
    scene_in(name, size, || NOW)
}

fn keyed(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
        .rect
}

/// The words drawn in what has this key, from the left: their places, and whether they are cut.
fn words_in(runtime: &Runtime<App>, key: &str) -> Vec<(String, [f32; 4], bool)> {
    let inside = format!("/{key}/");
    let mut words: Vec<_> = { runtime.elements().into_iter() }
        .filter(|one| one.path.contains(&inside) && one.role == "text")
        .filter_map(|one| {
            let words = one.text.filter(|words| !words.is_empty())?;
            Some((words, one.rect, one.text_cut))
        })
        .collect();
    words.sort_by(|one, other| one.1[0].total_cmp(&other.1[0]));
    assert!(!words.is_empty(), "nothing is said in {key}");
    words
}

/// Each of the words ends before the next begins, and all of them inside the row.
fn apart(runtime: &Runtime<App>, key: &str) -> Vec<(String, [f32; 4], bool)> {
    let (row, words) = (keyed(runtime, key), words_in(runtime, key));
    for pair in words.windows(2) {
        let end = pair[0].1[0] + pair[0].1[2];
        assert!(end <= pair[1].1[0] + 0.5, "one over the other: {pair:?}");
    }
    let last = words.last().expect("words").1;
    assert!(last[0] + last[2] <= row[0] + row[2] + 0.5, "{words:?}");
    words
}

#[test]
fn a_step_of_hours_leaves_its_state_readable() {
    let named = |name: &str| {
        let mut run = talia_native::workflows_scenes::ship();
        let last = &mut run["steps"][3];
        last["name"] = name.into();
        // Ten days ago, as a run that was left.
        last["startedAt"] = "2020-01-01T00:00:00.000Z".into();
        run
    };
    let long = "look-over-all-that-changed-in-the-catalogue-of-lamps";
    for size in [WIDE, NARROW] {
        for name in ["review", long] {
            let mut runtime = sized("workflows", size);
            runtime.update(|app, _| {
                let run = named(name);
                talia_native::workflows_scenes::page(app, false, Some(("r-ship", run)));
            });
            settle(&mut runtime);
            if size == NARROW && runtime.find("workflow-row-r-ship").is_some() {
                runtime.click("workflow-row-r-ship");
                settle(&mut runtime);
            }
            let said = apart(&runtime, &format!("workflow-step:{name}"));
            let of = |words: &str| said.iter().find(|one| one.0.contains(words));
            let state = of("working").expect("its state");
            assert!(!state.2, "the state is whole: {said:?}");
            let time = said
                .iter()
                .find(|one| one.0.ends_with('s') && one.0.contains("h "));
            assert!(!time.expect("its time").2, "the time is whole: {said:?}");
        }
    }
}

#[test]
fn what_a_step_came_to_gives_way_before_its_name() {
    for size in [WIDE, NARROW] {
        let mut runtime = sized("workflows", size);
        if runtime.find("workflow-step:fix-links").is_none() {
            runtime.click("workflow-row-r-ship");
            settle(&mut runtime);
        }
        let said = apart(&runtime, "workflow-step:fix-links");
        let of = |words: &str| said.iter().find(|one| one.0.contains(words)).expect("said");
        assert!(!of("fix-links").2 && of("Two links").2, "{said:?}");
        // All of the row is said, not its name alone.
        assert!(says(&runtime, "review, working, "));
        assert!(says(&runtime, "build, pages: 12"));
    }
}

/// `scene` with its item `id` a question that waits.
fn asking(name: &str, size: (f32, f32), id: &str, question: &str) -> Runtime<App> {
    use std::sync::Arc;
    use talia_native_client::requests::{Asked, Reply, Waiting};
    let mut runtime = sized(name, size);
    let main = runtime.state.main_mut().expect("main");
    let mut view = main.view.clone();
    let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
    let mut items = thread.items.to_vec();
    let item = items.iter_mut().find(|item| item.id == id);
    Arc::make_mut(item.expect("the item")).kind =
        talia_native_client::thread::Kind::Question(Asked {
            request: "asks".into(),
            questions: vec![talia_native_client::wire::Question {
                id: "one".into(),
                question: question.into(),
                ..Default::default()
            }],
            message: false,
            given: Vec::new(),
            files: Vec::new(),
            waiting: Waiting {
                pending: true,
                reply: Reply::Live,
                ..Waiting::default()
            },
        });
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
    settle(&mut runtime);
    runtime
}

/// In the thread, on the line of the running turn and in the pill.
#[test]
fn a_question_loses_no_word_and_shows_no_sign() {
    for (question, words) in [
        ("Shall it **start**?", "Shall it start?"),
        ("Use <div> or Vec<T>?", "Use <div> or Vec<T>?"),
        (
            "src/*.rs and tests/*.rs, 2*3*4?",
            "src/*.rs and tests/*.rs, 2*3*4?",
        ),
        ("Is __init__.py **whole**?", "Is __init__.py whole?"),
    ] {
        let runtime = asking("fold-approval", (1200.0, 2_000.0), "publish", question);
        for (place, says) in [
            ("/question-waits", format!("Question waiting: {words}")),
            (
                "/trouble",
                format!("{words}. Answer over the message field"),
            ),
        ] {
            let label = { runtime.elements().into_iter() }
                .find(|one| !one.exiting && one.path.ends_with(place))
                .and_then(|one| one.label);
            assert_eq!(label.as_deref(), Some(&*says), "{place}");
        }
        let pill: String = { runtime.elements().into_iter() }
            .filter(|one| one.path.contains("/question-text"))
            .filter_map(|one| one.text)
            .collect();
        assert_eq!(pill, words, "in the pill");
    }
}

#[test]
fn the_list_of_machines_holds_what_auto_balance_does() {
    for size in [WIDE, NARROW] {
        let runtime = sized("spread-menu", size);
        let said = apart(&runtime, "run-on:auto");
        assert!(said.iter().all(|one| !one.2), "all of it is read: {said:?}");
        let tick = { runtime.elements().into_iter() }
            .filter(|one| one.path.contains("/run-on:auto/"))
            .map(|one| one.rect)
            .max_by(|one, other| one[0].total_cmp(&other[0]))
            .expect("the tick");
        let last = said.last().expect("words").1;
        assert!(last[0] + last[2] <= tick[0], "under the tick: {said:?}");
        let (row, list) = (
            keyed(&runtime, "run-on:auto"),
            keyed(&runtime, "draft-menu"),
        );
        assert!(tick[0] + tick[2] <= row[0] + row[2]);
        assert!(list[0] >= 0.0 && list[0] + list[2] <= size.0, "{list:?}");
    }
}

#[test]
fn a_question_in_the_thread_shows_no_signs_of_markdown() {
    use talia_native_client::requests::{Asked, Reply, Waiting};
    for size in [WIDE, NARROW] {
        let runtime = sized("question", size);
        assert!(says(
            &runtime,
            "Below which visibility should the signal start?"
        ));
        assert!(!says(&runtime, "**"), "neither seen nor read aloud");
    }
    // Answered, whether the questions are known or only what was given.
    let asked = |questions, given| Asked {
        request: "which".into(),
        questions,
        message: false,
        given,
        files: Vec::new(),
        waiting: Waiting {
            pending: false,
            reply: Reply::Live,
            ..Waiting::default()
        },
    };
    let question = talia_native_client::wire::Question {
        question: "Keep `lamp.rs`,\nor the **new** one?".into(),
        ..Default::default()
    };
    let words = "Keep lamp.rs, or the new one?";
    let known = asked(vec![question.clone()], Vec::new());
    assert_eq!(talia_native::ask::told(&known).0, words);
    let given = asked(Vec::new(), vec![(question.question, "**No**".into())]);
    // The answer is the person's own words.
    let told = talia_native::ask::told(&given);
    assert_eq!(told, (words.to_owned(), "**No**".to_owned()));
}

#[test]
fn the_rows_of_the_secret_providers_have_no_main_button() {
    let mut runtime = scene("settings-secrets");
    let fill = |runtime: &Runtime<App>, key: &str| -> Color {
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| one.key.as_deref() == Some(key));
        one.unwrap_or_else(|| panic!("no {key}")).fill
    };
    for key in [
        "secret-edit-work",
        "secret-remove-work",
        "secret-remove-cellar",
    ] {
        assert!(fill(&runtime, key).a < 0.01, "{key}");
    }
    // One press asks, and the keyboard is on what removes nothing.
    runtime.click("secret-remove-work");
    settle(&mut runtime);
    assert!(runtime.find("secret-remove-yes").is_some());
    let focused = { runtime.elements().into_iter() }.find(|one| one.focused);
    let focused = focused.and_then(|one| one.key);
    assert_eq!(focused.as_deref(), Some("secret-remove-no"));
}

fn may(state: &str, actions: Value) -> Value {
    let mut detail = behind();
    detail["state"] = state.into();
    for who in ["capabilities", "viewerPermissions"] {
        detail[who]["actions"] = actions.clone();
    }
    detail["capabilities"]["deleteBranch"] = true.into();
    detail
}

fn shows(size: (f32, f32), detail: Value) -> Runtime<App> {
    let mut runtime = timed("pull-branch");
    runtime.set_viewport(size, 1.0);
    settle(&mut runtime);
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, detail);
    runtime
}

#[test]
fn close_stands_beside_the_other_actions_and_begins_where_the_cards_do() {
    for size in [WIDE, NARROW] {
        let runtime = shows(size, may("open", json!(["close"])));
        let (link, close) = (
            keyed(&runtime, "pull-copy-link"),
            keyed(&runtime, "pull-do:close"),
        );
        assert_eq!(link[1], close[1], "one line: {link:?} {close:?}");
        let words = words_in(&runtime, "pull-more-row");
        let card = keyed(&runtime, "pull-description");
        assert!((words[0].1[0] - card[0]).abs() < 1.5, "{words:?} {card:?}");
        // Not in the middle of the room for its question.
        assert!(words[1].1[0] - close[0] < 12.0, "{words:?} {close:?}");
    }
    let runtime = shows(WIDE, may("merged", json!(["revert", "delete-branch"])));
    let line = keyed(&runtime, "pull-copy-link")[1];
    for key in ["pull-do:revert", "pull-do:delete-branch"] {
        assert_eq!(keyed(&runtime, key)[1], line, "{key}");
    }
}

/// The room for the question is that of the font that is set.
#[test]
fn a_wide_font_makes_no_button_grow_when_it_asks() {
    for (key, value) in [
        ("fontFamilySans", json!("Liberation Mono, ui-monospace")),
        ("fontSizeInterface", json!(20)),
    ] {
        for asks in ["pull-do:revert", "pull-do:delete-branch"] {
            let mut runtime = shows(WIDE, may("merged", json!(["revert", "delete-branch"])));
            runtime.state.set_look(key, value.clone());
            settle(&mut runtime);
            let before = keyed(&runtime, asks);
            reach(&mut runtime, asks);
            assert!(says(&runtime, "Confirm "));
            let now = keyed(&runtime, asks);
            assert!(
                (now[2] - before[2]).abs() < 0.1,
                "{key}: {before:?} {now:?}"
            );
            assert!(words_in(&runtime, asks).iter().all(|one| !one.2));
        }
    }
}

/// The question comes where the press was, nothing beside it moves, and all of it is read.
#[test]
fn a_question_of_an_action_moves_no_button() {
    let every = ["pull-copy-link", "pull-do:revert", "pull-do:delete-branch"];
    for size in [WIDE, NARROW] {
        for (key, asks) in [
            ("pull-do:revert", "Confirm revert?"),
            ("pull-do:delete-branch", "Confirm delete branch?"),
        ] {
            let mut runtime = shows(size, may("merged", json!(["revert", "delete-branch"])));
            let places = |runtime: &Runtime<App>| {
                let top = keyed(runtime, "pull-more-row");
                every.map(|key| {
                    let at = keyed(runtime, key);
                    [at[0] - top[0], at[1] - top[1], at[2], at[3]]
                })
            };
            let before = places(&runtime);
            runtime.click(key);
            settle(&mut runtime);
            assert!(says(&runtime, asks));
            assert_eq!(places(&runtime), before, "{key}");
            let said = words_in(&runtime, key);
            assert!(said.iter().all(|one| !one.2), "{said:?}");
            assert!(sent(&runtime).is_empty());
        }
    }
    // A second press right after the first closes nothing.
    let mut runtime = shows(WIDE, may("open", json!(["close"])));
    reach(&mut runtime, "pull-do:close");
    pass(&mut runtime, 200);
    reach(&mut runtime, "pull-do:close");
    assert!(sent(&runtime).is_empty());
}
