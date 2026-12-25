//! Two panes on the window with a field of the same kind: what is written in a field is its own
//! pane's, also after the keyboard has changed pane twice. The pull request page's fields are in
//! `pull_fields.rs`.

use rune::{Env, Key, KeyEvent, Runtime};
use talia_native::app::pages::Page;
use talia_native::app::{App, Main, PaneId};
use talia_native::{diff_scenes, host_with, issues_scenes, pull_head_scenes};
use talia_native::{scenes, workflows_scenes};
use talia_native_client::Store;
use talia_native_client::tabs::{Content, Where};

use crate::panes::{both, with_pages};
use crate::window::main_of;
use crate::{scene_folder, scene_in, settle};

/// Room for two whole pages beside each other.
const ROOM: (f32, f32) = (2800.0, 4800.0);

type Panes = (Runtime<App>, [PaneId; 2]);

/// Does something in a pane, whichever server it is of.
fn there<T>(runtime: &mut Runtime<App>, pane: PaneId, act: impl FnOnce(&mut Main) -> T) -> T {
    let main = runtime.state.main_with_mut(pane).expect("its server");
    main.in_pane(pane, act).expect("the pane")
}

/// Two servers beside each other.
fn of_two_servers() -> Runtime<App> {
    let host = host_with(Store::new(scene_folder()), || scenes::NOW);
    let mut runtime = host.headless_runtime(ROOM, Env::new(false, 1.0));
    pull_head_scenes::on_two_servers(&mut runtime.state);
    settle(&mut runtime);
    runtime
}

/// Two threads in two panes of one server, each with the same done in its pane.
fn of_two_threads(open: fn(&mut App)) -> Panes {
    let mut runtime = scene_in("beside-two", ROOM, || scenes::NOW);
    let (left, right) = both(&runtime);
    let panes = [left, right].map(|pane| {
        runtime.state.main_mut().expect("main").focus_pane(pane);
        open(&mut runtime.state);
        settle(&mut runtime);
        main_of(&runtime).pane()
    });
    assert_ne!(panes[0], panes[1]);
    (runtime, panes)
}

/// The client gives every thread that is shown the status of its folder; the scene gives only the
/// front one its.
fn folders_known(app: &mut App) {
    let main = app.main_mut().expect("main");
    let mut view = main.view.clone();
    let changes = view.changes.clone();
    for beside in std::sync::Arc::make_mut(&mut view.beside).values_mut() {
        beside.changes.clone_from(&changes);
    }
    main.show_at_once(view);
}

/// The tab just opened goes below its conversation: the next one neither takes its place nor
/// covers it, and the panel is of one thread alone.
fn beside(app: &mut App) {
    let main = app.main_mut().expect("main");
    let pane = main.tab_pane().expect("the new tab's pane");
    let tab = pane.active.clone().expect("it");
    main.keep_tab(&tab);
    if main.window_stands(&tab) != Some(Where::Below) {
        main.move_windows(&[tab], Where::Below);
    }
}

/// Two servers can give their panes the same key: the second server's is drawn last.
fn path_of(runtime: &mut Runtime<App>, pane: PaneId, key: &str, last: bool) -> String {
    let place = there(runtime, pane, |main| main.pane_key());
    let (inside, end) = (format!("{place}/"), format!("/{key}"));
    let elements = runtime.elements();
    let paths = elements.iter().map(|one| &*one.path);
    let mut found = paths.filter(|path| path.contains(&inside) && path.ends_with(&end));
    let found = if last {
        found.next_back()
    } else {
        found.next()
    };
    if let Some(found) = found {
        return found.to_owned();
    }
    let all = elements.iter().map(|one| &*one.path);
    let has: Vec<_> = all.filter(|path| path.ends_with(&end)).collect();
    panic!("no {key} in {place}; has it {has:#?}")
}

fn press(runtime: &mut Runtime<App>, pane: PaneId, key: &str, last: bool) {
    let path = path_of(runtime, pane, key, last);
    runtime.click(&path);
    settle(runtime);
}

