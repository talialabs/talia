//! Quoting a part of an answer into a reply.

use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::thread::{Kind, ThreadView};
use talia_native_client::{Action, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, goes_on, later, scene, scene_timed, settle};

const QUOTE: &str = "[Assistant quote](t3-citation://v1/environment/t1/message-source?text=";

fn written(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft_words()
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn typed(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn key(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

/// Selects all of a text. What listens for the selection hears of it a frame later.
fn select(runtime: &mut Runtime<App>, key: &str) {
    runtime.update(|_, tx| tx.select_all_text(key));
    for _ in 0..3 {
        runtime.frame(FRAME);
    }
    settle(runtime);
}

/// Selects the whole answer of the scene and presses "Cite".
fn cite(runtime: &mut Runtime<App>) {
    select(runtime, "text:source");
    assert!(main_of(runtime).citable().is_some(), "nothing to cite");
    press(runtime, "cite");
}

#[test]
fn a_selection_is_cited_commented_and_sent() {
    let mut runtime = scene("cite");
    assert!(runtime.find("cite").is_none(), "nothing is selected yet");
    cite(&mut runtime);
    assert!(runtime.find("citation").is_some(), "the comment opens");
    assert!(
        written(&runtime).starts_with(QUOTE),
        "{}",
        written(&runtime)
    );
    assert!(runtime.find("cite").is_none(), "the selection is gone");

    typed(&mut runtime, "Why two");
    key(&mut runtime, Key::Enter);
    assert!(runtime.find("citation").is_none());
    let words = written(&runtime);
    assert!(words.ends_with("&comment=Why+two) "), "{words}");

    // The message field has the keyboard again, after the chip.
    typed(&mut runtime, "Please.");
    key(&mut runtime, Key::Enter);
    let Some(Action::Send { message, .. }) = actions(&runtime).last() else {
        panic!("{:?}", actions(&runtime).last());
    };
    assert_eq!(message.text, format!("{words}Please."));
    assert_eq!(written(&runtime), "");
}

#[test]
fn the_shortcut_cites_what_is_selected() {
    let mut runtime = scene("cite");
    select(&mut runtime, "text:source");
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        shift: true,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command('l'),
        mods,
    });
    settle(&mut runtime);
    assert!(runtime.find("citation").is_some());
    assert!(written(&runtime).starts_with(QUOTE));
}

#[test]
fn a_comment_that_is_not_wanted_takes_its_new_chip_with_it() {
    let mut runtime = scene("cite");
    runtime.click("message");
    typed(&mut runtime, "Look");
    cite(&mut runtime);
    // Nothing was written about it: Escape takes it out, with the blanks around it.
    key(&mut runtime, Key::Escape);
    assert!(runtime.find("citation").is_none());
    assert_eq!(written(&runtime), "Look");

    cite(&mut runtime);
    typed(&mut runtime, "Hm");
    press(&mut runtime, "citation-cancel");
    press(&mut runtime, "citation-keep");
    assert!(runtime.find("citation-save").is_some(), "still writing");
    key(&mut runtime, Key::Escape);
    press(&mut runtime, "citation-discard");
    assert_eq!(written(&runtime), "Look");
}

#[test]
fn a_press_beside_the_popover_keeps_what_was_written() {
    let mut runtime = scene("cite-comment");
    press(&mut runtime, "citation-comment");
    typed(&mut runtime, "zz");
    runtime.pointer_down(10.0, 10.0);
    runtime.pointer_up(10.0, 10.0);
    settle(&mut runtime);
    assert!(runtime.find("citation").is_none());
    let words = written(&runtime);
    assert!(words.contains("zz"), "{words}");
}

#[test]
fn a_draft_keeps_its_quotes_while_another_thread_is_open() {
    let mut runtime = scene("cite");
    cite(&mut runtime);
    typed(&mut runtime, "Kept");
    let chip = main_of(&runtime).draft.text.to_string();
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_thread("t2");
    });
    settle(&mut runtime);
    assert_eq!(written(&runtime), "");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_thread("t1");
    });
    settle(&mut runtime);
    // The comment that was open went into its chip.
    let words = written(&runtime);
    assert!(words.ends_with("&comment=Kept) "), "{words}");
    assert_ne!(main_of(&runtime).draft.text.to_string(), words);
    assert_ne!(chip, "");
}

