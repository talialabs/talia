//! "Reply to this response": the button under an answer, the bar over the field and what is sent.

use rune::Runtime;
use talia_native::app::App;
use talia_native_client::Action;
use talia_native_client::send::Outgoing;

use crate::window::{actions, main_of};
use crate::{enter, scene, settle};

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
    let mut runtime = scene("tools");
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
    let mut runtime = scene("tools");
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
    let mut runtime = scene("tools");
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
