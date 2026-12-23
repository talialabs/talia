//! The rest of the web app's palette entries: that each is here or is named as not in this app, is
//! found by the web app's words, stands in its order, and does what it says.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::pages::Page;
use talia_native::app::palette::Shape;
use talia_native::scenes::NOW;

use crate::window::main_of;
use crate::{scene, settle};

/// What the web app's palette can list (`client/tests/upstream/palette-entries.mjs`).
const EXPECTED: &str = include_str!("../../../client/tests/upstream/expected/palette-entries.json");

/// The entries the app has: what the web app calls them, and the title they have here where a thread
/// of the project "Lighthouse" is open.
const PRESENT: &[(&str, &str)] = &[
    ("action:new-thread", "New thread in "),
    ("action:new-thread-in", "New thread in..."),
    (
        "action:new-thread-without-project",
        "New thread without a project",
    ),
    ("action:copy-thread-reference", "Copy thread"),
    ("action:link-pull-request", "Link pull request to thread"),
    ("action:restart-agent-session", "Restart agent session"),
    ("action:open-file-picker", "Go to file"),
    ("action:search-project-contents", "Search project contents"),
    ("action:add-project", "Add project"),
    ("action:pull-requests", "Open pull requests"),
    ("action:issues", "Open issues"),
    ("action:usage", "Open usage"),
    ("action:settings", "Open settings"),
    ("action:project-settings", "Project settings"),
];

/// The entries the app has that the thread of this scene has nothing for.
const ELSEWHERE: &[&str] = &[
    "action:copy-thread-link",
    "action:open-thread-pull-requests",
    "action:workflows",
];

/// The entries whose function the app does not have, or that stand elsewhere.
const ABSENT: &[&str] = &[
    // The steps inside adding a project: the app's own dialog has them.
    "action:add-project:${environmentId}:new",
    "action:add-project:${environmentId}:${source}:not-ready",
    "action:add-project:${environmentId}:${source}",
    "action:add-project:connect-environment",
    "action:add-project:wsl-folder",
    "action:new-project",
    "action:choose-workspace",
    "action:triage",
    "action:custom-frontend",
    "action:use-custom-frontend",
    "action:restore-bundled-frontend",
    "find-current-thread",
    "find-in-browser-page",
    "action:copy-prompt-link",
    "action:copy-prompt-link-with-context",
    "action:open-thread-subagents",
    "action:share-thread-with-guest",
    "action:terminal-split",
    "action:terminal-split-vertical",
    "action:toggle-boring-sidebar",
    "action:use-in-another-app",
    "action:workspace-focus:${direction}",
    "action:design-system",
    "action:project-pin",
];

fn expected() -> Value {
    serde_json::from_str(EXPECTED).expect("the recording")
}

fn text(value: &Value) -> &str {
    value.as_str().expect("a text")
}

/// The web app's title, words and keys for an entry.
fn web(entry: &str) -> (Option<String>, Vec<String>, Option<String>) {
    let all = expected();
    let action = { all["actions"].as_array().expect("actions").iter() }
        .find(|one| one["value"] == entry)
        .expect("an entry of the web app");
    let page = &all["pages"][entry.trim_start_matches("action:")];
    let words = if page.is_null() { action } else { page };
    let terms = words["terms"].as_array().expect("terms").iter();
    (
        words["title"].as_str().map(str::to_owned),
        terms.map(|one| text(one).to_owned()).collect(),
        action["keys"].as_str().map(str::to_owned),
    )
}

/// A thread is open, and the server has a folder for threads without a project.
fn opened() -> Runtime<App> {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let config = json!({"scratchWorkspaceRoot": "/home/keeper/scratch", "settings": {}});
        main.set_config(&config);
        main.origin = "https://box.example".to_owned();
    });
    settle(&mut runtime);
    chord(&mut runtime, 'k', false);
    assert!(runtime.find("palette").is_some());
    runtime
}

fn chord(runtime: &mut Runtime<App>, letter: char, shift: bool) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        shift,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command(letter),
        mods,
    });
    settle(runtime);
}

/// The rows: the title as one text, and the command whose keys it shows.
fn rows(runtime: &Runtime<App>) -> Vec<(String, Option<&'static str>)> {
    let main = main_of(runtime);
    let listed = main.palette_listed(runtime.state.appearance(), NOW);
    let entries = listed.groups.into_iter().flat_map(|group| group.entries);
    entries
        .map(|entry| {
            let keys = match entry.shape {
                Shape::Action { keys, .. } => keys,
                _ => None,
            };
            (entry.name(), keys)
        })
        .collect()
}

