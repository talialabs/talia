//! The rest of the web app's palette entries: that each is here or is named as not in this app, is
//! found by the web app's words, stands in its order, and does what it says.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::pages::Page;
use talia_native::app::palette::Shape;
use talia_native::app::right::Surface;
use talia_native::guest_share_scenes;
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
    ("action:new-project", "New project"),
    ("find-current-thread", "Find in current thread"),
    ("action:open-thread-subagents", "Show subagents"),
    ("action:share-thread-with-guest", "Share with guest"),
    (
        "action:use-in-another-app",
        "Use talia in another app (MCP)",
    ),
    (
        "action:workspace-focus:${direction}",
        "Focus Next Workspace Area",
    ),
    ("action:project-pin", "Pin project"),
    ("action:pull-requests", "Open pull requests"),
    ("action:issues", "Open issues"),
    ("action:usage", "Open usage"),
    ("action:settings", "Open settings"),
    ("action:project-settings", "Project settings"),
];

/// The entries the app has that the thread of this scene has nothing for.
const ELSEWHERE: &[&str] = &[
    "action:copy-thread-link",
    "action:choose-workspace",
    "action:copy-prompt-link",
    "action:copy-prompt-link-with-context",
    "action:open-thread-pull-requests",
    "action:workflows",
    "action:terminal-split",
    "action:terminal-split-vertical",
    // Only on a device that has read what Labs is.
    "action:toggle-boring-sidebar",
];

/// The entries whose function the app does not have, or that stand elsewhere.
const ABSENT: &[&str] = &[
    // The steps inside adding a project: the app's own dialog has them.
    "action:add-project:${environmentId}:new",
    "action:add-project:${environmentId}:${source}:not-ready",
    "action:add-project:${environmentId}:${source}",
    "action:add-project:connect-environment",
    "action:add-project:wsl-folder",
    "action:triage",
    "action:custom-frontend",
    "action:use-custom-frontend",
    "action:restore-bundled-frontend",
    // Of the desktop app's own web view; a page the server draws has no find bar.
    "find-in-browser-page",
    "action:design-system",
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
    let title = words["title"].as_str();
    (
        title.map(|title| title.replace("T3 Code", "talia")),
        terms.map(|one| text(one).to_owned()).collect(),
        action["keys"].as_str().map(str::to_owned),
    )
}

/// A thread is open, and the server has a folder for threads without a project.
fn opened() -> Runtime<App> {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let config = json!({
            "scratchWorkspaceRoot": "/home/keeper/scratch",
            "settings": {"guestSharingEnabled": true},
            "newProjectsRoot": "/home/keeper/projects",
            "threadFind": true,
            "environment": {"capabilities": {
                "projectOrganization": true,
                "threadAutoSettleOptOut": true,
            }},
        });
        main.set_config(&config);
        main.origin = "https://box.example".to_owned();
    });
    settle(&mut runtime);
    chord(&mut runtime, 'k', false);
    assert!(runtime.find("palette").is_some());
    // The palette asked what the session may: what this one may not is not offered.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        guest_share_scenes::offered(main, &guest_share_scenes::OWNER);
    });
    settle(&mut runtime);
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
pub(crate) fn rows(runtime: &Runtime<App>) -> Vec<(String, Option<&'static str>)> {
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

pub(crate) fn open_and_pick(runtime: &mut Runtime<App>, title: &str) {
    chord(runtime, 'k', false);
    pick(runtime, title);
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
        // The pin's and the focus entries' titles are chosen as the list is built.
        if let Some(title) = title {
            assert_eq!(here, title, "{value}");
        }
        let at = place(&runtime, here).unwrap_or_else(|| panic!("no {here}"));
        assert!(at >= last, "{here} is out of order: {:?}", rows(&runtime));
        last = at;
        // Where the web app chooses the keys as it runs, the recording has none.
        if !value.contains("${") {
            assert_eq!(rows(&runtime)[at].1, keys.as_deref(), "{here}");
        }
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
    // The thread opens once the server has made the folder, as in the web app
    // (`startScratchThread`).
    let calls = asked(&runtime, "projects.ensureScratch");
    let [(number, _)] = calls[..] else {
        panic!("asked once: {calls:?}");
    };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        let mut project = (*shell.projects[0]).clone();
        project.id = "scratch".to_owned();
        project.workspace_root = "/home/keeper/scratch".to_owned();
        shell.projects.push(std::sync::Arc::new(project));
        main.view.shell = std::sync::Arc::new(shell);
        let answer = Ok(json!({"projectId": "scratch"}));
        main.heard(talia_native_client::Event::Answered { number, answer });
    });
    settle(&mut runtime);
    let draft = main_of(&runtime).new_draft().expect("a new thread");
    assert_eq!(draft.row.project_id, "scratch");
    assert!(main_of(&runtime).draft_is_scratch());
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
    // The keys are for the pane with the caret, and a tab opened by a call takes it from nobody.
    runtime.click("files-filter");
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
    // A thread that has only an issue has something to show too.
    let mut issues = scene("marks");
    issues.update(|app, _| app.main_mut().expect("main").open_thread("m0"));
    settle(&mut issues);
    chord(&mut issues, 'k', false);
    assert!(place(&issues, "Show linked items").is_some());
}

