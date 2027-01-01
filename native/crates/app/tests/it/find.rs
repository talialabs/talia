//! Filtering the threads by project, and searching inside messages.

use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::scenes::NOW;
use talia_native::{SIZE, host_with};
use talia_native_client::commits::pulls::Linked;
use talia_native_client::shell::Section;
use talia_native_client::{Action, Call, Event, Refusal, Store};
use talia_native_testing::{Home, PROJECT, Server};

use crate::held_keys::has_the_keyboard;
use crate::one_list::shift;
use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, goes_on, later, scene, scene_timed, settle};

fn typed(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// The search field with `words` in it.
pub(crate) fn searching(words: &str) -> Runtime<App> {
    let mut runtime = scene_timed("tools", goes_on);
    runtime.click("search");
    settle(&mut runtime);
    typed(&mut runtime, words);
    runtime
}

fn searches(runtime: &Runtime<App>) -> Vec<(u64, Call)> {
    let asked = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "orchestration.searchThreads" => {
            Some((*number, call.clone()))
        }
        _ => None,
    });
    asked.collect()
}

/// Lets the time pass for which the field rests.
fn rest(runtime: &mut Runtime<App>, after: i64) {
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .search_tick(NOW + after);
    });
    settle(runtime);
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    runtime.update(|_, _| ());
    settle(runtime);
}

fn found(thread: &str, source: &str, snippet: &str, message: &str) -> Value {
    json!({"threadId": thread, "projectId": "p1", "source": source, "snippet": snippet,
        "messageCreatedAt": null, "quality": 1.25, "hits": 1, "messageId": message})
}

fn names(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    elements.filter_map(|one| one.accessible_name).collect()
}

fn listed(runtime: &Runtime<App>) -> Vec<String> {
    let rows = main_of(runtime).search_results().rows;
    rows.iter().map(|row| row.thread.id.clone()).collect()
}

#[test]
fn messages_are_asked_for_once_the_field_rests() {
    let mut runtime = searching("lamp");
    // The title is found at once; nothing is asked yet.
    assert_eq!(listed(&runtime), ["t4"]);
    assert!(searches(&runtime).is_empty());
    rest(&mut runtime, 100);
    assert!(searches(&runtime).is_empty());
    rest(&mut runtime, 120);
    let asked = searches(&runtime);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1.payload, json!({"query": "lamp"}));

    let matches = json!({"matches": [found("t6", "user", "Which lamp is lit?", "m")]});
    answer(&mut runtime, asked[0].0, Ok(matches));
    assert_eq!(listed(&runtime), ["t4", "t6"]);
    assert!(runtime.find("found:t6").is_some());
    assert!(
        names(&runtime)
            .iter()
            .any(|name| name == "Which lamp is lit?")
    );
    // The shelves and cards give way to the results.
    assert!(runtime.find("thread-list").is_some() && runtime.find("Settled").is_none());
}

#[test]
fn threads_are_found_and_ordered_as_the_command_palette_ranks_them() {
    let found = |words: &str| {
        let mut runtime = scene("tools");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let shell = Arc::make_mut(&mut main.view.shell);
            for row in &mut shell.threads {
                let row = Arc::make_mut(row);
                if row.id == "t3" {
                    row.title = "Tidepool notes".into();
                }
                if row.id == "t5" {
                    row.title = "Import last year's tide log".into();
                    row.branch_pull = Some(Linked {
                        repository: "keeper/lighthouse".into(),
                        number: 4718,
                        url: "https://example.com/keeper/lighthouse/pull/4718".into(),
                    });
                }
            }
        });
        runtime.click("search");
        settle(&mut runtime);
        typed(&mut runtime, words);
        listed(&runtime)
    };
    // A letter is missing.
    assert_eq!(found("imprt"), ["t5"]);
    // The whole word before a longer one that begins so, though that thread is newer.
    assert_eq!(found("tide"), ["t5", "t3"]);
    assert_eq!(found("4718"), ["t5"]);
}

#[test]
fn what_stands_there_says_how_far_the_search_is() {
    let mut runtime = searching("zebra");
    let says = |runtime: &Runtime<App>, words: &str| names(runtime).iter().any(|one| one == words);
    assert!(says(&runtime, "Searching thread messages…"));
    rest(&mut runtime, 200);
    let first = searches(&runtime)[0].0;

    // More is typed before the answer comes: it is not for the field any more.
    typed(&mut runtime, "s");
    let matches = json!({"matches": [found("t6", "user", "zebra", "m")]});
    answer(&mut runtime, first, Ok(matches));
    assert!(listed(&runtime).is_empty());
    assert!(says(&runtime, "Searching thread messages…"));

    rest(&mut runtime, 200);
    let second = searches(&runtime)[1].0;
    let refusal = Refusal {
        tag: String::new(),
        text: "No.".into(),
    };
    answer(&mut runtime, second, Err(refusal));
    assert!(says(&runtime, "Couldn't search thread messages"));

    // Two letters are not looked for in messages.
    let mut short = searching("zq");
    assert!(says(&short, "No threads found"));
    rest(&mut short, 500);
    assert!(searches(&short).is_empty());
}