fn place(runtime: &Runtime<App>, title: &str) -> Option<usize> {
    let mut rows = rows(runtime).into_iter();
    rows.position(|row| row.0 == title || title.ends_with(' ') && row.0.starts_with(title))
}

fn pick(runtime: &mut Runtime<App>, title: &str) {
    let at = place(runtime, title).unwrap_or_else(|| panic!("no {title} in {:?}", rows(runtime)));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.palette_point(at);
    });
    press(runtime, Key::Enter);
}

#[test]
fn every_entry_of_the_web_app_is_here_or_named_as_absent() {
    let all = expected();
    for action in all["actions"].as_array().expect("actions") {
        let value = text(&action["value"]);
        let present = PRESENT.iter().any(|one| one.0 == value);
        let named = [ABSENT, ELSEWHERE].iter().any(|all| all.contains(&value));
        assert!(present != named, "{value}");
    }
}

#[test]
fn the_entries_have_the_web_apps_titles_order_and_keys() {
    let runtime = opened();
    let mut last = 0;
    // The recording is in the order of the web app's list.
    let all = expected();
    let mut seen = Vec::new();
    for action in all["actions"].as_array().expect("actions") {
        let value = text(&action["value"]);
        let Some(&(_, here)) = PRESENT.iter().find(|one| one.0 == value) else {
            continue;
        };
        if seen.contains(&value) {
            continue;
        }
        seen.push(value);
        let (title, _, keys) = web(value);
        // Titles with a name in them are built by the web app as it runs.
        if let Some(title) = title {
            assert_eq!(here, title, "{value}");
        }
        let at = place(&runtime, here).unwrap_or_else(|| panic!("no {here}"));
        assert!(at >= last, "{here} is out of order: {:?}", rows(&runtime));
        last = at;
        assert_eq!(rows(&runtime)[at].1, keys.as_deref(), "{here}");
    }
    assert_eq!(seen.len(), PRESENT.len());
}

#[test]
fn each_entry_is_found_by_every_word_the_web_app_finds_it_by() {
    for &(value, here) in PRESENT {
        let (_, terms, _) = web(value);
        for term in terms {
            let mut runtime = opened();
            runtime.update(|app, _| {
                let main = app.main_mut().expect("the main screen");
                let input = main.palette_input().expect("the field");
                *input = rune::TextEdit::new(&term);
                main.palette_changed(NOW);
            });
            assert!(place(&runtime, here).is_some(), "{here} by {term:?}");
        }
    }
}

#[test]
fn go_to_file_and_search_open_their_windows() {
    let mut runtime = opened();
    pick(&mut runtime, "Go to file");
    assert!(main_of(&runtime).picker().is_some());
    assert!(main_of(&runtime).palette().is_none());
    let mut runtime = opened();
    pick(&mut runtime, "Search project contents");
    assert!(main_of(&runtime).content_search().is_some());
}

#[test]
fn a_page_is_opened_and_offers_nothing_of_the_thread_behind_it() {
    let mut runtime = opened();
    pick(&mut runtime, "Open pull requests");
    assert_eq!(main_of(&runtime).page(), Some(Page::Pulls));
    chord(&mut runtime, 'k', false);
    assert_eq!(place(&runtime, "Go to file"), None);
    assert_eq!(place(&runtime, "Search project contents"), None);
}

#[test]
fn the_keys_shown_work() {
    let mut runtime = scene("tools");
    chord(&mut runtime, 'u', false);
    assert_eq!(main_of(&runtime).page(), Some(Page::Usage));
    let mut runtime = scene("tools");
    let before = main_of(&runtime).thread_id().map(str::to_owned);
    chord(&mut runtime, 'n', true);
    assert!(main_of(&runtime).new_draft().is_some());
    assert_ne!(main_of(&runtime).thread_id().map(str::to_owned), before);
}

#[test]
fn a_thread_without_a_project_is_offered_only_where_the_server_has_a_folder_for_it() {
    let mut runtime = scene("tools");
    chord(&mut runtime, 'k', false);
    assert_eq!(place(&runtime, "New thread without a project"), None);
    let mut runtime = opened();
    pick(&mut runtime, "New thread without a project");
    assert!(main_of(&runtime).new_draft().is_some());
    let asked = crate::window::actions(&runtime).iter().any(|action| {
        matches!(action, talia_native_client::Action::Call { call, .. }
            if call.method == "projects.ensureScratch")
    });
    assert!(asked);
}

