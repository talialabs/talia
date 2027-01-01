//! Sending while a file goes up, on to another thread, and putting a prompt aside.

use rune::{Key, KeyEvent, Mods, PhysicalInput, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::client::News;
use talia_native_client::send::Outgoing;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::attached_words::told;
use crate::threads::wait_out_a_double_click;
use crate::window::{actions, main_of, toast, toasted};
use crate::{scene, settle};

fn command() -> Mods {
    Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    }
}

fn press(runtime: &mut Runtime<App>, key: Key, mods: Mods) {
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

fn key(runtime: &mut Runtime<App>, key: Key) {
    press(runtime, key, Mods::default());
}

/// ⌘S, or Ctrl+S.
fn stash(runtime: &mut Runtime<App>) {
    press(runtime, Key::Command('s'), command());
}

fn writing(runtime: &mut Runtime<App>, words: &str) {
    runtime.click("message");
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// The words of the field, the chip of a file as "<name>".
fn draft(runtime: &Runtime<App>) -> String {
    told(&main_of(runtime).draft_words())
}

fn selected(runtime: &Runtime<App>) -> String {
    let open = main_of(runtime).thread_id();
    open.expect("an open thread").to_owned()
}

pub(crate) fn open(runtime: &mut Runtime<App>, thread: &str) {
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.open_thread(thread);
        }
    });
    settle(runtime);
}

pub(crate) fn sent(runtime: &Runtime<App>) -> Vec<(String, Outgoing)> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Send { thread, message } => Some((thread.clone(), message.clone())),
        _ => None,
    });
    sent.collect()
}

pub(crate) fn reply(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

/// A file on its way, and the number its upload waits for.
pub(crate) fn attaching(runtime: &mut Runtime<App>) -> u64 {
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.attach_file("notes.txt", b"the lamp".to_vec());
        }
    });
    settle(runtime);
    let ask = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == "attachments.createUploadUrl" => {
                Some(*number)
            }
            _ => None,
        });
    let address = json!({"attachmentId": "a1", "relativeUrl": "/api/attachments/upload/t.s"});
    reply(runtime, ask.expect("asked where to send it"), Ok(address));
    let upload = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Upload { number, .. } => Some(*number),
            _ => None,
        });
    upload.expect("an upload")
}

#[test]
fn a_message_pressed_while_its_file_goes_up_goes_by_itself() {
    let mut runtime = scene("tools");
    let thread = selected(&runtime);
    let upload = attaching(&mut runtime);
    writing(&mut runtime, "here");
    key(&mut runtime, Key::Enter);
    assert_eq!(sent(&runtime), []);
    assert!(runtime.find("held-send").is_some());
    assert_eq!(draft(&runtime), "<notes.txt> here");
    reply(&mut runtime, upload, Ok(Value::Null));
    let sent = sent(&runtime);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (&sent[0].0, &*told(&sent[0].1.text)),
        (&thread, "<notes.txt> here")
    );
    assert_eq!(sent[0].1.files.len(), 1);
    assert!(runtime.find("held-send").is_none());
    assert_eq!(draft(&runtime), "");
}

#[test]
fn a_waiting_send_is_taken_back_by_escape_by_cancel_and_by_editing() {
    let mut runtime = scene("tools");
    let upload = attaching(&mut runtime);
    writing(&mut runtime, "here");
    key(&mut runtime, Key::Enter);
    key(&mut runtime, Key::Escape);
    assert!(runtime.find("held-send").is_none());
    key(&mut runtime, Key::Enter);
    runtime.click("cancel-send");
    settle(&mut runtime);
    assert!(runtime.find("held-send").is_none());
    writing(&mut runtime, "");
    key(&mut runtime, Key::Enter);
    writing(&mut runtime, "!");
    assert!(runtime.find("held-send").is_none());
    reply(&mut runtime, upload, Ok(Value::Null));
    assert_eq!(sent(&runtime), []);
    // The person sees the chip of the file, once and at its place, and the file is still there.
    assert_eq!(draft(&runtime), "<notes.txt> here!");
    let main = main_of(&runtime);
    assert_eq!(&*main.draft.text, "notes.txt · 8 B here!");
    assert_eq!((main.draft.pills().count(), main.files().len()), (1, 1));
    // Sent again, all of it goes once.
    key(&mut runtime, Key::Enter);
    let sent = sent(&runtime);
    assert_eq!(sent.len(), 1);
    assert_eq!(told(&sent[0].1.text), "<notes.txt> here!");
    assert_eq!(sent[0].1.files.len(), 1);
    assert_eq!(draft(&runtime), "");
    assert!(main_of(&runtime).files().is_empty());
}

