//! Links of answers: what opens where, the chips of thread links and the cards.

use std::cell::Cell;

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::links::{Followed, Said};
use talia_native::app::pages::Page;
use talia_native::app::pull_code::Tab;
use talia_native::app::right::Surface;
use talia_native::{SIZE, host_with, issues_scenes, pulls_scenes, scenes};
use talia_native::{pull_code_scenes, pull_guide_scenes, pull_timeline_scenes};
use talia_native_client::client::Event;
use talia_native_client::thread::Kind;
use talia_native_client::{Action, Refusal, Store, preferences};
use talia_native_testing::{Home, Server, call};

use crate::pull_review::reach;
use crate::pulls::{press, row};
use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, scene_timed, settle};

const PULL: &str = "https://github.com/harbour/lighthouse/pull/44";
const ISSUE: &str = "https://github.com/harbour/lighthouse/issues/41";
const PAGE: &str = "https://example.com/tides";

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| one.accessible_name.is_some_and(|name| name.contains(words)))
}

/// The requests of this method.
fn asked(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, value: Value) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Ok(value),
        });
    });
    settle(runtime);
}

/// The pointer onto a link, as a person rests it.
fn rest_on(runtime: &mut Runtime<App>, url: &str) {
    let (x, y) = runtime.find(url).unwrap_or_else(|| panic!("no {url}"));
    runtime.pointer_move(x, y);
    runtime.frame(FRAME);
}

#[test]
fn a_pull_request_link_opens_beside_the_thread() {
    let mut runtime = scene("links");
    click(&mut runtime, PULL);
    let surface = main_of(&runtime).surface().cloned();
    assert_eq!(
        surface,
        Some(Surface::PullRequest {
            project: Some("p1".into()),
            host: Some("github.com".into()),
            repository: "harbour/lighthouse".into(),
            number: 44,
        })
    );
    assert!(runtime.take_url_requests().is_empty());
}

#[test]
fn an_issue_link_opens_the_issue_and_a_page_the_browser() {
    let mut runtime = scene("links");
    click(&mut runtime, ISSUE);
    let surface = main_of(&runtime).surface().cloned();
    assert!(
        matches!(&surface, Some(Surface::Issue { key, .. }) if key == "41"),
        "{surface:?}"
    );
    assert!(runtime.take_url_requests().is_empty());
    click(&mut runtime, PAGE);
    assert_eq!(runtime.take_url_requests(), [PAGE]);
}

#[test]
fn a_thread_link_says_the_threads_title_and_opens_it() {
    let mut runtime = scene("links");
    let title = {
        let shell = &main_of(&runtime).view.shell;
        shell.thread("t4").expect("t4").title.clone()
    };
    assert!(says(&runtime, &title), "no chip with {title}");
    assert!(says(&runtime, "Thread no longer available"));
    assert_eq!(
        asked(&runtime, "orchestration.getThreadLinkMetadata").len(),
        1
    );
    click(&mut runtime, "t3-thread://v1/t4");
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
}

#[test]
fn a_thread_title_with_brackets_shows_as_it_is_and_opens_the_thread() {
    let mut runtime = scene("links-brackets");
    assert!(says(&runtime, r"[Lamp] Keep (again) \ the $5 oil_can [2]"));
    assert!(says(&runtime, "[Buoys] a (lost) $5 title"));
    assert!(!says(&runtime, r"\[") && !says(&runtime, r"\("));
    click(&mut runtime, "t3-thread://v1/t4");
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
}

#[test]
fn with_command_held_a_link_goes_to_the_browser() {
    let mut runtime = scene("links");
    runtime.physical_input(rune::PhysicalInput::Key {
        key: rune::PhysicalKeyCode::SuperLeft,
        mods: rune::Mods::CMD,
        pressed: true,
        repeat: false,
        text: None,
        consumed_mods: rune::Mods::default(),
    });
    settle(&mut runtime);
    let before = main_of(&runtime).surface().cloned();
    click(&mut runtime, PULL);
    assert_eq!(runtime.take_url_requests(), [PULL]);
    assert_eq!(main_of(&runtime).surface().cloned(), before);
}

/// A chip says a title where the answer was written with other words: a quote over it must be
/// found, and quotes what was written.
#[test]
fn a_quote_over_a_thread_chip_quotes_what_was_written() {
    let mut runtime = scene("links");
    runtime.update(|_, tx| tx.select_all_text("text:said"));
    for _ in 0..3 {
        runtime.frame(FRAME);
    }
    settle(&mut runtime);
    let quote = main_of(&runtime).citable().expect("nothing to cite");
    let text = &quote.selector.text;
    assert!(
        text.contains("The way there is in old name, the tables"),
        "{text}"
    );
    assert!(
        text.contains("and t3-thread://v1/nowhere is what"),
        "{text}"
    );
}

