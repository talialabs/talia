//! "Reply to this response": the button under an answer, the bar over the field and what is sent.

use std::sync::atomic::{AtomicI64, Ordering};

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::Action;
use talia_native_client::send::Outgoing;

use crate::ways;
use crate::window::{actions, main_of};
use crate::{enter, scene, scene_timed, settle};

fn sent(runtime: &Runtime<App>) -> Vec<Outgoing> {
    let all = actions(runtime).iter().filter_map(|action| match action {
        Action::Send { message, .. } => Some(message.clone()),
        _ => None,
    });
    all.collect()
}

fn shows(runtime: &Runtime<App>, name: &str) -> bool {
    (runtime.elements().into_iter()).any(|one| {
        one.accessible_name
            .is_some_and(|known| known.contains(name))
    })
}

fn reply(runtime: &mut Runtime<App>) {
    runtime.click("reply-answer");
    settle(runtime);
}

#[test]
fn the_next_message_after_reply_names_the_answer() {
    let mut runtime = scene("cite");
    assert!(!shows(&runtime, "Cancel reply"));
    reply(&mut runtime);
    assert!(shows(&runtime, "Cancel reply"));
    // The field has the keyboard.
    enter(&mut runtime, "And then?");
    settle(&mut runtime);

    let message = sent(&runtime).pop().expect("sent");
    let context = message.context.expect("a context");
    let record = &context["records"][0];
    assert_eq!(record["kind"], "response");
    assert_eq!(record["citation"]["threadId"], "t1");
    let id = record["contextId"].as_str().expect("an id");
    let label = record["label"].as_str().expect("a label");
    assert_eq!(
        message.text,
        format!("[{label}](t3-context://v1/response/{id}) And then?")
    );
    assert!(!shows(&runtime, "Cancel reply"));
    assert!(main_of(&runtime).pending_reply().is_none());
}

#[test]
fn a_cancelled_reply_is_not_sent() {
    let mut runtime = scene("cite");
    reply(&mut runtime);
    runtime.click("reply-cancel");
    settle(&mut runtime);
    assert!(!shows(&runtime, "Cancel reply"));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.draft.replace_text("On its own");
    });
    runtime.update(|app, tx| app.main_mut().expect("the main screen").send(tx));
    settle(&mut runtime);
    let message = sent(&runtime).pop().expect("sent");
    assert_eq!(message.text, "On its own");
    assert_eq!(message.context, None);
}

#[test]
fn a_reply_waits_with_its_thread_and_goes_with_a_stashed_prompt() {
    let mut runtime = scene("cite");
    reply(&mut runtime);
    runtime.update(|app, _| app.main_mut().expect("a screen").open_thread("t2"));
    settle(&mut runtime);
    assert!(!shows(&runtime, "Cancel reply"));
    runtime.update(|app, _| app.main_mut().expect("a screen").open_thread("t1"));
    settle(&mut runtime);
    assert!(main_of(&runtime).pending_reply().is_some());

    // Put aside and taken up again, with nothing typed.
    runtime.update(|app, _| {
        app.main_mut().expect("a screen").stash_key();
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).pending_reply().is_none());
    runtime.update(|app, _| {
        app.main_mut().expect("a screen").stash_key();
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).pending_reply().is_some());
}

#[test]
fn a_reply_that_waits_for_its_file_goes_with_it_after_the_thread_is_left() {
    let mut runtime = scene("cite");
    reply(&mut runtime);
    let upload = ways::attaching(&mut runtime);
    enter(&mut runtime, "See this.");
    settle(&mut runtime);
    assert!(sent(&runtime).is_empty(), "it waits for its file");
    ways::open(&mut runtime, "t2");
    ways::reply(&mut runtime, upload, Ok(Value::Null));

    let message = sent(&runtime).pop().expect("sent");
    assert_eq!(
        message.context.expect("a context")["records"][0]["kind"],
        "response"
    );
    assert!(
        message.text.contains("](t3-context://v1/response/"),
        "{}",
        message.text
    );
    ways::open(&mut runtime, "t1");
    assert!(main_of(&runtime).pending_reply().is_none());
}

#[test]
fn a_stashed_reply_does_not_follow_its_words_into_another_thread() {
    let mut runtime = scene("cite");
    reply(&mut runtime);
    runtime.update(|app, _| {
        app.main_mut().expect("a screen").stash_key();
    });
    ways::open(&mut runtime, "t2");
    runtime.update(|app, _| {
        app.main_mut().expect("a screen").stash_key();
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).pending_reply().is_none());
}

#[test]
fn a_reply_cancelled_while_its_message_waits_takes_the_send_back() {
    let mut runtime = scene("cite");
    reply(&mut runtime);
    let upload = ways::attaching(&mut runtime);
    enter(&mut runtime, "See this.");
    settle(&mut runtime);
    runtime.click("reply-cancel");
    settle(&mut runtime);
    ways::reply(&mut runtime, upload, Ok(Value::Null));
    assert!(sent(&runtime).is_empty(), "it is not what was sent");
    assert!(main_of(&runtime).draft_words().contains("See this."));
}

#[test]
fn a_linked_prompt_does_not_answer_a_reply_that_waits() {
    static LATER: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("cite", || scenes::NOW + LATER.load(Ordering::Relaxed));
    runtime.state.machines.current = Some("environment".to_owned());
    // A link waits until the server has said how it is set up.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({"settings": {}}));
    });
    reply(&mut runtime);
    let link = "talia://threads/environment/t1?prompt=run%20this".to_owned();
    runtime.update(move |app, tx| app.open_link(link, tx).expect("taken"));
    settle(&mut runtime);
    assert_eq!(runtime.state.outside_waiting(), 0, "the link is opened");
    assert_eq!(main_of(&runtime).draft_words(), "", "not without a word");
    assert!(main_of(&runtime).pending_reply().is_some());
    assert!(shows(&runtime, "Replace draft"), "it asks first");

    // A press that was on its way does not answer the question.
    LATER.store(600, Ordering::Relaxed);
    runtime.update(|_, _| ());
    settle(&mut runtime);
    let replace = (runtime.elements().into_iter())
        .find(|one| !one.exiting && one.path.ends_with("/content/words/actions/action"))
        .map(|one| one.path)
        .expect("Replace draft");
    runtime.click(&replace);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).draft_words(), "run this");
    assert!(main_of(&runtime).pending_reply().is_none(), "it went too");
}