#[test]
fn a_waiting_send_goes_out_though_another_thread_is_open() {
    let mut runtime = scene("tools");
    let thread = selected(&runtime);
    let upload = attaching(&mut runtime);
    writing(&mut runtime, "here");
    key(&mut runtime, Key::Enter);
    let other = if thread == "t3" { "t2" } else { "t3" };
    open(&mut runtime, other);
    reply(&mut runtime, upload, Ok(Value::Null));
    let sent = sent(&runtime);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (&sent[0].0, &*told(&sent[0].1.text)),
        (&thread, "<notes.txt> here")
    );
    assert_eq!(sent[0].1.files.len(), 1);
    open(&mut runtime, &thread);
    assert_eq!(draft(&runtime), "");
    assert!(main_of(&runtime).files().is_empty());
}

#[test]
fn a_file_that_does_not_arrive_leaves_the_message_in_the_field() {
    let mut runtime = scene("tools");
    let upload = attaching(&mut runtime);
    writing(&mut runtime, "here");
    key(&mut runtime, Key::Enter);
    let refusal = Refusal {
        tag: String::new(),
        text: "No room.".into(),
    };
    reply(&mut runtime, upload, Err(refusal));
    assert_eq!(sent(&runtime), []);
    assert!(runtime.find("held-send").is_none());
    assert_eq!(
        toasted(&runtime),
        toast("Message not sent", "notes.txt could not be uploaded.")
    );
    assert_eq!(draft(&runtime), "<notes.txt> here");
}

#[test]
fn a_prompt_put_aside_in_one_thread_is_taken_up_in_another() {
    let mut runtime = scene("tools");
    let thread = selected(&runtime);
    writing(&mut runtime, "later");
    stash(&mut runtime);
    assert_eq!(draft(&runtime), "");
    assert!(runtime.find("stash-badge").is_some());
    writing(&mut runtime, "sooner");
    stash(&mut runtime);
    // With two the keys open the list: the newest first.
    stash(&mut runtime);
    assert!(runtime.find("stash-menu").is_some());
    key(&mut runtime, Key::Down);
    key(&mut runtime, Key::Enter);
    assert_eq!(draft(&runtime), "later");
    assert!(runtime.find("stash-menu").is_none());

    let other = if thread == "t3" { "t2" } else { "t3" };
    open(&mut runtime, other);
    writing(&mut runtime, "also");
    // With words in the field the only other one goes after them.
    runtime.click("stash-badge");
    settle(&mut runtime);
    runtime.click("restore-stashed");
    settle(&mut runtime);
    assert_eq!(draft(&runtime), "also\n\nsooner");
    assert!(runtime.find("stash-badge").is_none());
    assert_eq!(sent(&runtime), []);
}

#[test]
fn the_one_stashed_prompt_comes_back_on_the_same_keys_and_can_be_deleted() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "keep me");
    stash(&mut runtime);
    stash(&mut runtime);
    assert_eq!(draft(&runtime), "keep me");
    stash(&mut runtime);
    runtime.click("stash-badge");
    settle(&mut runtime);
    press(&mut runtime, Key::Backspace, command());
    // It is asked first, and "Cancel" has the keyboard; the list stays, and its keys work on.
    assert_eq!(main_of(&runtime).stashed().len(), 1);
    assert!(runtime.find("stash-delete-question").is_some());
    key(&mut runtime, Key::Enter);
    assert!(runtime.find("stash-delete-question").is_none());
    assert_eq!(main_of(&runtime).stashed().len(), 1);
    assert!(runtime.find("stash-menu").is_some());
    press(&mut runtime, Key::Backspace, command());
    assert!(runtime.find("stash-delete-question").is_some());
    wait_out_a_double_click(&mut runtime);
    runtime.click("stash-delete-yes");
    settle(&mut runtime);
    assert!(main_of(&runtime).stashed().is_empty());
    assert!(runtime.find("stash-menu").is_none());
    assert_eq!(draft(&runtime), "");
}

#[test]
fn a_file_goes_aside_with_its_prompt_once_it_is_up() {
    let mut runtime = scene("tools");
    let upload = attaching(&mut runtime);
    writing(&mut runtime, "with notes");
    stash(&mut runtime);
    assert_eq!(draft(&runtime), "<notes.txt> with notes");
    assert_eq!(
        toasted(&runtime),
        toast("Wait for file uploads before stashing this prompt", "")
    );
    reply(&mut runtime, upload, Ok(Value::Null));
    stash(&mut runtime);
    assert!(main_of(&runtime).files().is_empty());
    stash(&mut runtime);
    assert_eq!(draft(&runtime), "<notes.txt> with notes");
    assert_eq!(main_of(&runtime).files().len(), 1);
}