#[test]
fn arrows_pick_a_result_and_return_opens_it_and_escape_clears() {
    let mut runtime = searching("lamp");
    rest(&mut runtime, 200);
    let number = searches(&runtime)[0].0;
    let matches = json!({"matches": [found("t6", "assistant", "The lamp.", "m")]});
    answer(&mut runtime, number, Ok(matches));
    runtime.key(KeyEvent::from(Key::Down));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t6"));
    // The search stays, as in the web app.
    assert_eq!(&*main_of(&runtime).search.text, "lamp");

    runtime.click("search");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(main_of(&runtime).search.text.is_empty());
    assert!(runtime.find("found").is_none());
}

#[test]
fn a_result_opens_the_fold_that_holds_its_message_and_marks_it() {
    let mut runtime = searching("lamp");
    // The first thing the agent said is folded away with the turn's work.
    runtime.click("turn-fold:r1/fold");
    settle(&mut runtime);
    runtime.click("search");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
    let mut items = thread.items.to_vec();
    let said = items
        .iter_mut()
        .find(|item| item.id == "first-words")
        .expect("the first words");
    Arc::make_mut(said).message = Some("m1".into());
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
    settle(&mut runtime);
    assert!(
        main_of(&runtime)
            .rows
            .iter()
            .all(|entry| entry.row.key() != "first-words")
    );

    rest(&mut runtime, 200);
    let number = searches(&runtime)[0].0;
    let matches = json!({"matches": [found("t1", "assistant", "the lamp", "m1")]});
    answer(&mut runtime, number, Ok(matches));
    runtime.click("found:t1");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).found_row(), Some("first-words"));
    assert!(runtime.find("found-message").is_some());

    // The light goes by itself, and the fold that was opened for the message stays open.
    later(1.5);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).found_light(), 255);
    later(1.5);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).found_light(), 0);
    assert!(
        main_of(&runtime)
            .rows
            .iter()
            .any(|entry| entry.row.key() == "first-words")
    );
}

/// Whether a thread's card or row stands in the list.
fn shows(runtime: &Runtime<App>, title: &str) -> bool {
    let start = format!("{title}, ");
    names(runtime).iter().any(|one| one.starts_with(&start))
}

const HARBOUR: &str = "May I delete the old tide tables?";
const LIGHTHOUSE: &str = "Fog signal starts too late";

#[test]
fn the_project_filter_lists_the_threads_of_what_is_picked() {
    // The scene opens the list on a filter of one project.
    let mut runtime = scene("project-filter");
    assert!(shows(&runtime, HARBOUR));
    assert!(!shows(&runtime, LIGHTHOUSE));
    assert!(
        names(&runtime)
            .iter()
            .any(|one| one == "Projects: Harbour map")
    );
    assert!(
        runtime.find("scope-option-add").is_some() && runtime.find("scope-option-all").is_some()
    );

    // The list of projects is searched.
    runtime.click("scope-search");
    typed(&mut runtime, "zz");
    assert!(
        names(&runtime)
            .iter()
            .any(|one| one == "No matching projects.")
    );
    assert!(runtime.find("scope-option-all").is_none());
    for _ in 0..2 {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    typed(&mut runtime, "light");
    runtime.click("scope-option-project:p1");
    settle(&mut runtime);
    assert!(runtime.find("scope-content").is_none());
    assert!(shows(&runtime, LIGHTHOUSE));
    assert!(!shows(&runtime, HARBOUR));

    runtime.click("project-list");
    settle(&mut runtime);
    runtime.click("scope-option-all");
    settle(&mut runtime);
    assert!(shows(&runtime, LIGHTHOUSE) && shows(&runtime, HARBOUR));
}

fn scoped(runtime: &Runtime<App>) -> Vec<String> {
    let scoped = main_of(runtime).scoped_projects().into_iter();
    scoped.map(|one| one.id.clone()).collect()
}

/// A press with Shift asks for the key that is held, and not for the key of an event.
#[test]
fn a_press_with_shift_adds_a_project_to_the_filter_and_takes_it_out_at_the_same_place() {
    let mut runtime = scene("project-filter");
    assert_eq!(scoped(&runtime), ["p2"]);
    shift(&mut runtime, true);
    let row = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("scope-option-project:p1"))
        .expect("the other project");
    let [x, y, wide, high] = row.rect;
    // Where the buttons of the row end. None of them may come under the pointer.
    let (x, y) = (x + wide - 2.0, y + high / 2.0);
    for both in [true, false, true] {
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        settle(&mut runtime);
        assert!(runtime.find("scope-content").is_some(), "the list stays");
        let now = scoped(&runtime);
        assert!(now.contains(&"p2".to_owned()), "{now:?}");
        assert_eq!(now.contains(&"p1".to_owned()), both, "{now:?}");
    }
    runtime.click("scope-option-all");
    settle(&mut runtime);
    assert!(scoped(&runtime).is_empty());
    assert!(runtime.find("scope-content").is_none());
    shift(&mut runtime, false);
}

