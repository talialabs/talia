//! One of a few, by the arrows: where the web app's control only goes along, nothing is chosen or
//! asked for on the way, and Space chooses. Where its control is a radio's, the arrows choose.

use rune::{ElementInfo, Key, KeyEvent, Runtime, TextEdit};
use talia_native::app::App;
use talia_native::app::access::Choice;
use talia_native::app::schedule_form::Field;
use talia_native::app::thread_menu::Choice as Destination;
use talia_native::app::workflows::Scope;
use talia_native::{SIZE, scenes};
use talia_native_client::Action;
use talia_native_client::appearance::{self, Style};
use talia_native_client::schedule_form::Mode;
use talia_native_client::settings::Appearance;
use talia_native_client::usage::SUMMARY;

use crate::window::{actions, main_of};
use crate::{enter_text, scene, scene_in, scene_with, settle};

/// The keyboard is on what has this key, as after Tab.
fn stand(runtime: &mut Runtime<App>, key: &'static str) {
    runtime.update(|_, tx| tx.focus(key, true));
    settle(runtime);
    assert_eq!(at(runtime).as_deref(), Some(key));
}

fn at(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).and_then(|one| one.key)
}

fn key(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

/// An arrow, and what it comes to.
#[track_caller]
fn go(runtime: &mut Runtime<App>, arrow: Key, to: &str) {
    key(runtime, arrow);
    assert_eq!(at(runtime).as_deref(), Some(to));
}

fn space(runtime: &mut Runtime<App>) {
    key(runtime, Key::Text(" ".into()));
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn found(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key) && !one.exiting)
        .unwrap_or_else(|| panic!("no {key}"))
}

fn task(runtime: &Runtime<App>) -> (Mode, String) {
    let editor = main_of(runtime).task_editor().expect("the dialog");
    let prompt = editor.field(Field::Prompt).expect("the prompt");
    (editor.form.mode, prompt.text.clone())
}

#[test]
fn passing_over_on_webhook_writes_no_prompt() {
    let mut runtime = scene("scheduled-new");
    assert_eq!(task(&runtime), (Mode::Time, String::new()));
    stand(&mut runtime, "task-form-at-time");
    go(&mut runtime, Key::Left, "task-form-webhook");
    assert_eq!(task(&runtime), (Mode::Time, String::new()));

    space(&mut runtime);
    let (mode, prompt) = task(&runtime);
    assert_eq!(mode, Mode::Webhook);
    assert!(
        !prompt.is_empty(),
        "a webhook's task has a prompt to begin with"
    );

    // Nobody wrote it, so it goes with the webhook.
    go(&mut runtime, Key::Right, "task-form-at-time");
    assert_eq!(task(&runtime).0, Mode::Webhook);
    space(&mut runtime);
    assert_eq!(task(&runtime), (Mode::Time, String::new()));

    // What somebody wrote stays, there and back.
    let main = runtime.state.main_mut().expect("the main screen");
    let editor = main.task_editor_mut().expect("the dialog");
    *editor.field_mut(Field::Prompt).expect("the prompt") = TextEdit::new("Run the tests.");
    settle(&mut runtime);
    for (one, mode) in [
        ("task-form-webhook", Mode::Webhook),
        ("task-form-interval", Mode::Interval),
    ] {
        click(&mut runtime, one);
        assert_eq!(task(&runtime), (mode, "Run the tests.".to_owned()));
    }
}

#[test]
fn a_period_is_read_when_it_is_chosen_not_on_the_way() {
    let mut runtime = scene("usage");
    let asked = |runtime: &Runtime<App>| {
        let all = actions(runtime).iter();
        all.filter(|one| matches!(one, Action::Call { call, .. } if call.method == SUMMARY))
            .count()
    };
    let (before, days) = (asked(&runtime), main_of(&runtime).usage.days());
    assert_eq!(days, 30);
    stand(&mut runtime, "usage-days-30");
    go(&mut runtime, Key::Right, "usage-days-90");
    go(&mut runtime, Key::Home, "usage-days-1");
    go(&mut runtime, Key::Right, "usage-days-7");
    assert_eq!(asked(&runtime), before);
    assert_eq!(main_of(&runtime).usage.days(), days);
    space(&mut runtime);
    assert_eq!(asked(&runtime), before + 1);
    assert_eq!(main_of(&runtime).usage.days(), 7);
}

#[test]
fn the_scope_of_the_workflows_waits_for_space() {
    let mut runtime = scene("workflows");
    stand(&mut runtime, "workflows-all");
    go(&mut runtime, Key::Left, "workflows-needs-you");
    assert_eq!(main_of(&runtime).workflows_scope(), Scope::All);
    space(&mut runtime);
    assert_eq!(main_of(&runtime).workflows_scope(), Scope::NeedsYou);
}