#[test]
fn the_cross_of_a_stashed_prompt_asks_and_says_what_goes_with_it() {
    let mut runtime = scene("tools");
    let upload = attaching(&mut runtime);
    writing(&mut runtime, "with notes");
    reply(&mut runtime, upload, Ok(Value::Null));
    stash(&mut runtime);
    runtime.click("stash-badge");
    settle(&mut runtime);
    runtime.click("delete-stashed");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).stashed().len(), 1);
    let elements = runtime.elements();
    let said = { elements.iter() }.filter_map(|one| one.text.as_deref());
    let said = { said }.find(|text| text.contains("You can't undo this."));
    let said = said.expect("what is lost");
    assert!(said.contains("with notes” with 1 file, stashed "), "{said}");
    wait_out_a_double_click(&mut runtime);
    runtime.click("stash-delete-yes");
    settle(&mut runtime);
    assert!(main_of(&runtime).stashed().is_empty());
}

#[test]
fn return_with_command_sends_and_goes_on() {
    let mut runtime = scene("tools");
    let first = selected(&runtime);
    assert!(!main_of(&runtime).is_running());
    writing(&mut runtime, "and on");
    press(&mut runtime, Key::Enter, command());
    assert_eq!(sent(&runtime).len(), 1);
    assert_ne!(selected(&runtime), first);

    open(&mut runtime, &first);
    writing(&mut runtime, "and new");
    let mods = Mods {
        alt: true,
        ..command()
    };
    press(&mut runtime, Key::Enter, mods);
    assert_eq!(sent(&runtime).len(), 2);
    assert!(main_of(&runtime).new_draft().is_some());

    // On a new thread it starts in background, and the window goes on to another one.
    let started = selected(&runtime);
    writing(&mut runtime, "go");
    press(&mut runtime, Key::Enter, command());
    assert_ne!(selected(&runtime), started);
    assert!(main_of(&runtime).new_draft().is_some());
    assert_eq!(draft(&runtime), "");
    let launch = last_launch(&runtime);
    reply(&mut runtime, launch, Ok(json!({})));
    assert_eq!(toasted(&runtime), toast("Started in background", ""));

    // One without an answer may run: it is not called failed.
    writing(&mut runtime, "and on");
    press(&mut runtime, Key::Enter, command());
    let launch = last_launch(&runtime);
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".into(),
    };
    reply(&mut runtime, launch, Err(lost));
    let said = "Background task may not have started";
    assert_eq!(toasted(&runtime), toast(said, "The connection broke."));
}

/// The message that a thread did not start outlives its draft: nothing is written in that.
#[test]
fn open_draft_in_a_message_does_not_open_a_draft_that_was_thrown_away() {
    let mut runtime = scene("tools");
    let mods = Mods {
        alt: true,
        ..command()
    };
    writing(&mut runtime, "and new");
    press(&mut runtime, Key::Enter, mods);
    let started = selected(&runtime);
    writing(&mut runtime, "go");
    press(&mut runtime, Key::Enter, command());
    let now = selected(&runtime);
    let launch = last_launch(&runtime);
    let full = Refusal {
        tag: String::new(),
        text: "The server is full.".into(),
    };
    reply(&mut runtime, launch, Err(full));
    let failed = toast("Background task failed", "The server is full.");
    assert_eq!(toasted(&runtime), failed);
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.discard_draft(&started);
        }
    });
    settle(&mut runtime);

    runtime.click("notice-1/content/words/actions/action");
    settle(&mut runtime);
    assert_eq!(selected(&runtime), now);
    let said = main_of(&runtime).notice.as_deref();
    assert_eq!(said, Some("The draft was discarded."));
}

/// The number of the last thread that was asked for.
fn last_launch(runtime: &Runtime<App>) -> u64 {
    let launches = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == "orchestration.launchThread" => {
                Some(*number)
            }
            _ => None,
        });
    launches.expect("a launch")
}

const SUGGEST: &str = "orchestration.subscribePromptSuggestion";

/// The open thread of "tools" with the suggestion setting on, and the number its stream speaks to.
fn suggesting() -> (Runtime<App>, u64) {
    let mut runtime = scene("tools");
    let number = follow_suggestions(&mut runtime, json!({"settings": {}}));
    (runtime, number)
}

/// Turns the setting on in this configuration, and answers the number the stream speaks to.
pub(crate) fn follow_suggestions(runtime: &mut Runtime<App>, mut config: Value) -> u64 {
    config["settings"]["promptSuggestionsEnabled"] = json!(true);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&config);
    });
    settle(runtime);
    let mut followed = actions(runtime).iter().filter_map(|action| match action {
        Action::Follow { number, follow } if follow.method == SUGGEST => Some(*number),
        _ => None,
    });
    let number = followed.next().expect("the suggestion is asked for");
    assert_eq!(followed.next(), None);
    number
}