thread_local! {
    static CLOCK: Cell<i64> = const { Cell::new(talia_native::scenes::NOW) };
}

fn later(runtime: &mut Runtime<App>, millis: i64) {
    CLOCK.with(|clock| clock.set(clock.get() + millis));
    for _ in 0..4 {
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        runtime.frame(FRAME);
    }
}

#[test]
fn a_card_asks_the_server_only_for_the_link_under_the_pointer_and_not_again_at_once() {
    let mut runtime = scene_timed("links", || CLOCK.with(Cell::get));
    assert!(asked(&runtime, "pullRequests.preview").is_empty());
    rest_on(&mut runtime, PULL);
    assert!(
        asked(&runtime, "pullRequests.preview").is_empty(),
        "too soon"
    );
    later(&mut runtime, 400);
    let calls = asked(&runtime, "pullRequests.preview");
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        json!({"projectId": "p1", "host": "github.com",
               "repository": "harbour/lighthouse", "number": 44})
    );
    answer(
        &mut runtime,
        calls[0].0,
        json!({"projectId": "p1", "repository": "harbour/lighthouse", "number": 44,
               "title": "Keep the lamp's state on disk", "url": PULL,
               "author": {"login": "juno", "name": "Juno Berg"}, "state": "merged",
               "isDraft": false, "createdAt": "2026-12-21T09:00:00.000Z"}),
    );
    assert!(says(&runtime, "Keep the lamp's state on disk"));
    assert!(says(&runtime, "Juno Berg (@juno)") && says(&runtime, "Merged"));
    // Away and back: the card goes, and is there again without asking.
    runtime.pointer_move(2.0, 2.0);
    runtime.frame(FRAME);
    later(&mut runtime, 200);
    assert!(!says(&runtime, "Juno Berg (@juno)"));
    rest_on(&mut runtime, PULL);
    later(&mut runtime, 400);
    assert!(says(&runtime, "Juno Berg (@juno)"));
    assert_eq!(asked(&runtime, "pullRequests.preview").len(), 1);
}

/// The pointer goes from the link and comes back to it after `wait`.
fn away_and_back(runtime: &mut Runtime<App>, url: &str, wait: i64) {
    runtime.pointer_move(2.0, 2.0);
    runtime.frame(FRAME);
    later(runtime, wait);
    rest_on(runtime, url);
    later(runtime, 400);
}

fn refuse(runtime: &mut Runtime<App>, number: u64) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Err(Refusal {
                tag: "PullRequestOperationError".to_owned(),
                text: "Not now.".to_owned(),
            }),
        });
    });
    settle(runtime);
}

#[test]
fn a_card_that_opens_a_minute_later_is_read_again_and_shows_what_it_had_meanwhile() {
    let preview = |state: &str| {
        json!({"projectId": "p1", "repository": "harbour/lighthouse", "number": 44,
               "title": "Keep the lamp's state on disk", "url": PULL,
               "author": {"login": "juno", "name": "Juno Berg"}, "state": state,
               "isDraft": false, "createdAt": "2026-12-21T09:00:00.000Z"})
    };
    let mut runtime = scene_timed("links", || CLOCK.with(Cell::get));
    let previews = |runtime: &Runtime<App>| asked(runtime, "pullRequests.preview");
    rest_on(&mut runtime, PULL);
    later(&mut runtime, 400);
    let number = previews(&runtime)[0].0;
    answer(&mut runtime, number, preview("open"));
    assert!(says(&runtime, "Open"));

    away_and_back(&mut runtime, PULL, 50_000);
    assert_eq!(previews(&runtime).len(), 1);
    away_and_back(&mut runtime, PULL, 10_000);
    assert_eq!(previews(&runtime).len(), 2);
    assert!(says(&runtime, "Juno Berg (@juno)"), "what it had stays");
    // One question at a time.
    away_and_back(&mut runtime, PULL, 70_000);
    assert_eq!(previews(&runtime).len(), 2);

    // It fails: what it had stays, and the next card asks again.
    let number = previews(&runtime)[1].0;
    refuse(&mut runtime, number);
    assert!(says(&runtime, "Juno Berg (@juno)"));
    away_and_back(&mut runtime, PULL, 1_000);
    let number = previews(&runtime)[2].0;
    answer(&mut runtime, number, preview("merged"));
    assert!(says(&runtime, "Merged"));
    away_and_back(&mut runtime, PULL, 1_000);
    assert_eq!(previews(&runtime).len(), 3);
}

