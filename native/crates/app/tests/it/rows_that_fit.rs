//! What stands in one row does not lie over its neighbour, does not leave the row, and does not
//! ask for more notice than it should.

use rune::{Color, Runtime};
use rune_kit::{ButtonSkin, ButtonVariant};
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

/// None of the words lies over another, on a line or under it, and all of them are inside the row.
fn apart(runtime: &Runtime<App>, key: &str) -> Vec<(String, [f32; 4], bool)> {
    let (row, words) = (keyed(runtime, key), words_in(runtime, key));
    for (index, (one, at, _)) in words.iter().enumerate() {
        for (other, there, _) in &words[index + 1..] {
            let over = |axis: usize| {
                at[axis] + at[axis + 2] > there[axis] + 0.5
                    && there[axis] + there[axis + 2] > at[axis] + 0.5
            };
            assert!(!(over(0) && over(1)), "{one:?} over {other:?}: {words:?}");
        }
        for axis in [0, 1] {
            assert!(at[axis] >= row[axis] - 0.5, "{one:?} in {row:?}: {words:?}");
            let (end, last) = (at[axis] + at[axis + 2], row[axis] + row[axis + 2]);
            assert!(end <= last + 0.5, "{one:?} in {row:?}: {words:?}");
        }
    }
    words
}

/// A narrow page shows the list of runs until one is pressed.
fn open_run(runtime: &mut Runtime<App>, size: (f32, f32)) {
    if size == NARROW {
        runtime.click("workflow-row-run:r-ship");
        settle(runtime);
    }
}

#[test]
fn a_step_of_hours_leaves_its_state_readable() {
    let named = |name: &str| {
        let mut run = talia_native::workflows_scenes::ship();
        let last = &mut run["steps"][3];
        last["name"] = name.into();
        // Ten days before the scenes' `NOW`, as a run that was left: a time with each of its parts.
        last["startedAt"] = "2026-12-11T05:32:10.000Z".into();
        run
    };
    let long = "look-over-all-that-changed-in-the-catalogue-of-lamps";
    // The last with the list of threads open beside it, which leaves the row 144 points.
    for (size, list) in [(WIDE, true), (NARROW, false), (NARROW, true)] {
        for name in ["review", long] {
            let mut runtime = sized("workflows", size);
            runtime.update(|app, _| {
                let run = named(name);
                talia_native::workflows_scenes::page(app, false, Some(("r-ship", run)));
            });
            settle(&mut runtime);
            if !list {
                runtime.click("hide-sidebar");
                settle(&mut runtime);
            }
            open_run(&mut runtime, size);
            let said = apart(&runtime, &format!("workflow-step:{name}"));
            let of = |words: &str| said.iter().find(|one| one.0.contains(words));
            let called = of(name).expect("its name");
            assert!(!called.2 || called.1[2] >= 80.0, "a name to read: {said:?}");
            let state = of("working").expect("its state");
            assert!(!state.2, "the state is whole: {said:?}");
            let time = of("246h 27m 50s").unwrap_or_else(|| panic!("its time: {said:?}"));
            assert!(!time.2, "the time is whole: {said:?}");
        }
    }
}

