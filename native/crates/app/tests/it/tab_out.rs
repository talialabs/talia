//! A list or a card over the page is closed as soon as Tab takes the keyboard out of it, so that
//! nothing behind it, such as an "Approve", is pressed unseen (row 421).

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native::pull_review_scenes::{edit_detail, talk_activity};
use talia_native::{SIZE, diff_scenes, issues_scenes, scenes};

use crate::commits::{on_main, status};
use crate::{scene_in, settle};

const LOW: (f32, f32) = (1000.0, 560.0);
const NARROW: (f32, f32) = (900.0, SIZE.1);

fn tab(runtime: &mut Runtime<App>, back: bool) {
    let mods = Mods {
        shift: back,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Tab,
        mods,
    });
    settle(runtime);
}

fn held(runtime: &Runtime<App>) -> String {
    let held = runtime.elements().into_iter().find(|one| one.focused);
    held.map(|one| one.path).unwrap_or_default()
}

/// Where the list or card with this key is drawn.
fn open(runtime: &Runtime<App>, list: &str) -> Option<String> {
    { runtime.elements().into_iter() }
        .find(|one| !one.exiting && one.key.as_deref() == Some(list))
        .map(|one| one.path)
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

/// Tabs until the list is closed. What went wrong, and how many places in the list were reached.
fn walk(
    runtime: &mut Runtime<App>,
    opener: &str,
    list: &str,
    back: bool,
) -> (Option<String>, usize) {
    let mut inside = Vec::new();
    let mut note = |runtime: &Runtime<App>, at: &str| {
        let held = held(runtime);
        // The list of warnings has the keyboard itself.
        let within = held == at || held.starts_with(&format!("{at}/"));
        if within && !inside.contains(&held) {
            inside.push(held.clone());
        }
        let own = { runtime.elements().into_iter() }
            .any(|one| one.focused && one.key.as_deref() == Some(opener));
        (!within && !own && !held.is_empty()).then_some(held)
    };
    let mut wrong = None;
    for tabs in 0..80 {
        let Some(at) = open(runtime, list) else {
            return (wrong, inside.len());
        };
        if let Some(behind) = note(runtime, &at) {
            wrong = Some(format!("after {tabs} Tab at {behind} with {list} open"));
            break;
        }
        tab(runtime, back);
    }
    (wrong.or(Some(format!("{list} never closed"))), inside.len())
}

const LINK: &str = "https://github.com/harbour/lighthouse/pull/44";

/// The scene, with a pull request's page beside the thread in "links".
fn at(scene: &str, size: (f32, f32)) -> Runtime<App> {
    let mut runtime = scene_in(scene, size, || scenes::NOW);
    if scene == "links" {
        click(&mut runtime, LINK);
        let main = runtime.state.main_mut().expect("a screen");
        issues_scenes::answer(main, "pullRequests.detail", Ok(edit_detail()));
        issues_scenes::answer(main, "pullRequests.activity", Ok(talk_activity()));
        settle(&mut runtime);
    }
    runtime
}

/// The scene, its size, what is pressed first, the button and what it opens.
type Case = (
    &'static str,
    (f32, f32),
    &'static [&'static str],
    &'static str,
    &'static str,
);

const CASES: [Case; 17] = [
    ("approval", LOW, &[], "model", "menu"),
    ("approval", LOW, &[], "access", "menu"),
    ("queue", NARROW, &[], "details-toggle", "details"),
    (
        "events-running",
        SIZE,
        &[],
        "turn-warnings",
        "turn-warnings-list",
    ),
    ("start-modes", SIZE, &["env-mode"], "env-mode", "draft-menu"),
    ("links", SIZE, &[], "pull-labels", "pick-menu"),
    ("links", SIZE, &[], "pull-methods", "pull-methods-menu"),
    ("pulls", SIZE, &[], "pull-filters", "pull-menu"),
    ("pulls", SIZE, &[], "pull-sort", "pull-menu"),
    // Its checks are on their way: there is nothing in it but words.
    (
        "pulls",
        SIZE,
        &[],
        "pull-checks-of:github.com:Harbour/Lighthouse#40",
        "pull-menu",
    ),
    ("pulls", SIZE, &[], "saved-views", "views-menu"),
    ("issues", SIZE, &[], "issue-filters", "issue-menu"),
    ("issues", SIZE, &[], "saved-views", "views-menu"),
    ("queue", SIZE, &["changes"], "diff-scope", "diff-menu"),
    ("git", SIZE, &[], "git-options", "git-menu"),
    ("actions", SIZE, &[], "actions", "actions-list"),
    ("plan", SIZE, &[], "plan-menu:proposed", "plan-actions"),
];