#[test]
fn an_issues_card_is_read_again_after_half_a_minute() {
    let mut runtime = scene_timed("links", || CLOCK.with(Cell::get));
    rest_on(&mut runtime, ISSUE);
    later(&mut runtime, 400);
    let details = |runtime: &Runtime<App>| asked(runtime, "issues.detail");
    let number = details(&runtime)[0].0;
    answer(&mut runtime, number, issues_scenes::detail());
    away_and_back(&mut runtime, ISSUE, 25_000);
    assert_eq!(details(&runtime).len(), 1);
    away_and_back(&mut runtime, ISSUE, 5_000);
    assert_eq!(details(&runtime).len(), 2);
}

/// The one call these links make that the app did not make before, against the server: an
/// archived thread is not in the list, so its title has to be asked for.
#[test]
fn an_archived_threads_title_is_asked_of_the_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link, session) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server
            .create_thread(&session, "two", "Old lamp notes")
            .await;
        let archive = json!({
            "type": "thread.archive", "commandId": "archive-two", "threadId": "two",
        });
        call(&session, "orchestration.dispatchCommand", &archive).await;
        server.create_thread(&session, "three", "Tide tables").await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link, session)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    // The list opens the newest thread first: "one".
    runtime.click("message");
    enter(
        &mut runtime,
        "see <t3-thread://v1/two>, <t3-thread://v1/three> and <t3-thread://v1/nowhere>",
    );
    until(&mut runtime, "the titles", |runtime| {
        let chips = "see Old lamp notes, Tide tables and Thread no longer available";
        says(runtime, &format!("You said: {chips}"))
    });
    // A thread of the list gets another title: its chip follows.
    let rename = json!({
        "type": "thread.metadata.update", "commandId": "rename-three", "threadId": "three",
        "title": "Tides of the year",
    });
    tokio.block_on(call(&session, "orchestration.dispatchCommand", &rename));
    until(&mut runtime, "the new title", |runtime| {
        says(
            runtime,
            "You said: see Old lamp notes, Tides of the year and",
        )
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Parts open as they are written, close and open when pressed, one without the other.
#[test]
fn a_collapsible_part_opens_and_closes() {
    let mut runtime = scene("links-details");
    assert!(!says(&runtime, "The lamp went out at dusk."));
    assert!(says(&runtime, "Write the state down"));
    assert!(!says(&runtime, "Paint the door."));
    assert!(says(&runtime, "That is all."));
    let title = "The log of the first try";
    let press = |runtime: &mut Runtime<App>, name: &str| {
        runtime.click_by_role("button", name);
        settle(runtime);
    };
    press(&mut runtime, title);
    assert!(says(&runtime, "The lamp went out at dusk."));
    assert!(!says(&runtime, "Paint the door."));
    press(&mut runtime, "Later");
    assert!(says(&runtime, "Paint the door."));
    press(&mut runtime, "What is left");
    assert!(!says(&runtime, "Write the state down") && !says(&runtime, "Paint the door."));
    assert!(says(&runtime, "That is all."));
}

fn entries(runtime: &Runtime<App>) -> Vec<String> {
    let entries = main_of(runtime).link_menu_entries(true).into_iter();
    entries.map(|(_, words)| words).collect()
}

fn menu_of(address: &'static str) -> Runtime<App> {
    let mut runtime = scene("links-details");
    let (x, y) = runtime
        .find(address)
        .unwrap_or_else(|| panic!("no {address}"));
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(&mut runtime);
    runtime
}

/// The web app's entries in its order.
#[test]
fn a_right_press_on_a_link_and_on_a_file_link_lists_what_the_web_app_does() {
    let runtime = menu_of(PAGE);
    assert_eq!(
        entries(&runtime),
        [
            "Open in integrated browser",
            "Open in system browser",
            "Copy Link"
        ]
    );
    let runtime = menu_of("src/lamp.rs:12");
    let listed = entries(&runtime);
    let reveal = listed.iter().find(|words| words.starts_with("Reveal in"));
    let reveal = reveal.cloned().unwrap_or_default();
    assert_eq!(
        listed,
        [
            "Open diff",
            "Open in Zed",
            &reveal,
            "Download",
            "Copy relative path",
            "Copy full path"
        ]
    );
    let runtime = menu_of("notes/chart.html");
    assert!(
        entries(&runtime)
            .iter()
            .any(|words| words == "Open in integrated browser")
    );
    let runtime = menu_of("notes/dusk.png");
    assert_eq!(entries(&runtime)[0], "Preview media");
}

#[test]
fn an_entry_of_the_menu_does_what_it_says() {
    let mut runtime = menu_of(PAGE);
    runtime.click_by_role("menuitem", "Open in system browser");
    settle(&mut runtime);
    assert_eq!(runtime.take_url_requests(), [PAGE]);
    assert!(main_of(&runtime).link_menu().is_none());
    let mut runtime = menu_of("src/lamp.rs:12");
    runtime.click_by_role("menuitem", "Open diff");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).surface().cloned(), Some(Surface::Diff));
    assert_eq!(asked(&runtime, "orchestration.getTurnDiff").len(), 1);
}