#[test]
fn what_a_step_came_to_gives_way_before_its_name() {
    for size in [WIDE, NARROW] {
        let mut runtime = sized("workflows", size);
        open_run(&mut runtime, size);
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
    let look = runtime.state.look(false);
    let of = |kind| ButtonSkin::for_variant(&look.kit, kind).fill;
    let (grey, main) = (of(ButtonVariant::Neutral), of(ButtonVariant::Contrast));
    assert_ne!(grey, main);
    for key in [
        "secret-edit-work",
        "secret-remove-work",
        "secret-remove-cellar",
    ] {
        assert_eq!(fill(&runtime, key), grey, "{key}");
    }
    // One press asks, and the keyboard is on what removes nothing.
    runtime.click("secret-remove-work");
    settle(&mut runtime);
    assert!(runtime.find("secret-remove-yes").is_some());
    let focused = { runtime.elements().into_iter() }.find(|one| one.focused);
    let focused = focused.and_then(|one| one.key);
    assert_eq!(focused.as_deref(), Some("secret-remove-no"));
}

/// An override for one owner has an account and a button to remove it. Both stay in the window, and
/// where there is room the account is beside the words.
#[test]
fn an_account_override_and_its_button_stay_in_the_window() {
    for size in [WIDE, NARROW] {
        let runtime = sized("source-control-accounts", size);
        let all = runtime.elements();
        let starts = |with: &str| {
            let mut keyed = all.iter();
            let one = keyed.find(|one| one.key.as_deref().is_some_and(|key| key.starts_with(with)));
            one.unwrap_or_else(|| panic!("no {with}")).rect
        };
        let (card, account) = (starts("account-rules"), starts("rule:"));
        let remove = starts("drop:");
        assert!(
            account[0] + account[2] < remove[0],
            "{account:?} {remove:?}"
        );
        let right = card[0] + card[2];
        assert!(
            remove[0] + remove[2] <= right,
            "{size:?}: {remove:?} {card:?}"
        );
        assert!(right <= size.0, "{card:?}");
    }
}

/// A long name takes more lines or is cut: it is not drawn over the buttons of its row, leaves the
/// window nowhere, and is not squeezed to a letter.
#[test]
fn a_long_name_leaves_the_buttons_of_its_row_alone() {
    for (scene, row, button) in [
        (
            "settings-secrets-long",
            "secret-provider-work",
            "secret-edit-work",
        ),
        (
            "settings-secrets-long",
            "secret-provider-personal",
            "secret-edit-personal",
        ),
        (
            "settings-devices-long",
            "device-source-attic",
            "device-edit-attic",
        ),
        (
            "settings-devices-long",
            "device-source-barn",
            "device-edit-barn",
        ),
        (
            "settings-tools-long",
            "mcp-the-long-forgotten-lighthouse-keepers-documents",
            "mcp-check",
        ),
    ] {
        for size in [WIDE, NARROW] {
            let runtime = sized(scene, size);
            let (row_at, button) = (keyed(&runtime, row), keyed(&runtime, button));
            let right = row_at[0] + row_at[2];
            let words = words_in(&runtime, row);
            let named = |words: &str| words.to_lowercase().starts_with("the");
            let (_, name, _) = { words.iter() }
                .find(|(words, ..)| named(words))
                .unwrap_or_else(|| panic!("{row}: {words:?}"));
            assert!(name[2] > 90.0, "{row} in {size:?}: {name:?}");
            assert!(name[0] + name[2] <= right, "{row} in {size:?}: {name:?}");
            assert!(
                button[0] + button[2] <= right,
                "{row} in {size:?}: {button:?}"
            );
            let beside = name[0] + name[2] <= button[0];
            let over = name[1] + name[3] <= button[1];
            assert!(beside || over, "{row} in {size:?}: {name:?} {button:?}");
        }
    }
}

/// What opens the other addresses stands in one line with the address and its button, or over them.
#[test]
fn the_button_for_more_addresses_is_in_line_with_the_address() {
    let middle = |at: [f32; 4]| at[1] + at[3] / 2.0;
    let of = |size| {
        let runtime = sized("access-network", size);
        ["more-addresses", "well", "copy-address"].map(|key| keyed(&runtime, key))
    };
    let [more, well, copy] = of((1200.0, 1500.0));
    assert!(
        (middle(more) - middle(copy)).abs() < 1.0,
        "{more:?} {copy:?}"
    );
    assert!(
        (middle(well) - middle(copy)).abs() < 1.0,
        "{well:?} {copy:?}"
    );
    let [more, well, copy] = of((400.0, 1500.0));
    assert!(more[1] + more[3] <= copy[1], "{more:?} {copy:?}");
    assert!(
        (middle(well) - middle(copy)).abs() < 1.0,
        "{well:?} {copy:?}"
    );
    assert!(copy[0] + copy[2] <= 400.0, "{copy:?}");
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

/// The runs of the list, each with its words: the name, its state and its age.
fn runs(runtime: &Runtime<App>) -> Vec<Vec<(String, [f32; 4], bool)>> {
    ["ship", "release", "nightly", "triage", "docs"]
        .map(|run| apart(runtime, &format!("workflow-row-run:r-{run}")))
        .into()
}

#[test]
fn a_run_is_called_by_its_whole_name_where_there_is_room() {
    for size in [WIDE, NARROW] {
        let runtime = sized("workflows", size);
        for said in runs(&runtime) {
            let [name, state, age] = &said[..] else {
                panic!("a name, a state and an age: {said:?}");
            };
            assert!(!state.2 && !age.2, "{said:?}");
            if size == WIDE {
                assert!(!name.2, "the whole name: {said:?}");
            } else {
                assert!(!name.2 || name.1[2] >= 90.0, "a name to read: {said:?}");
            }
        }
    }
    // A wide page gives some of its room to the list.
    let long = "Look over all that changed in the catalogue of lamps";
    let mut runtime = sized("workflows", (1800.0, 800.0));
    let mut list = talia_native::workflows_scenes::list();
    for run in list["runs"].as_array_mut().expect("runs") {
        run["title"] = long.into();
    }
    runtime.update(|app, _| {
        app.main_mut().expect("main").set_workflows(&[list]);
    });
    settle(&mut runtime);
    for said in runs(&runtime) {
        assert!(said[0].0 == long && !said[0].2, "{said:?}");
    }
}

#[test]
fn what_a_step_left_is_called_by_its_whole_name() {
    let whole = |runtime: &Runtime<App>, words: &str| {
        let found: Vec<_> = { runtime.elements().into_iter() }
            .filter(|one| one.text.as_deref() == Some(words))
            .map(|one| (one.rect, one.text_cut))
            .collect();
        assert!(!found.is_empty(), "{words} is not said");
        assert!(found.iter().all(|one| !one.1), "{words}: {found:?}");
    };
    // Under a question: the steps that the run went through.
    let mut runtime = sized("workflows-question", WIDE);
    let mut run = talia_native::workflows_scenes::release();
    run["steps"][0]["name"] = "notes-of-the-release".into();
    runtime.update(|app, _| app.main_mut().expect("main").set_workflow_detail(&run));
    settle(&mut runtime);
    whole(&runtime, "notes-of-the-release");
    // In a run: the names of a step's values.
    let mut runtime = sized("workflows", WIDE);
    let mut run = talia_native::workflows_scenes::ship();
    run["steps"][1]["result"] = json!({"pagesOfTheCatalogue": 12, "warnings": 0});
    runtime.update(|app, _| app.main_mut().expect("main").set_workflow_detail(&run));
    settle(&mut runtime);
    runtime.click("workflow-step:build");
    settle(&mut runtime);
    whole(&runtime, "pagesOfTheCatalogue");
}

/// The page of workflows is as wide as this, beside the list of threads.
fn page_of(name: &str, wide: f32) -> Runtime<App> {
    let runtime = sized(name, (1200.0, 800.0));
    let beside = 1200.0 - keyed(&runtime, "workflows-columns")[2];
    let runtime = sized(name, (wide + beside, 800.0));
    assert!((keyed(&runtime, "workflows-columns")[2] - wide).abs() < 1.0);
    runtime
}

#[test]
fn a_long_name_leaves_room_for_what_is_said_of_it() {
    let words = |runtime: &Runtime<App>, inside: &str, words: &str| {
        { runtime.elements().into_iter() }
            .find(|one| one.path.contains(inside) && one.text.as_deref() == Some(words))
            .unwrap_or_else(|| panic!("{words} is not in {inside}"))
            .rect
    };
    // What each had before the names could grow, or 180.
    for (wide, under_question, in_card) in [
        (724.0, 150.0, 130.0),
        (800.0, 178.0, 178.0),
        (1104.0, 178.0, 178.0),
    ] {
        let mut runtime = page_of("workflows-question", wide);
        let mut run = talia_native::workflows_scenes::release();
        let name = "notes-of-the-release-of-the-foghorn";
        run["steps"][0]["name"] = name.into();
        runtime.update(|app, _| app.main_mut().expect("main").set_workflow_detail(&run));
        settle(&mut runtime);
        let (called, came) = (
            words(&runtime, "/workflow-evidence/", name),
            words(&runtime, "/workflow-evidence/", "3 fixes"),
        );
        assert!(called[2] >= 95.0, "{wide}: {called:?}");
        assert!(came[2] >= under_question, "{wide}: {came:?}");
        assert!(
            called[0] + called[2] <= came[0],
            "{wide}: {called:?} {came:?}"
        );

        let mut runtime = page_of("workflows", wide);
        let mut run = talia_native::workflows_scenes::ship();
        let (label, value) = (
            "pagesOfTheCatalogueOfTheLampsHere",
            "All of its pages were looked at, and none of them has a lamp that is not sold.",
        );
        run["steps"][1]["result"] = json!({label: value, "warnings": 0});
        runtime.update(|app, _| app.main_mut().expect("main").set_workflow_detail(&run));
        settle(&mut runtime);
        runtime.click("workflow-step:build");
        settle(&mut runtime);
        let (called, came) = (
            words(&runtime, "/workflow-card/", label),
            words(&runtime, "/workflow-card/", value),
        );
        assert!(called[2] >= 95.0, "{wide}: {called:?}");
        assert!(came[2] >= in_card, "{wide}: {came:?}");
        assert!(
            called[0] + called[2] <= came[0],
            "{wide}: {called:?} {came:?}"
        );
    }
}

#[test]
fn a_step_without_a_remark_has_the_room_of_its_line() {
    let mut runtime = sized("workflows", WIDE);
    let mut run = talia_native::workflows_scenes::ship();
    let name = "look-over-all-of-the-lamp-prices";
    run["steps"][1]["name"] = name.into();
    run["steps"][1]["result"] = Value::Null;
    runtime.update(|app, _| app.main_mut().expect("main").set_workflow_detail(&run));
    settle(&mut runtime);
    let said = apart(&runtime, &format!("workflow-step:{name}"));
    let called = { said.iter() }.find(|one| one.0 == name).expect("its name");
    assert!(!called.2 && called.1[2] > 200.0, "{said:?}");
}

#[test]
fn a_run_that_goes_on_moves_no_name_and_a_long_state_is_said_in_its_hint() {
    let mut runtime = sized("workflows", WIDE);
    let mut on = |step: &str| {
        let mut list = talia_native::workflows_scenes::list();
        list["runs"][0]["progress"]["step"]["name"] = step.into();
        runtime.update(|app, _| app.main_mut().expect("main").set_workflows(&[list]));
        settle(&mut runtime);
        let hint = { runtime.elements().into_iter() }
            .find(|one| one.text.as_deref() == Some(step))
            .and_then(|one| one.help);
        let states: Vec<f32> = runs(&runtime).iter().map(|said| said[1].1[0]).collect();
        (states, hint.filter(|hint| !hint.is_empty()))
    };
    let long = "wait for the harbour master and the pilot";
    let (wide, hint) = on(long);
    assert_eq!(hint.as_deref(), Some(long));
    let (after, hint) = on("review");
    assert_eq!(after, wide, "nothing moves back");
    assert_eq!(hint, None);
}