#[test]
fn restarting_lets_go_of_the_session_and_reads_the_agent_again_once() {
    let mut runtime = opened();
    pick(&mut runtime, "Restart agent session");
    for _ in 0..4 {
        let Some(&(number, _)) = asked(&runtime, "orchestration.dispatchCommand").last() else {
            break;
        };
        answered(&mut runtime, number, Ok(json!({})));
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

fn search(runtime: &mut Runtime<App>, words: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let input = main.palette_input().expect("the field");
        *input = rune::TextEdit::new(words);
        main.palette_changed(NOW);
    });
}

/// Closes the palette, does `change` to the app, and opens it again.
fn again(runtime: &mut Runtime<App>, change: impl FnOnce(&mut talia_native::app::Main)) {
    press(runtime, Key::Escape);
    runtime.update(|app, _| change(app.main_mut().expect("the main screen")));
    settle(runtime);
    chord(runtime, 'k', false);
}

fn layout(runtime: &Runtime<App>) -> (usize, String) {
    let main = main_of(runtime);
    let pane = main.tab_pane().expect("a pane").id.clone();
    (main.panes().len(), pane)
}

#[test]
fn the_layouts_commands_are_listed_where_they_change_something() {
    let mut runtime = opened();
    pick(&mut runtime, "Layout\u{2026}");
    // One pane: there is nowhere to go and nothing to move it past.
    assert_eq!(place(&runtime, "Focus pane on the left"), None);
    assert_eq!(place(&runtime, "Move pane right"), None);
    let (panes, _) = layout(&runtime);
    pick(&mut runtime, "New pane to the right");
    assert_eq!(layout(&runtime).0, panes + 1);
    let right = layout(&runtime).1;
    chord(&mut runtime, 'k', false);
    // The nested rows are found from the first page.
    search(&mut runtime, "focus pane on the left");
    pick(&mut runtime, "Layout Focus pane on the left");
    assert_ne!(layout(&runtime).1, right);
    // The pane with the keyboard is the one an entry acts on.
    chord(&mut runtime, 'k', false);
    pick(&mut runtime, "Layout\u{2026}");
    assert_eq!(place(&runtime, "Focus pane on the left"), None);
    assert!(place(&runtime, "Focus pane on the right").is_some());
}

#[test]
fn a_surface_is_opened_beside_the_chat() {
    let mut runtime = opened();
    pick(&mut runtime, "Open beside\u{2026}");
    pick(&mut runtime, "Files");
    let shown = main_of(&runtime).surface().map(|one| one.id());
    assert_eq!(shown.as_deref(), Some("files"));
}