#[test]
fn a_link_to_a_comment_or_a_commit_shows_it_on_the_card() {
    let runtime = scene("links-comment");
    assert!(says(&runtime, "mira") && says(&runtime, "commented"));
    assert!(says(
        &runtime,
        "The state is written before the switch is confirmed. If the relay fails, the lamp \
         stays dark and the file says it is lit."
    ));
    assert!(!says(&runtime, "Keep the lamp's state on disk"));
    let runtime = scene("links-commit");
    assert!(says(
        &runtime,
        "Write the lamp's state after the relay answers"
    ));
    assert!(says(&runtime, "4f0c2a9") && says(&runtime, "oskar"));
}

#[test]
fn a_linear_link_is_read_through_the_tracker_of_the_server() {
    let mut runtime = scene("links-linear");
    assert!(says(&runtime, "SEA-12"));
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(
        main.follow_link("https://linear.app/harbour/issue/SEA-12/lamp", false),
        Followed::Done
    );
    // Another workspace's link is an ordinary one.
    let elsewhere = "https://linear.app/pier/issue/SEA-12";
    assert_eq!(
        main.follow_link(elsewhere, false),
        Followed::Browser(elsewhere.to_owned())
    );
}

#[test]
fn links_are_opened_where_the_settings_say() {
    let mut runtime = scene("links-details");
    let choose = |runtime: &mut Runtime<App>, id: &str, value: Value| {
        let setting = preferences::setting(id).expect(id);
        runtime.state.set_setting(setting, value);
    };
    let follow = |runtime: &mut Runtime<App>, url: &str| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.follow_link(url, false)
    };
    let browser = |url: &str| Followed::Browser(url.to_owned());
    // As the app comes: a page goes to the computer's browser, a pull request opens here.
    assert_eq!(follow(&mut runtime, PAGE), browser(PAGE));
    assert_eq!(follow(&mut runtime, PULL), Followed::Done);

    choose(&mut runtime, "pullRequestLinksOpenInApp", json!(false));
    assert_eq!(follow(&mut runtime, PULL), browser(PULL));

    choose(&mut runtime, "browserLinkTarget", json!("app"));
    let before = opened(&runtime).len();
    assert_eq!(follow(&mut runtime, PAGE), Followed::Done);
    assert_eq!(follow(&mut runtime, PULL), Followed::Done);
    let after = opened(&runtime);
    assert_eq!(after.len(), before + 2);
    assert_eq!(after[before], PAGE);
    // The key that asks for the computer's browser still gets it.
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(main.follow_link(PAGE, true), browser(PAGE));
}

/// The pages the server's browser was asked to open.
fn opened(runtime: &Runtime<App>) -> Vec<String> {
    let page = |action: &Action| match action {
        Action::Call { call, .. } if call.method == "preview.open" => {
            call.payload["url"].as_str().map(str::to_owned)
        }
        _ => None,
    };
    actions(runtime).iter().filter_map(page).collect()
}

#[test]
fn a_path_in_code_opens_the_file_and_other_code_is_no_link() {
    let mut runtime = scene("links-paths");
    let links: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter(|one| one.role == "link")
        .filter_map(|one| one.accessible_name)
        .collect();
    for path in [
        "src/lamp.rs:12",
        "docs/notes.md",
        "data/tides.csv",
        "~/.config/lamp/settings.toml",
    ] {
        assert!(links.iter().any(|name| name == path), "{path}: {links:?}");
    }
    for code in ["cargo test", "and/or", "example.com/index.html", "lamp.rs"] {
        assert!(!links.iter().any(|name| name == code), "{code}");
    }
    click(&mut runtime, "src/lamp.rs:12");
    answer_last(
        &mut runtime,
        "filesystem.getMetadata",
        json!({"entries": [{"kind": "file"}]}),
    );
    let surface = main_of(&runtime).surface().cloned();
    assert_eq!(surface, Some(Surface::File("src/lamp.rs".into())));
    click(&mut runtime, "/home/keeper/.config/lamp/settings.toml");
    let surface = main_of(&runtime).surface().cloned();
    assert_eq!(
        surface,
        Some(Surface::File(
            "/home/keeper/.config/lamp/settings.toml".into()
        ))
    );
    assert!(runtime.take_url_requests().is_empty());
}