/// "All projects" closes the list with Shift too, and the keyboard is not lost with it.
#[test]
fn all_projects_by_shift_and_return_gives_the_keyboard_back_to_the_button() {
    let mut runtime = scene("project-filter");
    for _ in 0..2 {
        runtime.key(KeyEvent::from(Key::Up));
    }
    let mods = rune::Mods {
        shift: true,
        ..rune::Mods::default()
    };
    let key = Key::Enter;
    runtime.key(KeyEvent { key, mods });
    settle(&mut runtime);
    assert!(scoped(&runtime).is_empty());
    assert!(runtime.find("scope-content").is_none());
    assert!(has_the_keyboard(&runtime, "project-list"));
}

#[test]
fn a_filter_that_leaves_no_thread_offers_to_show_all_projects() {
    let mut runtime = scene("project-filter");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let shell = Arc::make_mut(&mut main.view.shell);
        shell.threads.retain(|row| row.project_id != "p2");
    });
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    let says = |runtime: &Runtime<App>, words: &str| names(runtime).iter().any(|one| one == words);
    assert!(says(&runtime, "No threads in Harbour map yet"));
    runtime.click("show-all-projects");
    settle(&mut runtime);
    assert!(shows(&runtime, LIGHTHOUSE));
    assert!(runtime.find("show-all-projects").is_none());
}

#[test]
fn the_search_asks_only_for_the_filtered_projects() {
    let mut runtime = searching("lamp");
    rest(&mut runtime, 200);
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_scope(vec!["p2".into()], NOW);
    rest(&mut runtime, 0);
    // The made-up threads are of no listed project until the server files them.
    let asked = searches(&runtime);
    assert_eq!(asked.len(), 2);
    assert_eq!(
        asked[1].1.payload,
        json!({"query": "lamp", "projectIds": ["p2"]})
    );
}

#[test]
fn a_thread_that_the_filter_hides_ends_the_filter_when_it_is_opened() {
    let mut runtime = scene("project-filter");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread("t4");
    let view = main.view.clone();
    main.show_at_once(view);
    settle(&mut runtime);
    assert!(main_of(&runtime).scoped_projects().is_empty());
}

#[test]
fn a_word_of_a_message_leads_to_the_message_on_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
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
    runtime.click("message");
    enter(&mut runtime, "Is the lighthouse lamp on?");
    until(&mut runtime, "the end of the turn", |runtime| {
        let main = runtime.state.main();
        main.and_then(|main| main.thread())
            .is_some_and(|thread| thread.items.len() > 1)
            && !main.is_some_and(|main| main.is_running())
    });

    // Another thread is open while the first is looked for.
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    runtime.click("search");
    typed_live(&mut runtime, "lighthouse lamp");
    until(&mut runtime, "the found message", |runtime| {
        runtime.find("found:one").is_some()
    });
    runtime.click("found:one");
    until(&mut runtime, "the message in the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.found_row().is_some())
            && runtime.find("found-message").is_some()
    });
    assert_eq!(
        runtime.state.main().and_then(|main| main.thread_id()),
        Some("one")
    );

    // The project filter is kept for the next start.
    runtime.click("project-list");
    runtime.click(&format!("scope-option-project:{PROJECT}"));
    until(&mut runtime, "the filter", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.scoped_projects().len() == 1)
    });
    drop(runtime);
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    until(&mut runtime, "the filter after a start", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.scoped_projects().len() == 1)
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Types without waiting for the window to rest: with a server it never has to.
fn typed_live(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
}

#[test]
fn a_thread_that_no_list_shows_is_not_found() {
    let mut runtime = searching("lamp");
    assert_eq!(listed(&runtime), ["t4"]);
    let main = runtime.state.main_mut().expect("the main screen");
    for row in &mut Arc::make_mut(&mut main.view.shell).threads {
        if row.id == "t4" || row.id == "t6" {
            Arc::make_mut(row).section = Section::Unlisted;
        }
    }
    rest(&mut runtime, 200);
    let number = searches(&runtime)[0].0;
    let matches = json!({"matches": [found("t6", "user", "Which lamp is lit?", "m")]});
    answer(&mut runtime, number, Ok(matches));
    assert!(listed(&runtime).is_empty());
}