#[test]
fn the_keyboard_goes_round_the_parts_of_the_window() {
    let mut runtime = opened();
    pick(&mut runtime, "Focus Previous Workspace Area");
    let elements = runtime.elements();
    let focused = elements.iter().find(|element| element.focused);
    let path = focused.map(|one| one.path.clone()).unwrap_or_default();
    assert!(path.split('/').any(|step| step == "sidebar"), "{path}");
}

#[test]
fn a_project_is_pinned_where_the_server_keeps_pins() {
    assert!(place(&opened(), "Pin project").is_some());
    let mut runtime = opened();
    pick(&mut runtime, "Pin project");
    let (number, payload) = asked(&runtime, "projects.mutate").pop().expect("asked");
    assert_eq!(payload["type"], "project.update");
    assert_eq!(payload["pinned"], true);
    answered(&mut runtime, number, Ok(json!({})));
    let mut old = scene("tools");
    chord(&mut old, 'k', false);
    assert_eq!(place(&old, "Pin project"), None);
}

#[test]
fn the_thread_can_be_snoozed_and_its_id_copied() {
    let mut runtime = opened();
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    pick(&mut runtime, "Copy other");
    pick(&mut runtime, "Thread ID");
    assert_eq!(copied(&mut runtime), Some(thread));
    let mut runtime = opened();
    if place(&runtime, "Snooze").is_some() {
        pick(&mut runtime, "Snooze");
        assert!(place(&runtime, "Custom\u{2026}").is_some());
        pick(&mut runtime, "Custom\u{2026}");
        assert!(main_of(&runtime).snooze_form().is_some());
    } else {
        panic!("an idle thread can be snoozed: {:?}", rows(&runtime));
    }
}

#[test]
fn a_setting_is_found_by_its_words_and_opened_there() {
    let mut runtime = opened();
    assert_eq!(place(&runtime, "Fallback model"), None);
    search(&mut runtime, "fallback model");
    pick(&mut runtime, "Fallback model");
    assert!(main_of(&runtime).settings_page().is_some());
}

#[test]
fn a_prompt_link_carries_what_is_written() {
    let mut runtime = opened();
    assert_eq!(place(&runtime, "Copy prompt link"), None);
    again(&mut runtime, |main| {
        main.draft.insert("Trim the wick");
    });
    pick(&mut runtime, "Copy prompt link");
    let link = copied(&mut runtime).expect("a link");
    assert_eq!(link, "https://box.example/new?prompt=Trim+the+wick");
}

#[test]
fn the_workspace_of_a_new_thread_is_chosen_from_it() {
    let mut runtime = opened();
    assert_eq!(place(&runtime, "Choose workspace"), None);
    again(&mut runtime, |main| {
        let project = main.thread_row().expect("a thread").project_id.clone();
        main.new_thread_in(&project);
    });
    pick(&mut runtime, "Choose workspace");
    // The list under "Work in" is open, at its button. The server has not said yet what the folder
    // is.
    let shown = |runtime: &Runtime<App>, key: &str| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| !one.exiting && one.key.as_deref() == Some(key))
    };
    assert!(shown(&runtime, "mode:New worktree"));
    assert!(shown(&runtime, "env-mode"));
    // It is none: there is nothing to choose, and the list goes with its button.
    let (number, _) = asked(&runtime, "vcs.listRefs").pop().expect("asked");
    runtime.update(|app, _| {
        let answer = Ok(json!({"isRepo": false, "refs": []}));
        let main = app.main_mut().expect("the main screen");
        main.heard(talia_native_client::Event::Answered { number, answer });
    });
    settle(&mut runtime);
    assert!(!shown(&runtime, "mode:New worktree"));
    assert!(!shown(&runtime, "env-mode"));
    chord(&mut runtime, 'k', false);
    assert_eq!(place(&runtime, "Choose workspace"), None);
}