/// The page of issues with one beside the list, whose text has links.
fn issue_page() -> Runtime<App> {
    let mut runtime = scene("links");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_page(Page::Issues);
        let mut detail = issues_scenes::detail();
        detail["body"] = json!(format!(
            "Seen in [the fix]({PULL}), as in [the first one]({ISSUE}) and on [the page]({PAGE})."
        ));
        let entry = issues_scenes::detail();
        issues_scenes::answer(main, "issues.list", Ok(issues_scenes::listing(vec![entry])));
        let listing = main.issues.listing().expect("the list");
        let first = listing.entries[0].clone();
        main.select_issue(&first);
        issues_scenes::answer(main, "issues.linkedThreads", Ok(json!({"threads": []})));
        issues_scenes::answer(main, "issues.detail", Ok(detail));
    });
    settle(&mut runtime);
    runtime
}

fn panel_pull(runtime: &Runtime<App>) -> Option<String> {
    main_of(runtime).panel_pull().map(|one| one.key())
}

/// `IssuesPage`: the links of what is open there stay in the app, a pull request beside the list.
#[test]
fn a_link_on_the_issues_page_opens_beside_its_list() {
    let mut runtime = issue_page();
    click(&mut runtime, PAGE);
    assert_eq!(runtime.take_url_requests(), [PAGE]);
    assert_eq!(main_of(&runtime).page(), Some(Page::Issues));
    click(&mut runtime, PULL);
    assert!(runtime.take_url_requests().is_empty());
    assert_eq!(main_of(&runtime).page(), Some(Page::Issues));
    let harbour = "github.com:harbour/lighthouse#44";
    assert_eq!(panel_pull(&runtime).as_deref(), Some(harbour));

    // The pull request's own text names the issue.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut detail = pulls_scenes::detail();
        detail["body"] = json!(format!("Closes [it]({ISSUE})."));
        issues_scenes::answer(main, "pullRequests.detail", Ok(detail));
    });
    settle(&mut runtime);
    click(&mut runtime, ISSUE);
    assert!(runtime.take_url_requests().is_empty());
    let main = main_of(&runtime);
    assert_eq!(main.page(), Some(Page::Issues));
    let selected = main.issues.selected().and_then(|id| main.issues.opened(id));
    assert_eq!(selected.map(|one| one.reference.key.as_str()), Some("41"));
}

#[test]
fn a_pull_request_linked_to_an_issue_opens_beside_the_list_and_beside_a_thread_on_its_host() {
    let linked = "https://github.com/Harbour/Lighthouse/pull/44";
    let mut runtime = issue_page();
    click(&mut runtime, "pull:#44");
    assert!(runtime.take_url_requests().is_empty());
    assert_eq!(main_of(&runtime).page(), Some(Page::Issues));
    let harbour = "github.com:Harbour/Lighthouse#44";
    assert_eq!(panel_pull(&runtime).as_deref(), Some(harbour));
    let mut runtime = scene("issue-beside");
    click(&mut runtime, "pull:#44");
    assert_eq!(runtime.take_url_requests(), [linked]);
}

#[test]
fn a_right_press_on_a_link_of_a_page_has_a_menu_too() {
    let press = |runtime: &mut Runtime<App>| {
        let (x, y) = runtime.find(PULL).expect("the link");
        runtime.secondary_down(x, y);
        runtime.secondary_up(x, y);
        settle(runtime);
    };
    let mut runtime = issue_page();
    press(&mut runtime);
    // No thread to link it to, and none whose browser could show it.
    assert_eq!(entries(&runtime), ["Open in system browser", "Copy Link"]);
    runtime.click_by_role("menuitem", "Open in system browser");
    settle(&mut runtime);
    assert_eq!(runtime.take_url_requests(), [PULL]);
    assert!(main_of(&runtime).link_menu().is_none());
}

/// Where the words of a link name another host than its address.
fn disguised(address: &str) -> String {
    format!("[github.com/safe](https://evil.invalid/{address})")
}

/// The address of the link `address` is said while the pointer rests on it, and not before.
fn shows_address(runtime: &mut Runtime<App>, address: &str) {
    let url = format!("https://evil.invalid/{address}");
    let found = runtime.find(&url).unwrap_or_else(|| panic!("no {url}"));
    if !(100.0..750.0).contains(&found.1) {
        runtime.wheel(found.0, 450.0, 450.0 - found.1);
        settle(runtime);
    }
    assert!(!says(runtime, &url), "{url} is said before");
    rest_on(runtime, &url);
    later(runtime, 400);
    assert!(says(runtime, &url), "no address of {url}");
    runtime.pointer_move(2.0, 2.0);
    runtime.frame(FRAME);
    later(runtime, 200);
    assert!(!says(runtime, &url), "{url} stays");
}