fn asked(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let calls = crate::window::actions(runtime).iter();
    let asked = calls.filter_map(|action| match action {
        talia_native_client::Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    asked.collect()
}

#[test]
fn the_threads_link_is_copied_from_the_palette_and_by_its_key() {
    let mut runtime = opened();
    pick(&mut runtime, "Copy thread");
    let link = copied(&mut runtime).expect("something copied");
    assert!(link.starts_with("https://box.example/threads/"), "{link}");
    let mut again = opened();
    press(&mut again, Key::Escape);
    chord(&mut again, 'c', true);
    assert_eq!(copied(&mut again).as_deref(), Some(link.as_str()));
}

#[test]
fn the_tree_of_the_folder_is_copied_as_its_path_and_the_link_stays_findable() {
    let mut runtime = opened();
    press(&mut runtime, Key::Escape);
    runtime.update(|app, _| app.main_mut().expect("main").open_files());
    settle(&mut runtime);
    chord(&mut runtime, 'k', false);
    let folder = main_of(&runtime).project_folder().expect("a folder");
    let copy = place(&runtime, "Copy folder path").expect("the folder's row");
    assert_eq!(place(&runtime, "Copy thread"), Some(copy + 1));
    pick(&mut runtime, "Copy folder path");
    assert_eq!(copied(&mut runtime), Some(folder));
}

#[test]
fn a_pull_request_is_linked_from_it() {
    let mut runtime = opened();
    pick(&mut runtime, "Link pull request to thread");
    assert!(runtime.find("link-pull-dialog").is_some());
    typed(&mut runtime, "42");
    assert!(main_of(&runtime).link_resolved().is_some());
}

#[test]
fn linked_items_are_listed_only_where_there_are_some() {
    assert_eq!(place(&opened(), "Show linked items"), None);
    let mut runtime = scene("linked-pulls");
    runtime.update(|app, _| app.main_mut().expect("main").close_surface("pull-requests"));
    chord(&mut runtime, 'k', false);
    pick(&mut runtime, "Show linked items");
    let shown = main_of(&runtime).surface().map(|one| one.id());
    assert_eq!(shown.as_deref(), Some("pull-requests"));
}

#[test]
fn restarting_lets_go_of_the_session_and_reads_the_agent_again_once() {
    let mut runtime = opened();
    pick(&mut runtime, "Restart agent session");
    for _ in 0..4 {
        let Some(&(number, _)) = asked(&runtime, "orchestration.dispatchCommand").last() else {
            break;
        };
        answered(&mut runtime, number, Ok(json!({"sequence": 1})));
        if !asked(&runtime, "server.refreshProviders").is_empty() {
            break;
        }
    }
    let read = asked(&runtime, "server.refreshProviders");
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].1["fresh"], true);
    chord(&mut runtime, 'k', false);
    assert_eq!(place(&runtime, "Restart agent session"), None);
    answered(&mut runtime, read[0].0, Ok(json!({"providers": []})));
    assert!(place(&runtime, "Restart agent session").is_some());
}

fn answered(
    runtime: &mut Runtime<App>,
    number: u64,
    answer: Result<Value, talia_native_client::Refusal>,
) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(talia_native_client::Event::Answered { number, answer });
    runtime.update(|_, _| ());
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn typed(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        press(runtime, Key::Text(letter.to_string()));
    }
}

fn copied(runtime: &mut Runtime<App>) -> Option<String> {
    runtime.take_copy_request().map(|write| write.to_string())
}

#[test]
fn workflows_are_listed_only_where_the_server_runs_them() {
    let (_, terms, _) = web("action:workflows");
    let mut runtime = opened();
    let there = main_of(&runtime).workflows_on();
    assert_eq!(place(&runtime, "Open workflows").is_some(), there);
    if !there {
        press(&mut runtime, Key::Escape);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let config = json!({"settings": {"workflowsEnabled": true}});
            main.set_config(&config);
        });
        settle(&mut runtime);
        chord(&mut runtime, 'k', false);
    }
    for term in &terms {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let input = main.palette_input().expect("the field");
            *input = rune::TextEdit::new(term);
            main.palette_changed(NOW);
        });
        assert!(place(&runtime, "Open workflows").is_some(), "by {term:?}");
    }
    pick(&mut runtime, "Open workflows");
    assert_eq!(main_of(&runtime).page(), Some(Page::Workflows));
}