/// Opens the palette over a scene and copies with its row of this name.
fn copy_of(
    name: &str,
    change: impl FnOnce(&mut talia_native::app::Main),
    row: &str,
) -> (Runtime<App>, String) {
    let mut runtime = scene(name);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.origin = "https://box.example".to_owned();
        change(main);
    });
    settle(&mut runtime);
    chord(&mut runtime, 'k', false);
    pick(&mut runtime, row);
    let value = copied(&mut runtime).expect("something copied");
    (runtime, value)
}

#[test]
fn what_the_side_panel_shows_is_what_is_copied() {
    let (runtime, url) = copy_of("browser", |_| {}, "Copy browser URL");
    let main = main_of(&runtime);
    let Some(Surface::Browser(tab)) = main.surface() else {
        panic!("a browser tab");
    };
    assert_eq!(main.browser_tab(tab).map(|tab| &tab.url), Some(&url));
    let (runtime, url) = copy_of("issue-beside", |_| {}, "Copy issue link");
    let issues = &main_of(&runtime).thread_row().expect("a thread").issues;
    assert!(issues.iter().any(|one| one.url == url), "{url}");
    let commit = |main: &mut talia_native::app::Main| main.choose_commit("4f2a9c1e");
    let (_, sha) = copy_of("diff", commit, "Copy commit SHA");
    assert_eq!(sha, "4f2a9c1e");
    let side = |main: &mut talia_native::app::Main| {
        main.open_surface(Surface::Side("t4".to_owned()));
    };
    let (_, link) = copy_of("tools", side, "Copy thread");
    assert!(link.ends_with("/t4"), "{link}");
}

#[test]
fn a_copied_thread_link_is_a_chip_when_pasted_into_a_message() {
    let (runtime, link) = copy_of("links", |_| {}, "Copy thread");
    assert!(main_of(&runtime).thread_link(&link).is_some(), "{link}");
}

/// The layout's commands of the web app that need a filled pane or rows of workspaces.
const NO_LAYOUT: &[&str] = &[
    "layout.fill",
    "layout.centerColumn",
    "layout.overview",
    "layout.focusWorkspaceDown",
    "layout.focusWorkspaceUp",
    "layout.moveToWorkspaceDown",
    "layout.moveToWorkspaceUp",
    "layout.moveWorkspaceDown",
    "layout.moveWorkspaceUp",
];

#[test]
fn the_two_lists_hold_what_the_web_apps_hold() {
    let all = expected();
    let mut runtime = opened();
    for list in ["layoutList", "open-besideList"] {
        let here = text(&all["lists"][list]["title"]);
        for term in all["lists"][list]["terms"].as_array().expect("terms") {
            search(&mut runtime, text(term));
            assert!(place(&runtime, here).is_some(), "{here} by {term}");
        }
    }
    // A second pane, so that there is somewhere to go.
    search(&mut runtime, "");
    pick(&mut runtime, "Layout\u{2026}");
    pick(&mut runtime, "New pane to the right");
    chord(&mut runtime, 'k', false);
    pick(&mut runtime, "Layout\u{2026}");
    let listed: Vec<(String, Option<&str>)> = rows(&runtime);
    let layout = all["lists"]["layout"].as_array().expect("layout");
    let mut last = 0;
    for one in layout {
        let (command, title) = (text(&one["command"]), text(&one["title"]));
        let at = listed.iter().position(|row| row.0 == title);
        if NO_LAYOUT.contains(&command) {
            assert_eq!(at, None, "{title}");
        } else if let Some(at) = at {
            // Only what changes something is listed; what is, stands in order with its key.
            assert!(at >= last, "{title} is out of order: {listed:?}");
            last = at;
            assert_eq!(listed[at].1, Some(command), "{title}");
        }
    }
    let known = |title: &str| layout.iter().any(|one| one["title"] == title);
    assert!(listed.iter().all(|row| known(&row.0)), "{listed:?}");
    let mut runtime = opened();
    pick(&mut runtime, "Open beside\u{2026}");
    let beside = all["lists"]["beside"].as_array().expect("beside");
    for (name, _) in rows(&runtime) {
        assert!(beside.iter().any(|one| one["title"] == *name), "{name}");
    }
}