fn types(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// How often each of the letters typed below is in a text.
fn count(text: &str) -> [usize; 3] {
    ['7', '8', '9'].map(|letter| text.matches(letter).count())
}

/// In the second, then in the first, then in the second again.
fn written_in_turn(panes: &mut Panes, key: &str, text: fn(&Main) -> String) {
    let (runtime, [a, b]) = (&mut panes.0, panes.1);
    for (pane, words) in [(b, "77"), (a, "88"), (b, "99")] {
        press(runtime, pane, key, pane == b);
        types(runtime, words);
    }
    let texts = [a, b].map(|pane| there(runtime, pane, |main| count(&text(main))));
    assert_eq!(texts, [[0, 2, 0], [2, 0, 2]], "{key}");
}

/// Each server's thread has its own tab of a page. What is written on it stays with the server: in the second, then in the first, then in the second again.
/// `then` is done where a server has just opened it, with whether that is for the first time.
fn written_on_the_page_in_turn(
    page: Page,
    then: fn(&mut Main, bool),
    key: &str,
    text: fn(&Main) -> String,
) {
    let mut runtime = of_two_servers();
    let servers @ [a, b] = ["env-desk", "env-tower"];
    for (server, words, new) in [(b, "77", true), (a, "88", true), (b, "99", false)] {
        let main = runtime.state.screen_of_mut(server).expect("the server");
        main.open_page(page);
        then(main, new);
        settle(&mut runtime);
        let main = runtime.state.screen_of_mut(server).expect("the server");
        assert_eq!(main.page(), Some(page), "of {server}");
        let pane = main.pane();
        press(&mut runtime, pane, key, true);
        types(&mut runtime, words);
        let layout = main_of(&runtime).layout().expect("the tabs");
        let pages = { layout.tabs() }.filter(|tab| matches!(tab.content, Content::Page { .. }));
        let expected = if words == "77" { 1 } else { 2 };
        assert_eq!(pages.count(), expected, "{key}");
    }
    let texts = servers.map(|server| {
        let main = runtime.state.screen_of_mut(server).expect("the server");
        count(&text(main))
    });
    assert_eq!(texts, [[0, 2, 0], [2, 0, 2]], "{key}");
}

#[test]
fn a_search_of_the_pull_requests_is_its_own_servers() {
    written_on_the_page_in_turn(
        Page::Pulls,
        |_, _| {},
        "pull-search",
        |main| main.pulls.search.text.clone(),
    );
}

#[test]
fn a_search_of_the_issues_is_its_own_servers() {
    written_on_the_page_in_turn(
        Page::Issues,
        |_, _| {},
        "issue-search",
        |main| main.issues.search.text.clone(),
    );
}

/// The issue with the field for a comment. A page that comes back has put that away, and pressing
/// "Comment" brings what was written.
fn an_issue(main: &mut Main, new: bool) {
    if !new {
        let id = main.issues.selected().expect("the issue").to_owned();
        main.write_comment(&id);
        return;
    }
    let listed = issues_scenes::listing(vec![issues_scenes::detail()]);
    issues_scenes::answer(main, "issues.list", Ok(listed));
    let listing = main.issues.listing();
    let first = listing.and_then(|listing| listing.entries.first().cloned());
    main.select_issue(&first.expect("an issue"));
    issues_scenes::answer(main, "issues.detail", Ok(issues_scenes::detail()));
    let id = main.issues.selected().expect("the issue").to_owned();
    main.write_comment(&id);
}

#[test]
fn a_comment_on_an_issue_is_its_own_servers() {
    written_on_the_page_in_turn(Page::Issues, an_issue, "issue-comment-field", |main| {
        main.issues.comment.text.clone()
    });
}

#[test]
fn a_filter_of_the_workflows_is_its_own_servers() {
    written_on_the_page_in_turn(
        Page::Workflows,
        |main, new| {
            if new {
                workflows_scenes::listed(main);
            }
        },
        "workflows-filter",
        |main| main.workflows.filter.text.clone(),
    );
}

#[test]
fn a_message_and_its_send_button_are_their_own_panes() {
    let mut panes = of_two_threads(|_| {});
    let draft = |main: &Main| main.draft.text.clone();
    written_in_turn(&mut panes, "message", draft);
    let (mut runtime, [a, b]) = panes;
    press(&mut runtime, b, "send", true);
    let left = [a, b].map(|pane| there(&mut runtime, pane, |main| count(&draft(main))));
    assert_eq!(left, [[0, 2, 0], [0, 0, 0]]);
}

/// A press on the address takes the whole of it, so each time the words replace what is there.
#[test]
fn an_address_is_its_own_panes() {
    let mut runtime = scene_in("beside-two", ROOM, || scenes::NOW);
    let [(a, _), (b, _)] = with_pages(&mut runtime);
    for (pane, words) in [(b, "77"), (a, "88"), (b, "99")] {
        press(&mut runtime, pane, "browser-address-first", false);
        types(&mut runtime, words);
        let text = there(&mut runtime, pane, |main| main.page.address.text.clone());
        assert_eq!(text, words);
    }
    let other = there(&mut runtime, a, |main| count(&main.page.address.text));
    assert_eq!(other[2], 0);
}

#[test]
fn a_comment_on_a_line_is_its_own_panes() {
    let open = |app: &mut App| {
        folders_known(app);
        diff_scenes::commented(app);
        beside(app);
    };
    let mut panes = of_two_threads(open);
    let [a, b] = panes.1;
    let seen = [a, b].map(|pane| {
        there(&mut panes.0, pane, |main| {
            let tabs = main.tab_pane().map(|pane| pane.tabs.len());
            let shown = format!("{:?} {:?}", main.thread_id(), main.surface());
            let writing = main.writing_line_comment().is_some();
            (shown, main.diff_files().len(), writing, tabs)
        })
    });
    assert!(seen.iter().all(|one| one.2), "{seen:?} {:?}", [a, b]);
    written_in_turn(&mut panes, "diff-comment", |main| {
        let writing = main.writing_line_comment().expect("a comment");
        writing.text.text.clone()
    });
}