#[test]
fn a_narrow_page_of_workflows_leaves_the_tabs_their_place() {
    for wide in [340.0, 400.0] {
        let runtime = scene_in("workflows-servers", (wide, 700.0), || scenes::NOW);
        let strip = ["tab-row", "new-tab"].map(|key| found(&runtime, key).rect);
        let bar = [
            "workflows-server-trigger",
            "workflows-needs-you",
            "workflows-all",
            "workflows-definitions",
        ]
        .map(|key| found(&runtime, key).rect);
        for rect in strip.iter().chain(&bar) {
            let [x, _, width, _] = *rect;
            assert!(
                width > 0.0 && x >= 0.0 && x + width <= wide,
                "{wide}: {rect:?}"
            );
        }
        // The open tab with its name, not only the ends of the row.
        assert!(strip[0][2] > 150.0, "{wide}: {strip:?}");
        // The choices are under the line of the tabs, not in it.
        let foot = strip[1][1] + strip[1][3];
        assert!(
            bar.iter().all(|one| one[1] >= foot),
            "{wide}: {strip:?} {bar:?}"
        );
    }
    let runtime = scene("workflows-servers");
    let [plus, scope] = ["new-tab", "workflows-all"].map(|key| found(&runtime, key).rect);
    assert!(scope[1] < plus[1] + plus[3], "in the bar where it has room");
}

#[test]
fn the_colours_of_a_theme_change_side_only_when_chosen() {
    let mut runtime = scene("appearance");
    runtime.update(|_, tx| tx.scroll_into_view("theme-new"));
    settle(&mut runtime);
    click(&mut runtime, "theme-new");
    stand(&mut runtime, "theme-mode-light");
    go(&mut runtime, Key::Right, "theme-mode-dark");
    assert!(runtime.find("theme-color-light-canvas").is_some());
    space(&mut runtime);
    assert!(runtime.find("theme-color-dark-canvas").is_some());
}

/// They only show the same machines in another way.
#[test]
fn the_map_and_the_list_change_with_the_arrow() {
    let mut runtime = scene("machines-map");
    stand(&mut runtime, "environments-as-map");
    go(&mut runtime, Key::Right, "environments-as-list");
    assert!(runtime.find("machines-map").is_none());
    go(&mut runtime, Key::Left, "environments-as-map");
    assert!(runtime.find("machines-map").is_some());
}

#[test]
fn providers_stand_three_to_a_line_and_the_arrow_chooses() {
    let mut runtime = crate::providers::tall("settings-providers");
    click(&mut runtime, "add-provider");
    let cards = ["codex", "claudeAgent", "cursor"]
        .map(|kind| found(&runtime, &format!("add-driver-{kind}")).rect);
    assert!(cards.iter().all(|card| card[1] == cards[0][1]), "{cards:?}");
    // Without room for three each has the whole line.
    let mut narrow = crate::providers::sized("settings-providers", (400.0, 900.0));
    click(&mut narrow, "add-provider");
    let [all, card] = ["add-drivers", "add-driver-codex"].map(|key| found(&narrow, key).rect);
    assert_eq!(card[2], all[2]);
    let chosen = |runtime: &Runtime<App>| {
        let adding = main_of(runtime).adding_provider().expect("the wizard");
        adding.driver
    };
    assert_eq!(chosen(&runtime), "codex");
    stand(&mut runtime, "add-driver-codex");
    go(&mut runtime, Key::Right, "add-driver-claudeAgent");
    assert_eq!(chosen(&runtime), "claudeAgent");
}

/// Two cards beside each other of the same width, the odd one too, also in a low and narrow window.
#[test]
fn the_apps_stand_two_to_a_line_and_the_arrow_chooses() {
    for size in [SIZE, (400.0, 700.0)] {
        let runtime = scene_in("access-mcp", size, || scenes::NOW);
        let cards = ["poke", "claude", "chatgpt", "grok-bot"]
            .map(|id| found(&runtime, &format!("app-{id}")).rect);
        assert_eq!(cards[0][1], cards[1][1], "{cards:?}");
        assert_eq!(cards[2][1], cards[3][1], "{cards:?}");
        assert!(cards[2][1] > cards[0][1], "{cards:?}");
        let same = |one: f32, other: f32| (one - other).abs() < 0.5;
        assert!(
            cards.iter().all(|card| same(card[2], cards[0][2])),
            "{cards:?}"
        );
        let all = found(&runtime, "apps").rect;
        assert!(
            same(cards[1][0] + cards[1][2], all[0] + all[2]),
            "{cards:?} {all:?}"
        );
    }
    let mut runtime = scene("access-mcp");
    stand(&mut runtime, "app-poke");
    go(&mut runtime, Key::Right, "app-claude");
    let choice = |runtime: &Runtime<App>| main_of(runtime).mcp_wizard().expect("it").choice;
    assert_eq!(choice(&runtime), Some(Choice::App(1)));
    go(&mut runtime, Key::End, "app-other");
    assert_eq!(choice(&runtime), Some(Choice::Other));
}