/// A rule of the Mac's desktop app must not name the keys elsewhere.
#[test]
fn the_keys_shown_are_the_ones_of_this_platform() {
    let mut runtime = opened();
    pick(&mut runtime, "Layout\u{2026}");
    pick(&mut runtime, "New pane to the right");
    chord(&mut runtime, 'k', false);
    pick(&mut runtime, "Layout\u{2026}");
    let (focus, pane) = if cfg!(target_os = "macos") {
        ("\u{2325}\u{2318}H", "\u{2303}\u{2325}\u{2318}H")
    } else {
        ("Alt+Shift+Left", "Ctrl+Alt+Shift+Left")
    };
    let words = |title: &str| {
        let row = place(&runtime, title).expect("a row");
        let elements = runtime.elements();
        let key = format!("palette-{row}");
        let within = elements.iter().filter(|one| one.path.contains(&key));
        within.map(|one| format!("{one:?}")).collect::<String>()
    };
    assert!(words("Focus pane on the left").contains(focus));
    assert!(words("Move pane left").contains(pane));
}

#[test]
fn subagents_are_shown_where_there_are_some_and_the_row_is_greyed_without() {
    let mut runtime = opened();
    pick(&mut runtime, "Show subagents");
    assert!(runtime.find("palette").is_some());
    assert!(main_of(&runtime).surface().is_none());
    let mut runtime = scene("subagent-panel");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_surface("subagents");
    });
    settle(&mut runtime);
    chord(&mut runtime, 'k', false);
    pick(&mut runtime, "Show subagents");
    let shown = main_of(&runtime).surface().map(Surface::id);
    assert_eq!(shown.as_deref(), Some("subagents"));
}

#[test]
fn a_new_project_and_another_app_open_their_windows() {
    let mut runtime = opened();
    pick(&mut runtime, "New project");
    assert!(runtime.find("new-project-name").is_some());
    let mut runtime = opened();
    pick(&mut runtime, "Use talia in another app (MCP)");
    assert!(runtime.find("use-in-another-app").is_some());
}

#[test]
fn the_threads_menu_is_in_it() {
    let mut runtime = opened();
    pick(&mut runtime, "Auto-settle behavior");
    assert!(place(&runtime, "Follow settings").is_some());
    pick(&mut runtime, "Never");
    let sent = asked(&runtime, "orchestration.dispatchCommand");
    let (_, sent) = sent.last().expect("a command");
    assert_eq!(sent["type"], "thread.auto-settle.set");
    assert_eq!(sent["enabled"], false);
}

#[test]
fn a_thread_is_put_into_a_group_from_it() {
    let mut runtime = scene("thread-groups");
    chord(&mut runtime, 'k', false);
    // `rows` lists it without the groups the app knows, under the words for a thread with
    // none to join. The row stands in the same place.
    pick(&mut runtime, "Add to group\u{2026}");
    // "New group…" is the last of the page: up from the first goes to it.
    press(&mut runtime, Key::Up);
    press(&mut runtime, Key::Enter);
    assert!(runtime.find("thread-group-dialog").is_some());
}

#[test]
fn a_sent_message_gives_a_link_that_asks_for_the_same_words() {
    let mut runtime = scene("rewind");
    runtime.update(|app, _| {
        app.main_mut().expect("main").origin = "https://box.example".to_owned();
    });
    settle(&mut runtime);
    runtime.click("again/sent/buttons/copy-message-link");
    let link = copied(&mut runtime).expect("something copied");
    assert!(
        link.starts_with("https://box.example/new?prompt="),
        "{link}"
    );
}