#[test]
fn tab_out_of_a_list_or_a_card_closes_it() {
    let mut wrong = Vec::new();
    for (scene, size, first, opener, list) in CASES {
        for back in [false, true] {
            let case = format!("{scene}: {opener}, back: {back}");
            let mut runtime = at(scene, size);
            for key in first {
                click(&mut runtime, key);
            }
            if open(&runtime, list).is_none() {
                let Some((x, y)) = runtime.find(opener) else {
                    wrong.push(format!("{case}: no {opener}"));
                    continue;
                };
                if scene == "links" && !(100.0..750.0).contains(&y) {
                    runtime.wheel(x, 450.0, 450.0 - y);
                    settle(&mut runtime);
                }
                click(&mut runtime, opener);
            }
            if open(&runtime, list).is_none() {
                wrong.push(format!("{case}: no {list}"));
                continue;
            }
            let start = held(&runtime);
            let (behind, inside) = walk(&mut runtime, opener, list, back);
            println!("TAB {case}: from {start}, {inside} places in it, {behind:?}");
            if let Some(behind) = behind {
                wrong.push(format!("{case}: {behind}"));
                continue;
            }
            // Tab goes into it first.
            if !back && inside == 0 {
                wrong.push(format!("{case}: never in {list}"));
            }
            // Its button still opens it, and closes it with the keyboard in it.
            click(&mut runtime, opener);
            if open(&runtime, list).is_none() {
                wrong.push(format!("{case}: it does not open again"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The layer that closes an open list lies over its button too: the second press lands there.
#[test]
fn a_second_press_on_its_button_closes_a_list_and_leaves_the_keyboard_on_the_button() {
    let more: [Case; 9] = [
        ("pull-code", SIZE, &[], "pull-code-scope", "pull-code-menu"),
        ("pull-code", SIZE, &[], "pull-code-more", "pull-code-menu"),
        (
            "pull-checks-rows",
            SIZE,
            &[],
            "pull-methods",
            "pull-methods-menu",
        ),
        ("voice-settings", SIZE, &[], "voice-language", "voice-pick"),
        ("issues", SIZE, &[], "issue-sort", "issue-menu"),
        // Their list hangs on the line of facts, and not on them.
        ("issue", SIZE, &[], "issue-labels", "issue-menu"),
        ("issue", SIZE, &[], "issue-assignees", "issue-menu"),
        (
            "diff-base",
            SIZE,
            &["diff-base"],
            "diff-base",
            "diff-against-content",
        ),
        // Only a narrow panel has it.
        ("diff", (420.0, 800.0), &[], "diff-options", "diff-menu"),
    ];
    // Those of the message field give it the keyboard, and the card has rules of its own.
    let other = ["menu", "details", "draft-menu", "git-menu", "actions-list"];
    let mut wrong = Vec::new();
    for (scene, size, first, opener, list) in CASES.into_iter().chain(more) {
        if other.contains(&list) {
            continue;
        }
        let mut runtime = at(scene, size);
        for key in first {
            click(&mut runtime, key);
        }
        let case = format!("{scene}: {opener}");
        let Some((x, y)) = runtime.find(opener) else {
            wrong.push(format!("{case}: no {opener}"));
            continue;
        };
        if scene == "links" && !(100.0..750.0).contains(&y) {
            runtime.wheel(x, 450.0, 450.0 - y);
            settle(&mut runtime);
        }
        click(&mut runtime, opener);
        if open(&runtime, list).is_none() {
            wrong.push(format!("{case}: no {list}"));
            continue;
        }
        click(&mut runtime, opener);
        if open(&runtime, list).is_some() {
            wrong.push(format!("{case}: {list} is still there"));
            continue;
        }
        let elements = runtime.elements();
        let held = elements.iter().find(|one| one.focused);
        if held.and_then(|one| one.key.as_deref()) != Some(opener) {
            let at = held.map(|one| &one.path);
            wrong.push(format!("{case}: the keyboard is at {at:?}"));
            continue;
        }
        if held.is_some_and(|one| one.focus_visible) {
            wrong.push(format!("{case}: the mouse shows the ring"));
        }
        // So the next key does what the first press did.
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        if open(&runtime, list).is_none() {
            wrong.push(format!("{case}: Return does not open it again"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Row 404: in a split window the card lies over the panes, and what it opens is in none.
#[test]
fn a_field_that_opens_on_the_floating_card_of_a_split_window_takes_the_keyboard() {
    let mut wrong = Vec::new();
    for (scene, opener, field) in [
        ("tools", "add-first-action", "action-name"),
        ("git", "details-floating/branch", "ref-search"),
    ] {
        for split in [false, true] {
            let mut runtime = scene_in(scene, NARROW, || scenes::NOW);
            let main = runtime.state.main_mut().expect("a screen");
            if split {
                let pane = main.pane();
                main.open_beside("t3", talia_native_client::tabs::Direction::Right);
                main.focus_pane(pane);
            }
            settle(&mut runtime);
            if open(&runtime, "details-floating").is_none() {
                runtime.state.main_mut().expect("a screen").toggle_card();
                settle(&mut runtime);
            }
            let card = open(&runtime, "details-floating").expect("the card");
            let button = { runtime.elements().into_iter() }.find(|one| {
                let last = opener.rsplit('/').next();
                one.path.starts_with(&card) && one.key.as_deref() == last
            });
            let Some(button) = button else {
                wrong.push(format!("{scene}, split: {split}: no {opener}"));
                continue;
            };
            click(&mut runtime, &button.path);
            let at = held(&runtime);
            println!("CARD {scene}, split: {split}: {at}");
            if !at.starts_with(&card) || !at.contains(field) {
                wrong.push(format!(
                    "{scene}, split: {split}: the keyboard is at {at:?}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Row 421: a low window, the model menu over a waiting approval, Shift+Tab and Space.
#[test]
fn space_after_tab_out_of_the_model_menu_approves_nothing_under_it() {
    let mut runtime = scene_in("approval", LOW, || scenes::NOW);
    click(&mut runtime, "model");
    let menu = open(&runtime, "menu").expect("the model menu");
    let mut stops = Vec::new();
    for back in [false, false, false, true, true, true, true, true, true] {
        tab(&mut runtime, back);
        if open(&runtime, "menu").is_none() {
            break;
        }
        let held = held(&runtime);
        assert!(held.starts_with(&menu), "{held}");
        stops.push(held);
    }
    stops.sort();
    stops.dedup();
    assert!(stops.len() > 2, "Tab goes about in the menu: {stops:?}");
    assert!(open(&runtime, "menu").is_none());
    // The card that was pushed out of sight is there again before anything of it is pressed.
    let shown = runtime.elements();
    let one = shown
        .iter()
        .find(|one| one.key.as_deref() == Some("approve"));
    let [_, top, _, high] = one.expect("the approval's button").rect;
    assert!(top >= 0.0 && top + high <= LOW.1, "{top}");
}

/// The keyboard in a list and the pointer on its button: the press closes, once.
#[test]
fn a_press_on_the_button_closes_a_list_with_the_keyboard_in_it() {
    let mut runtime = scene_in("approval", SIZE, || scenes::NOW);
    click(&mut runtime, "model");
    tab(&mut runtime, false);
    assert!(open(&runtime, "menu").is_some());
    click(&mut runtime, "model");
    assert!(open(&runtime, "menu").is_none());
}

/// The card's shortcut leaves the caret in the message field: Tab goes into the card from there, and out of a list of the card never to what is under both.
#[test]
fn tab_never_goes_on_under_the_floating_card() {
    for (size, lists) in [(NARROW, true), (NARROW, false), (LOW, false)] {
        for back in [false, true] {
            let mut runtime = scene_in("git", size, || scenes::NOW);
            click(&mut runtime, "message");
            if open(&runtime, "details").is_none() {
                // As its shortcut does; a press takes the caret out of the field.
                runtime.update(|app, _| {
                    app.main_mut().expect("a screen").toggle_card();
                });
                settle(&mut runtime);
            } else if open(&runtime, "details-floating").is_none() {
                continue;
            }
            assert!(held(&runtime).contains("/message"), "{}", held(&runtime));
            if lists {
                click(&mut runtime, "git-options");
                let (wrong, inside) = walk(&mut runtime, "git-options", "git-menu", back);
                assert!(wrong.is_none(), "back: {back}, {wrong:?}");
                assert!(back || inside > 0);
            } else {
                tab(&mut runtime, back);
                let card = open(&runtime, "details").expect("the card");
                assert!(held(&runtime).starts_with(&card), "{}", held(&runtime));
            }
            let (wrong, _) = walk(&mut runtime, "details-toggle", "details", back);
            assert!(wrong.is_none(), "back: {back}, {wrong:?}");
        }
    }
}

/// The details card floating over the scene, with the keyboard where a click on `key` puts it.
fn under_the_card(scene: &str, key: &str) -> Runtime<App> {
    let mut runtime = scene_in(scene, NARROW, || scenes::NOW);
    click(&mut runtime, key);
    runtime.update(|app, _| {
        app.main_mut().expect("a screen").toggle_card();
    });
    settle(&mut runtime);
    assert!(open(&runtime, "details-floating").is_some(), "{scene}");
    runtime
}

fn in_the_card(runtime: &Runtime<App>) -> bool {
    let card = open(runtime, "details").expect("the card");
    held(runtime).starts_with(&card)
}

/// What has the keyboard under the card and uses Tab itself has it first.
#[test]
fn a_list_of_the_field_and_a_terminal_keep_tab_under_the_floating_card() {
    let mut runtime = under_the_card("tools", "message");
    for letter in "/rev".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert!(open(&runtime, "suggestions").is_some());
    tab(&mut runtime, false);
    let draft = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("a screen");
        main.draft.text.clone()
    };
    assert_eq!(draft(&runtime), "/review ");
    assert!(!in_the_card(&runtime), "{}", held(&runtime));
    tab(&mut runtime, false);
    assert!(in_the_card(&runtime), "{}", held(&runtime));

    let mut runtime = under_the_card("terminal", "screen:term-1");
    crate::terminal::answer(&mut runtime);
    settle(&mut runtime);
    tab(&mut runtime, false);
    assert!(!in_the_card(&runtime), "{}", held(&runtime));
    let written = crate::terminal::calls(&runtime, "terminal.write");
    assert!(written.iter().any(|one| one["data"] == "\t"), "{written:?}");
}

/// Nothing has the keyboard, or a button has it: Tab goes into the card.
#[test]
fn tab_goes_into_the_floating_card_from_a_button_and_from_nowhere() {
    for back in [false, true] {
        let mut runtime = under_the_card("git", "message");
        runtime.update(|_, tx| tx.blur());
        settle(&mut runtime);
        assert_eq!(held(&runtime), "");
        tab(&mut runtime, back);
        assert!(in_the_card(&runtime), "{}", held(&runtime));

        let mut runtime = under_the_card("git", "message");
        runtime.update(|_, tx| tx.focus("details-toggle", true));
        settle(&mut runtime);
        assert!(held(&runtime).ends_with("details-toggle"));
        tab(&mut runtime, back);
        assert!(in_the_card(&runtime), "{}", held(&runtime));
    }
}

/// A menu, and how the keys work it.
struct ByKeys {
    scene: &'static str,
    /// What is pressed first.
    first: &'static [&'static str],
    opener: &'static str,
    list: &'static str,
    /// Down and Up open it too.
    arrows: bool,
    /// Its first row closes it and opens nothing.
    chooses: bool,
}

/// A menu that the keys open has the keyboard at once, and Escape gives it back to the button. So does
/// a choice where `chooses`. Down and Up open it too, but for the plan's, whose button does not
/// know whether its menu is open.
#[test]
fn the_keys_open_a_menu_and_go_back_to_its_button() {
    let cases = [
        ByKeys {
            scene: "queue",
            first: &["changes"],
            opener: "diff-scope",
            list: "diff-menu",
            arrows: true,
            chooses: true,
        },
        ByKeys {
            scene: "git",
            first: &[],
            opener: "git-options",
            list: "git-menu",
            arrows: true,
            chooses: false,
        },
        ByKeys {
            scene: "details-editors",
            first: &[],
            opener: "environment-editors",
            list: "editors",
            arrows: true,
            chooses: false,
        },
        // The same list from the name beside that button.
        ByKeys {
            scene: "details-editors",
            first: &[],
            opener: "environment",
            list: "editors",
            arrows: true,
            chooses: false,
        },
        ByKeys {
            scene: "plan",
            first: &[],
            opener: "plan-menu:proposed",
            list: "plan-actions",
            arrows: false,
            chooses: true,
        },
    ];
    let mut wrong = Vec::new();
    for case in cases {
        let ByKeys {
            scene,
            first,
            opener,
            list,
            arrows,
            chooses,
        } = case;
        let mut runtime = at(scene, SIZE);
        for key in first {
            click(&mut runtime, key);
        }
        // One scene has its list open.
        if open(&runtime, list).is_some() {
            runtime.key(KeyEvent::from(Key::Escape));
            settle(&mut runtime);
        }
        runtime.update(|_, tx| tx.focus(opener, true));
        settle(&mut runtime);
        let keys = [Key::Down, Key::Up, Key::Enter];
        for key in keys.into_iter().skip(if arrows { 0 } else { 2 }) {
            for end in [Key::Escape, Key::Enter] {
                if end == Key::Enter && !chooses {
                    continue;
                }
                let case = format!("{scene}: {opener}, {key:?}, {end:?}");
                runtime.key(KeyEvent::from(key.clone()));
                settle(&mut runtime);
                let Some(at) = open(&runtime, list) else {
                    wrong.push(format!("{case}: it does not open"));
                    continue;
                };
                let row = { runtime.elements().into_iter() }.find(|one| one.focused);
                if !row.is_some_and(|one| {
                    one.path.starts_with(&format!("{at}/")) && one.role.starts_with("menuitem")
                }) {
                    wrong.push(format!("{case}: the keyboard is at {:?}", held(&runtime)));
                }
                // Up began at the last row, which may lead to another list.
                if end == Key::Enter {
                    runtime.key(KeyEvent::from(Key::Home));
                }
                runtime.key(KeyEvent::from(end));
                settle(&mut runtime);
                if open(&runtime, list).is_some() {
                    wrong.push(format!("{case}: it does not close"));
                }
                if !held(&runtime).ends_with(opener) {
                    wrong.push(format!("{case}: afterwards at {:?}", held(&runtime)));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn stroke(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

/// The button with this key has the keyboard, and `key` opens its menu.
fn by_key(runtime: &mut Runtime<App>, opener: &'static str, key: Key) {
    runtime.update(move |_, tx| tx.focus(opener, true));
    settle(runtime);
    stroke(runtime, key);
}

/// Opening Git's menu asks for the folder's state, so its rows are switched on and off just
/// afterwards. A Return then does what the row says that had the keyboard, or nothing.
#[test]
fn the_keyboard_stays_on_its_row_when_the_folder_changes_under_the_menu_of_git() {
    let own_remote_gone = || {
        let mut gone = on_main(true, 1);
        gone["local"]["hasPrimaryRemote"] = false.into();
        gone
    };
    // What the folder was like, the key that opens the menu, the row it begins at, what the
    // folder is like then.
    let cases = [
        // More can be done, so that another row is the last one of use, and less.
        (
            on_main(true, 0),
            Key::Up,
            "git-commit-push",
            on_main(true, 1),
        ),
        (on_main(true, 1), Key::Up, "git-create", on_main(true, 0)),
        // The first one is switched off.
        (on_main(true, 1), Key::Down, "git-commit", on_main(false, 1)),
        (on_main(true, 1), Key::Down, "git-commit", own_remote_gone()),
    ];
    for (before, key, row, then) in cases {
        let mut runtime = at("git", SIZE);
        status(&mut runtime, before);
        by_key(&mut runtime, "git-options", key);
        assert!(held(&runtime).ends_with(row), "{}", held(&runtime));
        status(&mut runtime, then);
        assert!(held(&runtime).ends_with(row), "{}", held(&runtime));
    }

    // Its row goes: the keyboard is on none, and Down begins at the first.
    let mut runtime = at("git", SIZE);
    status(&mut runtime, on_main(true, 1));
    by_key(&mut runtime, "git-options", Key::Up);
    assert!(held(&runtime).ends_with("git-create"));
    status(&mut runtime, own_remote_gone());
    let at = held(&runtime);
    assert!(at.contains("git-menu/") && !at.contains("git-c"), "{at}");
    stroke(&mut runtime, Key::Enter);
    let main = runtime.state.main().expect("a screen");
    assert!(!main.git_busy() && main.commits.dialog.is_none());
    assert!(main.commits.question.is_none());
    stroke(&mut runtime, Key::Down);
    assert!(held(&runtime).ends_with("git-commit"));
}

#[test]
fn the_keyboard_stays_on_back_when_the_commits_arrive() {
    let mut runtime = at("panel", SIZE);
    by_key(&mut runtime, "diff-scope", Key::Enter);
    runtime.update(|_, tx| tx.focus_in("diff-menu", "scope:commits", true));
    settle(&mut runtime);
    stroke(&mut runtime, Key::Enter);
    assert!(held(&runtime).ends_with("commits:back"));
    runtime.update(|app, _| diff_scenes::answer_commits(app.main_mut().expect("a screen")));
    settle(&mut runtime);
    assert!(runtime.find("commits-said").is_none());
    assert!(held(&runtime).ends_with("commits:back"));
    // And it goes on from there.
    stroke(&mut runtime, Key::Down);
    assert!(held(&runtime).contains("diff-menu/") && !held(&runtime).ends_with("commits:back"));
}

/// A row that opens a dialog: Escape gives the keyboard back to the button of the menu.
#[test]
fn a_dialog_that_a_menu_opened_gives_the_keyboard_back_to_the_button_of_the_menu() {
    for (scene, opener, list, row, dialog) in [
        (
            "git",
            "git-options",
            "git-menu",
            "git-commit",
            "commit-submit",
        ),
        // On the default branch it asks first.
        (
            "git",
            "git-options",
            "git-menu",
            "git-push",
            "question-abort",
        ),
        (
            "plan",
            "plan-menu:proposed",
            "plan-actions",
            "plan-save-entry",
            "plan-confirm",
        ),
    ] {
        for keys in [true, false] {
            let case = format!("{row}, by keys: {keys}");
            let mut runtime = at(scene, SIZE);
            if scene == "git" {
                status(&mut runtime, on_main(true, 1));
            }
            if keys {
                by_key(&mut runtime, opener, Key::Enter);
                runtime.update(move |_, tx| tx.focus_in(list, row, true));
                settle(&mut runtime);
                stroke(&mut runtime, Key::Enter);
            } else {
                click(&mut runtime, opener);
                click(&mut runtime, row);
            }
            assert!(runtime.find(dialog).is_some(), "{case}");
            // It has the keyboard, and a plan's is in its field.
            assert!(!held(&runtime).ends_with(opener), "{case}");
            if scene == "plan" {
                assert!(held(&runtime).contains("/plan-path/"), "{case}");
            }
            stroke(&mut runtime, Key::Escape);
            assert!(runtime.find(dialog).is_none(), "{case}");
            let at = held(&runtime);
            assert!(at.ends_with(opener), "{case}: {at}");
            let mut all = runtime.elements().into_iter();
            assert!(
                all.any(|one| one.focused && one.focus_visible == keys),
                "{case}"
            );
        }
    }
}

/// The row that was pressed is gone, and what stands next to it would get its keyboard.
#[test]
fn a_choice_by_the_pointer_gives_the_keyboard_back_to_the_button_of_the_menu() {
    for (scene, opener, row) in [
        ("panel", "diff-scope", "scope:uncommitted"),
        ("plan", "plan-menu:proposed", "plan-copy"),
        ("details-editors", "environment-editors", "open-preferred"),
    ] {
        let mut runtime = at(scene, SIZE);
        click(&mut runtime, opener);
        click(&mut runtime, row);
        assert!(runtime.find(row).is_none(), "{row}");
        assert!(
            held(&runtime).ends_with(opener),
            "{row}: {}",
            held(&runtime)
        );
    }
}