/// A machine and an account are only marked by the arrow; a button below goes on with them.
#[test]
fn an_account_is_chosen_by_the_arrow_and_a_machine_that_does_not_answer_is_not() {
    let mut runtime = scene("accounts");
    stand(&mut runtime, "pick-chatgpt-profile:one");
    go(&mut runtime, Key::Down, "pick-chatgpt-profile:two");
    assert!(
        runtime
            .find("account-connect-chatgpt-profile:two")
            .is_some()
    );

    let mut runtime = scene("handoff");
    let away = found(&runtime, "handoff-machine:env-buoy");
    assert_eq!(
        away.accessible_name.as_deref(),
        Some("Buoy. Not answering right now.")
    );
    stand(&mut runtime, "handoff-machine:env-tower");
    go(&mut runtime, Key::Down, "handoff-machine:env-buoy");
    // Not by what the dialog stands on: that is the only machine that answers, picked or not.
    let dialog = main_of(&runtime).handoff.dialog.as_ref();
    assert_eq!(dialog.expect("the dialog").picked, None);
}

/// A press on a host that is not ready leaves for the settings, so an arrow presses nothing.
#[test]
fn an_arrow_over_the_hosts_does_not_leave_the_dialog() {
    let mut runtime = scene("publish");
    stand(&mut runtime, "publish-host:github");
    go(&mut runtime, Key::Right, "publish-host:gitlab");
    assert!(runtime.find("publish-dialog").is_some());
    stand(&mut runtime, "publish-private");
    go(&mut runtime, Key::Right, "publish-public");
    assert!(is_on(&runtime, "publish-public"));
    stand(&mut runtime, "publish-ssh");
    go(&mut runtime, Key::Right, "publish-https");
    assert!(is_on(&runtime, "publish-ssh"));
    space(&mut runtime);
    assert!(is_on(&runtime, "publish-https"));
}

/// The scene with files of its own: some of the choices are kept.
fn alone(name: &str) -> (tempfile::TempDir, Runtime<App>) {
    let home = tempfile::tempdir().expect("a folder");
    let runtime = scene_with(home.path().to_path_buf(), name, SIZE, || scenes::NOW);
    (home, runtime)
}

/// Whether it is the chosen one, as it is seen: no pointer is on it.
fn is_on(runtime: &Runtime<App>, key: &str) -> bool {
    let ground = found(runtime, key).effective_fill;
    ground.is_some_and(|ground| ground.a > 0.0)
}