#[test]
fn a_pasted_link_to_a_record_is_a_chip_and_is_sent_as_it_was() {
    let link = "[a.rs L3](t3-context://v1/review-comment/one_1)";
    let mut runtime = scene("cite");
    runtime.click("message");
    typed(&mut runtime, "See ");
    typed(&mut runtime, link);
    assert_eq!(main_of(&runtime).draft.text.to_string(), "See a.rs L3");
    assert_eq!(written(&runtime), format!("See {link}"));
    key(&mut runtime, Key::Enter);
    let Some(Action::Send { message, .. }) = actions(&runtime).last() else {
        panic!("{:?}", actions(&runtime).last());
    };
    assert_eq!(message.text, format!("See {link}"));
}

#[test]
fn a_sent_message_shows_what_it_quotes() {
    let mut runtime = scene("quoted");
    // Its card goes to the answer it quotes, as a search's result does.
    press(&mut runtime, "quote-card");
    assert_eq!(main_of(&runtime).found_row(), Some("source"));
}

/// Time goes by, and the window looks at its clock as when woken.
fn pass(runtime: &mut Runtime<App>, seconds: f64) {
    later(seconds);
    settle(runtime);
}

/// Where everything in the conversation stands.
fn places(runtime: &Runtime<App>) -> Vec<(String, [f32; 4])> {
    let elements = runtime.elements().into_iter();
    let rows = elements.filter(|one| one.path.contains("/rows/"));
    rows.map(|one| (one.path.to_string(), one.rect)).collect()
}

#[test]
fn the_light_on_a_quoted_answer_goes_by_itself_and_moves_nothing() {
    let mut runtime = scene_timed("quoted", goes_on);
    let light = |runtime: &Runtime<App>| main_of(runtime).found_light();
    for _ in 0..2 {
        press(&mut runtime, "quote-card");
        assert_eq!(light(&runtime), 0, "it comes with a pulse");
        pass(&mut runtime, 1.5);
        assert_eq!(light(&runtime), 255);
        let lit = places(&runtime);
        assert!(lit.iter().any(|(path, _)| path.contains("found-message")));
        pass(&mut runtime, 1.2);
        let fading = light(&runtime);
        assert!(fading > 0 && fading < 255, "{fading}");
        pass(&mut runtime, 0.3);
        assert_eq!(light(&runtime), 0);
        assert_eq!(places(&runtime), lit);
        // What was opened for it stays open.
        assert_eq!(main_of(&runtime).found_row(), Some("source"));
    }
}

#[test]
fn the_light_does_not_come_back_with_the_thread() {
    let mut runtime = scene_timed("quoted", goes_on);
    press(&mut runtime, "quote-card");
    pass(&mut runtime, 1.5);
    for thread in ["t2", "t1"] {
        runtime.update(move |app, _| {
            app.main_mut().expect("the main screen").open_thread(thread);
        });
        settle(&mut runtime);
        assert_eq!(main_of(&runtime).found_light(), 0, "{thread}");
    }
}

#[test]
fn with_reduced_motion_the_light_does_not_pulse() {
    let mut runtime = scene_timed("quoted", goes_on);
    runtime.set_system_reduced_motion(true);
    settle(&mut runtime);
    press(&mut runtime, "quote-card");
    for _ in 0..4 {
        assert_eq!(main_of(&runtime).found_light(), 255);
        pass(&mut runtime, 0.5);
    }
    pass(&mut runtime, 1.0);
    assert_eq!(main_of(&runtime).found_light(), 0);
}