#[test]
fn a_pull_requests_words_show_where_their_links_lead() {
    let mut detail = pull_timeline_scenes::detail();
    detail["body"] = format!("{} or {}", disguised("one"), disguised("two")).into();
    let mut activity = pull_timeline_scenes::activity();
    activity["comments"][0]["body"] = disguised("review").into();
    activity["comments"].as_array_mut().expect("comments").push(
        json!({"id": "c9", "kind": "issue-comment", "author": {"login": "bea"},
            "body": disguised("comment"), "createdAt": "2026-12-20T16:00:00.000Z"}),
    );
    activity["reviewThreads"][0]["comments"][0]["body"] = disguised("line").into();
    let mut runtime = scene_timed("pulls", || CLOCK.with(Cell::get));
    press(&mut runtime, &row(44));
    let main = runtime.state.main_mut().expect("the main screen");
    scenes::answer_pull(main, &detail, &activity);
    settle(&mut runtime);
    // Two in one line: each says its own.
    rest_on(&mut runtime, "https://evil.invalid/two");
    later(&mut runtime, 400);
    assert!(says(&runtime, "https://evil.invalid/two"));
    assert!(!says(&runtime, "https://evil.invalid/one"));
    runtime.pointer_move(2.0, 2.0);
    runtime.frame(FRAME);
    later(&mut runtime, 200);
    for place in ["one", "two", "comment", "line"] {
        shows_address(&mut runtime, place);
    }
    // A review is a line until opened, and its words there are not links.
    let line = (runtime.elements().into_iter())
        .filter_map(|one| one.key)
        .find(|key| key.contains("pull-entry:"))
        .expect("the review's line");
    reach(&mut runtime, &line);
    shows_address(&mut runtime, "review");
    let main = runtime.state.main_mut().expect("the main screen");
    main.choose_pull_tab(Tab::Timeline);
    settle(&mut runtime);
    // The timeline has reviews, not comments; one may be shut as well.
    if runtime.find("https://evil.invalid/review").is_none() {
        let line = (runtime.elements().into_iter())
            .filter_map(|one| one.key)
            .find(|key| key.contains("pull-timeline-toggle:"))
            .expect("the review's line");
        reach(&mut runtime, &line);
    }
    shows_address(&mut runtime, "review");
}

#[test]
fn a_review_guides_words_show_where_their_links_lead() {
    let mut guide = pull_guide_scenes::answer();
    let stop = &mut guide["guide"]["stops"][0];
    stop["summary"] = disguised("summary").into();
    stop["attention"]["note"] = disguised("attention").into();
    stop["notes"][0]["body"] = disguised("note").into();
    let mut runtime = scene_timed("pulls", || CLOCK.with(Cell::get));
    runtime.update(move |app, _| {
        pull_guide_scenes::open(app, false, &pull_code_scenes::lines_detail());
        let main = app.main_mut().expect("the main screen");
        issues_scenes::answer(main, "pullRequests.reviewGuide", Ok(guide.clone()));
    });
    settle(&mut runtime);
    for place in ["summary", "attention", "note"] {
        shows_address(&mut runtime, place);
    }
}

#[test]
fn an_issues_words_show_where_their_links_lead() {
    let mut detail = issues_scenes::detail();
    detail["body"] = disguised("body").into();
    detail["comments"][0]["body"] = disguised("comment").into();
    let mut runtime = scene_timed("issues", || CLOCK.with(Cell::get));
    press(
        &mut runtime,
        "issue:github github.com harbour/lighthouse 41",
    );
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, "issues.detail", Ok(detail));
    settle(&mut runtime);
    for place in ["body", "comment"] {
        shows_address(&mut runtime, place);
    }
}

#[test]
fn a_linear_link_is_read_when_the_configuration_comes_after_the_answer() {
    let mut runtime = scene("links-details");
    let trackers = |runtime: &Runtime<App>| {
        (actions(runtime).iter())
            .filter(|action| {
                matches!(action, Action::Call { call, .. } if call.method == "issueTrackers.list")
            })
            .count()
    };
    let issues = |runtime: &mut Runtime<App>, on: bool| {
        let main = runtime.state.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["issues"] = on.into();
        main.set_config(&config);
        settle(runtime);
    };
    issues(&mut runtime, false);
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        let mut items = thread.items.to_vec();
        for item in &mut items {
            let mut one = (**item).clone();
            if let Kind::Assistant { text, .. } = &mut one.kind {
                *text = "See https://linear.app/harbour/issue/SEA-12/lamp".into();
            }
            *item = std::sync::Arc::new(one);
        }
        thread.items = items.into();
        view.thread = Some(std::sync::Arc::new(thread));
        main.show(view, tx);
    });
    settle(&mut runtime);
    assert_eq!(trackers(&runtime), 0);
    // The server's configuration says late that it reads issues.
    issues(&mut runtime, true);
    assert_eq!(trackers(&runtime), 1);
}