/// From the chosen one of these an arrow goes to the next, which only Space chooses.
fn goes_then_chooses(scene_of: &str, choices: &[&'static str]) {
    let (_folder, mut runtime) = alone(scene_of);
    let chosen = |runtime: &Runtime<App>| -> Vec<usize> {
        let all = choices.iter().enumerate();
        all.filter(|(_, key)| is_on(runtime, key))
            .map(|(at, _)| at)
            .collect()
    };
    let before = chosen(&runtime);
    assert_eq!(before.len(), 1, "{scene_of}: {before:?}");
    let next = (before[0] + 1) % choices.len();
    let asked = actions(&runtime).len();
    stand(&mut runtime, choices[before[0]]);
    go(&mut runtime, Key::Right, choices[next]);
    assert_eq!(chosen(&runtime), before, "{scene_of}");
    assert_eq!(actions(&runtime).len(), asked, "{scene_of}");
    space(&mut runtime);
    assert_eq!(chosen(&runtime), [next], "{scene_of}");
}

#[test]
fn a_dialog_and_a_page_choose_with_space() {
    goes_then_chooses("settings-tools-add", &["mcp-kind-command", "mcp-kind-url"]);
    goes_then_chooses(
        "thread-group-icon",
        &[
            "group-icon-kind-icons",
            "group-icon-kind-emoji",
            "group-icon-kind-monogram",
        ],
    );
    goes_then_chooses(
        "settings-diagnostics",
        &[
            "history-window-300000",
            "history-window-900000",
            "history-window-1800000",
            "history-window-3600000",
        ],
    );
}

#[test]
fn how_a_review_and_a_merge_go_out_is_chosen_with_space() {
    goes_then_chooses(
        "pull-talk",
        &[
            "pull-mode:comment",
            "pull-mode:approve",
            "pull-mode:request-changes",
        ],
    );
    goes_then_chooses(
        "pull-stack",
        &["pull-stack-method:merge", "pull-stack-method:squash"],
    );
}

/// What a new link lets in, and how fast is read: on the way nothing is ticked and no voice begins again.
#[test]
fn permissions_and_the_reading_speed_are_chosen_with_space() {
    goes_then_chooses("access-new-link", &["preset-read-only", "preset-standard"]);
    goes_then_chooses(
        "read-aloud",
        &["speed-0.75", "speed-1", "speed-1.25", "speed-1.5"],
    );
}

/// What is written stays, whichever of the two is looked at.
#[test]
fn the_text_of_an_issue_is_previewed_with_space() {
    let modes = ["body-mode-write", "body-mode-preview"];
    goes_then_chooses("issue-rewrite", &modes);
    let (_folder, mut runtime) = alone("issue-rewrite");
    assert!(runtime.find("issue-body-field").is_some());
    click(&mut runtime, modes[1]);
    assert!(runtime.find("issue-body-field").is_none());
    assert!(runtime.find("body-preview").is_some());
    click(&mut runtime, modes[0]);
    assert!(runtime.find("issue-body-field").is_some());
    assert!(runtime.find("body-preview").is_none());
}

/// How a diff and a file are shown: both are kept for the next start, so an arrow changes nothing.
#[test]
fn how_a_diff_and_a_file_are_seen_is_chosen_with_space() {
    goes_then_chooses(
        "snapshot-settings",
        &["snap-shot-whoosh", "snap-shot-click", "snap-shot-silent"],
    );
    goes_then_chooses("add-elsewhere", &["add-protocol:SSH", "add-protocol:HTTPS"]);
    goes_then_chooses("diff", &["diff-stacked", "diff-side-by-side"]);
    goes_then_chooses("diff-split", &["diff-stacked", "diff-side-by-side"]);
    goes_then_chooses("file-markdown", &["view-rendered", "view-source"]);
    goes_then_chooses("file-table", &["view-rendered", "view-source"]);

    let name = |runtime: &Runtime<App>, key: &str| found(runtime, key).accessible_name;
    let runtime = scene("diff");
    let split = name(&runtime, "diff-side-by-side");
    assert_eq!(split.as_deref(), Some("Split diff view"));
    let runtime = scene("file-markdown");
    let source = name(&runtime, "view-source");
    assert_eq!(source.as_deref(), Some("Show markdown source"));
}

/// The device is told once, and the keyboard waits where it is until the device has answered.
#[test]
fn a_device_is_not_changed_on_the_way() {
    let mut runtime = scene("device-tools");
    let told = |runtime: &Runtime<App>| {
        let all = actions(runtime).iter();
        all.filter(|one| matches!(one, Action::Call { call, .. } if call.method == "device.action"))
            .count()
    };
    stand(&mut runtime, "device-appearance:Light");
    go(&mut runtime, Key::Right, "device-appearance:Dark");
    assert_eq!(told(&runtime), 0);
    space(&mut runtime);
    assert_eq!(told(&runtime), 1);
    assert!(found(&runtime, "device-appearance:Light").disabled);
    assert_eq!(at(&runtime).as_deref(), Some("device-appearance:Dark"));
    space(&mut runtime);
    assert_eq!(told(&runtime), 1);
}

#[test]
fn how_far_a_pane_reaches_is_chosen_with_space() {
    let (_folder, mut runtime) = alone("settings-layout");
    // The span is of the lowest pane under the chat, once there is another column.
    click(&mut runtime, "layout-chip-diff");
    click(&mut runtime, "layout-pane-0-1");
    let span = |runtime: &Runtime<App>| {
        ["layout-span-column", "layout-span-full"].map(|key| is_on(runtime, key))
    };
    assert_eq!(span(&runtime), [true, false]);
    stand(&mut runtime, "layout-span-column");
    go(&mut runtime, Key::Right, "layout-span-full");
    assert_eq!(span(&runtime), [true, false]);
    space(&mut runtime);
    assert_eq!(span(&runtime), [false, true]);
}

#[test]
fn a_style_and_the_appearance_wait_for_space() {
    let mut runtime = scene("appearance");
    let now = |runtime: &Runtime<App>| {
        let style = appearance::style(main_of(runtime).device());
        (style, runtime.state.appearance())
    };
    let before = now(&runtime);
    assert_eq!(before.0, Style::Standard);
    stand(&mut runtime, "style-gradient-rim");
    let next = format!("style-{}", Style::ALL[1].value());
    go(&mut runtime, Key::Right, &next);
    assert_eq!(now(&runtime), before);
    space(&mut runtime);
    assert_eq!(now(&runtime), (Style::ALL[1], before.1));
    // The app is drawn anew, and the keyboard is where it was.
    assert_eq!(at(&runtime).as_deref(), Some(next.as_str()));

    stand(&mut runtime, "theme-light");
    // The button on the card is a stop of its own, not one of the choices.
    go(&mut runtime, Key::Right, "theme-dark");
    assert_eq!(now(&runtime).1, before.1);
    space(&mut runtime);
    assert_eq!(now(&runtime).1, Appearance::Dark);
}

#[test]
fn an_arrow_chooses_where_a_thread_moves_to() {
    let mut runtime = scene("move-thread");
    let chosen = |runtime: &Runtime<App>| main_of(runtime).move_chosen();
    click(&mut runtime, "move-p2");
    assert_eq!(chosen(&runtime), Some(Destination::Project("p2".into())));
    stand(&mut runtime, "move-p2");
    key(&mut runtime, Key::End);
    assert_eq!(at(&runtime).as_deref(), Some("move-none"));
    assert_eq!(chosen(&runtime), Some(Destination::Scratch));
    key(&mut runtime, Key::Up);
    assert_ne!(chosen(&runtime), Some(Destination::Scratch));
}

#[test]
fn the_service_of_a_generator_waits_for_space() {
    let mut runtime = scene("generators-add");
    let service = |runtime: &Runtime<App>| {
        let wizard = main_of(runtime).generators.wizard.as_ref();
        wizard.expect("the form").preset.id
    };
    assert_eq!(service(&runtime), "custom");
    stand(&mut runtime, "generator-service-custom");
    go(&mut runtime, Key::Left, "generator-service-anthropic");
    assert_eq!(service(&runtime), "custom");
    space(&mut runtime);
    assert_eq!(service(&runtime), "anthropic");
}

/// The field of the search has the same key as the icon named "search".
#[test]
fn the_arrows_stay_among_the_icons_of_a_project() {
    let mut runtime = scene("project-icon-picker");
    click(&mut runtime, "icon-search");
    enter_text(&mut runtime, "search");
    settle(&mut runtime);
    let radio = |one: &ElementInfo| one.role == "radio" && !one.exiting;
    let all: Vec<ElementInfo> = runtime.elements().into_iter().filter(radio).collect();
    let icon = { all.iter() }.find(|one| one.key.as_deref() == Some("icon-search"));
    let [x, y, ..] = icon.expect("the icon").rect;
    // One in the row beside it, at the same place.
    let (next, down) = { all.iter() }
        .filter(|one| {
            one.key
                .as_deref()
                .is_some_and(|key| key.starts_with("icon-"))
        })
        .filter(|one| (one.rect[0] - x).abs() < 1.0)
        .find(|one| (1.0..60.0).contains(&(one.rect[1] - y).abs()))
        .map(|one| (one.key.clone().expect("its key"), one.rect[1] < y))
        .expect("an icon above or below");
    runtime.update(|_, tx| tx.focus(next.as_str(), true));
    settle(&mut runtime);
    assert_eq!(at(&runtime).as_deref(), Some(next.as_str()));
    let (there, back) = if down {
        (Key::Down, Key::Up)
    } else {
        (Key::Up, Key::Down)
    };
    go(&mut runtime, there, "icon-search");
    let on = runtime.elements().into_iter().find(|one| one.focused);
    assert_eq!(on.map(|one| one.role), Some("radio"), "not the field");
    go(&mut runtime, back, &next);
}

#[test]
fn a_color_of_a_drawing_is_chosen_with_the_keys_and_return_presses_it() {
    let mut runtime = scene("drawing");
    let chosen = |runtime: &Runtime<App>, key: &str| {
        let line = found(runtime, key).border_color;
        line.is_some_and(|line| line.a > 0.5)
    };
    stand(&mut runtime, "color-0");
    key(&mut runtime, Key::Home);
    go(&mut runtime, Key::Right, "color-1");
    go(&mut runtime, Key::Right, "color-2");
    assert!(!chosen(&runtime, "color-2"));
    key(&mut runtime, Key::Enter);
    assert!(chosen(&runtime, "color-2"));
    found(&runtime, "done-drawing");
    go(&mut runtime, Key::Left, "color-1");
    space(&mut runtime);
    assert!(chosen(&runtime, "color-1") && !chosen(&runtime, "color-2"));
}