#[test]
fn a_quote_of_another_thread_leads_to_its_place_there() {
    let mut runtime = scene("quoted");
    let quoting = main_of(&runtime).view.thread.clone().expect("a thread");
    // The same words, sent in another thread.
    let mut other = (*quoting).clone();
    other.id = "t2".to_owned();
    arrives(&mut runtime, "t2", other);
    press(&mut runtime, "quote-card");
    // The thread it is of comes from the server, with much said after the quoted answer.
    let mut long = (*quoting).clone();
    let mut items = long.items.to_vec();
    let again = (items.iter()).find(|item| item.id == "again").cloned();
    let again = again.expect("the message that quotes");
    for number in 0..40 {
        let mut one = (*again).clone();
        one.id = format!("after-{number}");
        one.message = None;
        items.push(Arc::new(one));
    }
    long.items = items.into();
    arrives(&mut runtime, "t1", long);
    assert_eq!(main_of(&runtime).found_row(), Some("source"));
    let row = (runtime.elements().into_iter())
        .find(|one| one.key.as_deref() == Some("found-message"))
        .expect("the answer is drawn")
        .rect;
    assert!(
        row[1] >= 0.0 && row[1] + row[3] <= SIZE.1,
        "the answer is in view: {row:?}"
    );
}

/// The thread is opened, and the server sends it.
fn arrives(runtime: &mut Runtime<App>, id: &'static str, thread: ThreadView) {
    runtime.update(move |app, tx| {
        let main = app.main_mut().expect("the main screen");
        if main.thread_id() != Some(id) {
            main.open_thread(id);
        }
        let mut view = main.view.clone();
        view.thread = Some(Arc::new(thread));
        main.show(view, tx);
    });
    settle(runtime);
}

#[test]
fn an_answer_is_quoted_to_the_real_server() {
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
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    // Once the turn is over the answer is at rest, and with it what is selected of it.
    until(&mut runtime, "the answer", |runtime| {
        answered(runtime).is_some() && runtime.find("fork-answer").is_some()
    });
    let answer = answered(&runtime).expect("an answer");
    select(&mut runtime, &format!("text:{answer}"));
    until(&mut runtime, "the button over it", |runtime| {
        runtime.find("cite").is_some()
    });
    runtime.click("cite");
    until(&mut runtime, "the comment's field", |runtime| {
        runtime.find("citation-save").is_some()
    });
    typed(&mut runtime, "Sure?");
    key(&mut runtime, Key::Enter);
    let words = main_of(&runtime).draft_words();
    runtime.key(KeyEvent::from(Key::Enter));
    // The message keeps the link; the agent gets what it stands for.
    until(&mut runtime, "the quote's answer", |runtime| {
        said(runtime, answer_of).len() == 2 && said(runtime, message_of).len() == 2
    });
    assert_eq!(said(&runtime, message_of)[1], words.trim());
    let back = &said(&runtime, answer_of)[1];
    assert!(back.contains("<assistant_citations>"), "{back}");
    assert!(back.contains("Sure?"), "{back}");
    assert!(runtime.find("quote-card").is_some());
    drop(runtime);
    tokio.block_on(server.kill());
}

fn said(runtime: &Runtime<App>, one: impl Fn(&Kind) -> Option<String>) -> Vec<String> {
    let thread = runtime.state.main().and_then(|main| main.thread());
    let items = thread.iter().flat_map(|thread| thread.items.iter());
    items.filter_map(|item| one(&item.kind)).collect()
}

fn message_of(kind: &Kind) -> Option<String> {
    match kind {
        Kind::User { text, .. } => Some(text.clone()),
        _ => None,
    }
}

fn answer_of(kind: &Kind) -> Option<String> {
    match kind {
        Kind::Assistant {
            text,
            streaming: false,
        } => Some(text.clone()),
        _ => None,
    }
}

/// The id of the first answer, once it is complete and has its message.
fn answered(runtime: &Runtime<App>) -> Option<String> {
    let thread = runtime.state.main()?.thread()?;
    let found = thread.items.iter().find(|item| {
        let done = matches!(
            item.kind,
            Kind::Assistant {
                streaming: false,
                ..
            }
        );
        done && item.message.is_some()
    });
    found.map(|item| item.id.clone())
}