/// A name in code is looked for as one in a link is.
#[test]
fn a_files_name_in_code_opens_the_file_where_it_is() {
    let mut runtime = scene("links-paths");
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        let mut items = thread.items.to_vec();
        for item in &mut items {
            let mut one = (**item).clone();
            if let Kind::Assistant { text, .. } = &mut one.kind {
                *text = "It is in `signal.rs:7`.".into();
            }
            *item = std::sync::Arc::new(one);
        }
        thread.items = items.into();
        view.thread = Some(std::sync::Arc::new(thread));
        main.show(view, tx);
    });
    settle(&mut runtime);
    click(&mut runtime, "signal.rs:7");
    answer_last(
        &mut runtime,
        "projects.searchEntries",
        found(&["src/signal.rs"]),
    );
    let main = main_of(&runtime);
    assert_eq!(main.surface(), Some(&Surface::File("src/signal.rs".into())));
    assert_eq!(main.opened_line("src/signal.rs"), Some(7));
}

/// What the server answers a search.
fn found(paths: &[&str]) -> Value {
    let entries: Vec<Value> = { paths.iter() }
        .map(|path| json!({"path": path, "kind": "file"}))
        .collect();
    json!({ "entries": entries, "truncated": false })
}

/// The answer to the last request of this method.
fn answer_last(runtime: &mut Runtime<App>, method: &str, value: Value) {
    let (number, _) = asked(runtime, method).pop().expect(method);
    answer(runtime, number, value);
}

/// The answer that names `src/signal.rs`, without the panel.
fn naming() -> Runtime<App> {
    let mut runtime = scene("file-open");
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_surface("file:src/signal.rs");
    assert!(main.surface().is_none());
    settle(&mut runtime);
    runtime
}

fn follow(runtime: &mut Runtime<App>, url: &str) {
    let said = Said {
        item: Some("said"),
        beside: None,
    };
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(main.follow_link_of(said, url, false), Followed::Done);
    settle(runtime);
}

#[test]
fn a_link_with_a_files_name_alone_opens_the_file_where_it_is() {
    let mut runtime = naming();
    follow(&mut runtime, "signal.rs:7");
    let (_, search) = asked(&runtime, "projects.searchEntries")
        .pop()
        .expect("a search");
    assert_eq!(
        search,
        json!({"cwd": "/home/keeper/lighthouse", "query": "signal.rs", "limit": 25, "kind": "file"})
    );
    assert!(main_of(&runtime).surface().is_none());
    answer_last(
        &mut runtime,
        "projects.searchEntries",
        found(&["old/signal.rs.md", "src/signal.rs"]),
    );
    let main = main_of(&runtime);
    assert_eq!(main.surface(), Some(&Surface::File("src/signal.rs".into())));
    assert_eq!(main.opened_line("src/signal.rs"), Some(7));
}

#[test]
fn a_link_to_a_file_that_is_there_is_not_searched_for() {
    let mut runtime = naming();
    click(&mut runtime, "src/signal.rs:3");
    let (_, is_there) = asked(&runtime, "filesystem.getMetadata")
        .pop()
        .expect("whether it is there");
    assert_eq!(
        is_there,
        json!({"paths": ["/home/keeper/lighthouse/src/signal.rs"]})
    );
    answer_last(
        &mut runtime,
        "filesystem.getMetadata",
        json!({"entries": [{"kind": "file"}]}),
    );
    assert!(asked(&runtime, "projects.searchEntries").is_empty());
    let main = main_of(&runtime);
    assert_eq!(main.surface(), Some(&Surface::File("src/signal.rs".into())));
    assert_eq!(main.opened_line("src/signal.rs"), Some(3));
}

#[test]
fn a_link_of_a_side_chat_is_looked_for_where_its_agent_worked() {
    let mut runtime = scene("links-aside");
    click(&mut runtime, "Makefile:12");
    let nothing = json!({"entries": [null]});
    let last = |runtime: &Runtime<App>, method: &str| asked(runtime, method).pop().expect(method).1;
    // The chat's own folder, which is not the thread's.
    let (own, search) = asked(&runtime, "projects.searchEntries")
        .pop()
        .expect("a search");
    assert_eq!(search["cwd"], "/work/annex");
    answer(&mut runtime, own, found(&[]));
    let there = last(&runtime, "filesystem.getMetadata");
    assert_eq!(there, json!({"paths": ["/work/annex/Makefile"]}));
    answer_last(&mut runtime, "filesystem.getMetadata", nothing);
    // The server's other projects, then where its agent went.
    for (number, search) in asked(&runtime, "projects.searchEntries") {
        if number != own {
            assert_ne!(search["cwd"], "/work/annex");
            answer(&mut runtime, number, found(&[]));
        }
    }
    let there = last(&runtime, "filesystem.getMetadata");
    assert_eq!(there, json!({"paths": ["/work/harbour/Makefile"]}));
    answer_last(
        &mut runtime,
        "filesystem.getMetadata",
        json!({"entries": [{"kind": "file"}]}),
    );
    let main = main_of(&runtime);
    let path = "/work/harbour/Makefile";
    assert_eq!(main.surface(), Some(&Surface::File(path.into())));
    assert_eq!(main.opened_line(path), Some(12));
}