pub(crate) fn suggest(runtime: &mut Runtime<App>, number: u64, words: &str) {
    let thread = main_of(runtime).thread().expect("a loaded thread");
    let run = thread.runs.last().expect("a run").id.clone();
    let news = News::Values(vec![json!({"runId": run, "text": words})]);
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.heard(Event::Streamed { number, news });
        }
    });
    settle(runtime);
}

#[test]
fn the_suggested_prompt_is_written_with_tab_and_put_away_with_escape() {
    let (mut runtime, number) = suggesting();
    suggest(&mut runtime, number, "Run the tests");
    runtime.click("message");
    settle(&mut runtime);
    assert!(runtime.find("use-suggestion").is_some());
    key(&mut runtime, Key::Tab);
    assert_eq!(draft(&runtime), "Run the tests");
    assert!(runtime.find("use-suggestion").is_none());
    assert!(sent(&runtime).is_empty());

    // Emptied, the field offers it again until Escape.
    press(&mut runtime, Key::Command('a'), command());
    key(&mut runtime, Key::Backspace);
    assert_eq!(draft(&runtime), "");
    assert!(runtime.find("use-suggestion").is_some());
    key(&mut runtime, Key::Escape);
    assert!(runtime.find("use-suggestion").is_none());
    key(&mut runtime, Key::Tab);
    assert_eq!(draft(&runtime), "");
}

#[test]
fn what_is_said_about_keys_names_those_of_this_machine() {
    let (stash, command) = if cfg!(target_os = "macos") {
        ("⌘S", "⌘")
    } else {
        ("Ctrl+S", "Ctrl")
    };
    let mut runtime = scene("streaming");
    writing(&mut runtime, "and the lamp");
    let elements = runtime.elements();
    let send = elements.iter().find(|one| one.path.ends_with("/send"));
    let help = send
        .and_then(|one| one.help.as_deref())
        .expect("what it says");
    let keys = if cfg!(target_os = "macos") {
        "⌘Enter"
    } else {
        "Ctrl+Enter"
    };
    let expected = format!("Click to steer, {command}-click or {keys} to queue");
    assert_eq!(help, expected);

    // Where Return sends only with a key held, the other way takes Shift too.
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.keep_preference("sendShortcut", json!("mod-enter"));
        }
    });
    settle(&mut runtime);
    let elements = runtime.elements();
    let send = elements.iter().find(|one| one.path.ends_with("/send"));
    let help = send
        .and_then(|one| one.help.as_deref())
        .expect("what it says");
    let keys = if cfg!(target_os = "macos") {
        "⇧⌘Enter"
    } else {
        "Ctrl+Shift+Enter"
    };
    assert!(help.ends_with(&format!(" or {keys} to queue")), "{help}");
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.keep_preference("sendShortcut", json!("enter"));
        }
    });
    settle(&mut runtime);

    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.toggle_stash_menu();
        }
    });
    settle(&mut runtime);
    let said =
        format!("Nothing stashed yet. Press {stash} with a prompt in the composer to stash it.");
    let elements = runtime.elements();
    let none = elements
        .iter()
        .find(|one| one.path.ends_with("/stash-none"));
    assert_eq!(none.and_then(|one| one.text.as_deref()), Some(&*said));
}

/// `handleSubmitMessage` and `watchModifier`: a click does what "Follow-up behavior" says, with ⌘
/// (Ctrl) held it does the other, and the button says which of the two it is.
#[test]
fn a_click_with_command_held_sends_the_other_way() {
    for (setting, held, queued) in [
        ("steer", false, false),
        ("steer", true, true),
        ("queue", false, true),
        ("queue", true, false),
    ] {
        let mut runtime = scene("streaming");
        runtime.update(|app, _| {
            if let Some(main) = app.main_mut() {
                main.keep_preference("followUpBehavior", json!(setting));
            }
        });
        writing(&mut runtime, "and the lamp");
        let mods = if held { command() } else { Mods::default() };
        runtime.physical_input(PhysicalInput::Modifiers(mods));
        settle(&mut runtime);
        let elements = runtime.elements();
        let send = elements.iter().find(|one| one.path.ends_with("/send"));
        let name = send.and_then(|one| one.label.as_deref());
        let expected = if queued {
            "Queue message"
        } else {
            "Steer message"
        };
        assert_eq!(name, Some(expected), "{setting}, held: {held}");
        runtime.click("send");
        settle(&mut runtime);
        let went: Vec<bool> = sent(&runtime).iter().map(|one| one.1.queue).collect();
        assert_eq!(went, [queued], "{setting}, held: {held}");
    }
}