#[test]
fn what_is_opened_while_a_file_is_looked_for_stays() {
    let mut runtime = naming();
    follow(&mut runtime, "signal.rs");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_surface(Surface::Diff);
    settle(&mut runtime);
    answer_last(
        &mut runtime,
        "projects.searchEntries",
        found(&["src/signal.rs"]),
    );
    assert_eq!(main_of(&runtime).surface(), Some(&Surface::Diff));
}

/// The panel reads from the open thread's folder, so a file of the chat's is named in full.
#[test]
fn a_file_of_a_side_chats_own_folder_is_opened_from_there() {
    let mut runtime = scene("links-aside");
    click(&mut runtime, "Makefile:12");
    answer_last(
        &mut runtime,
        "projects.searchEntries",
        found(&["build/Makefile"]),
    );
    let main = main_of(&runtime);
    let path = "/work/annex/build/Makefile";
    assert_eq!(main.surface(), Some(&Surface::File(path.into())));
    assert_eq!(main.opened_line(path), Some(12));
}

fn right_press(runtime: &mut Runtime<App>, key: &str) {
    let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(runtime);
}

fn copied(runtime: &mut Runtime<App>) -> Option<String> {
    let main = runtime.state.main_mut().expect("the main screen");
    main.take_link_copy()
}

#[test]
fn an_entry_taken_before_the_file_is_found_waits_for_it() {
    let mut runtime = scene("links-aside");
    right_press(&mut runtime, "Makefile:12");
    runtime.click_by_role("menuitem", "Copy full path");
    settle(&mut runtime);
    assert!(main_of(&runtime).link_menu().is_none());
    assert_eq!(copied(&mut runtime), None);
    answer_last(
        &mut runtime,
        "projects.searchEntries",
        found(&["build/Makefile"]),
    );
    let path = "/work/annex/build/Makefile:12";
    assert_eq!(copied(&mut runtime).as_deref(), Some(path));
    assert_eq!(copied(&mut runtime), None);
}

#[test]
fn an_entry_is_of_the_path_as_written_when_the_search_fails() {
    let mut runtime = menu_of("src/lamp.rs:12");
    runtime.click_by_role("menuitem", "Copy relative path");
    settle(&mut runtime);
    assert_eq!(copied(&mut runtime), None);
    let (number, _) = asked(&runtime, "filesystem.getMetadata")
        .pop()
        .expect("whether it is there");
    runtime.update(move |app, _| {
        let refusal = Refusal {
            tag: "EnvironmentAuthorizationError".to_owned(),
            text: "The files may not be read.".to_owned(),
        };
        app.main_mut()
            .expect("the main screen")
            .heard(Event::Answered {
                number,
                answer: Err(refusal),
            });
    });
    settle(&mut runtime);
    assert_eq!(copied(&mut runtime).as_deref(), Some("src/lamp.rs:12"));
}

/// The row of a side chat's thread can come after its words.
#[test]
fn a_side_chats_picture_is_drawn_anew_when_its_folder_is_known() {
    let mut runtime = scene("links-aside-picture");
    let folder = |runtime: &mut Runtime<App>, cwd: &str| {
        let cwd = cwd.to_owned();
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            let shell = std::sync::Arc::make_mut(&mut main.view.shell);
            let row = shell.threads.iter_mut().find(|row| row.id == "aside");
            std::sync::Arc::make_mut(row.expect("the chat's row")).cwd = cwd;
        });
        settle(runtime);
    };
    assert!(says(&runtime, "Loading image"));
    folder(&mut runtime, "");
    assert!(says(&runtime, "Couldn't load the image “The dock”"));
    folder(&mut runtime, "/work/annex");
    assert!(says(&runtime, "Loading image"));
    assert!(!says(&runtime, "Couldn't load the image “The dock”"));
}

#[test]
fn a_threads_card_has_the_icon_of_its_project() {
    let mut runtime = scene_timed("links-icons", || CLOCK.with(Cell::get));
    crate::project_icons::give_fish(&mut runtime);
    let fish = |runtime: &Runtime<App>| {
        let texts = runtime.elements().into_iter().filter_map(|one| one.text);
        texts.filter(|one| one == "🐟").count()
    };
    let before = fish(&runtime);
    rest_on(&mut runtime, "t3-thread://v1/t4");
    later(&mut runtime, 400);
    assert_eq!(fish(&runtime), before + 1);
}
