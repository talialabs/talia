//! A sign-in whose login program asks in a terminal. The server is scripted: a talia server offers
//! no such sign-in yet.

use rune::{ClipboardContent, Key, KeyEvent, Mods, Runtime};
use serde_json::Value;
use talia_native::app::App;
use talia_native::sign_in_scenes::{asking, state};
use talia_native_client::{Action, Event, NOT_REACHED, News, Refusal};

use crate::sign_in::{all_said, answered, click, followed, heard, told};
use crate::window::{actions, main_of};
use crate::{FRAME, scene, settle};

const GONE: &str = "The provider sign-in terminal is no longer available.";
const UNSENT: &str = "Could not send input to the provider sign-in terminal.";

/// Every answer to a step that was sent, with the number of its call.
fn sent(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let all = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "provider.auth.respond" => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    all.collect()
}

/// Answers calls from `from` on, one after the other as they are made, and returns their
/// responses.
fn take_all(runtime: &mut Runtime<App>, from: usize) -> Vec<Value> {
    let mut at = from;
    let mut taken = Vec::new();
    while let Some((number, payload)) = sent(runtime).get(at).cloned() {
        assert_eq!(sent(runtime).len(), at + 1, "one input at a time");
        assert_eq!(payload["instanceId"], "claudeAgent");
        assert_eq!(payload["flowId"], "flow-1");
        assert_eq!(payload["interactionId"], "terminal");
        taken.push(payload["response"].clone());
        answered(runtime, number, state("waiting"));
        at += 1;
    }
    taken
}

fn typed(responses: &[Value]) -> String {
    let data = responses.iter().filter_map(|one| one["data"].as_str());
    data.collect()
}

/// The dialog with a terminal that printed `output`, its size already taken.
fn open(output: &str) -> (Runtime<App>, u64) {
    let mut runtime = scene("sign-in");
    let stream = followed(&runtime, "claudeAgent");
    told(&mut runtime, stream, asking(output, None));
    let sizes = take_all(&mut runtime, 0);
    let size = &sizes.last().expect("the size is told")["size"];
    let within = |key: &str, from: u64, to: u64| {
        let value = size[key].as_u64().expect("a number");
        assert!((from..=to).contains(&value), "{key} is {value}");
    };
    within("cols", 50, 120);
    within("rows", 10, 20);
    (runtime, stream)
}

fn screen(runtime: &Runtime<App>) -> String {
    let terminal = main_of(runtime).sign_in_terminal().expect("a terminal");
    terminal.screen.text()
}

fn key(runtime: &mut Runtime<App>, key: Key, mods: Mods) {
    let mut event = KeyEvent::from(key);
    event.mods = mods;
    runtime.key(event);
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, pressed: Key) {
    key(runtime, pressed, Mods::default());
}

/// Ctrl+Shift and a letter, which copies and pastes in a terminal.
fn chord(runtime: &mut Runtime<App>, letter: char) {
    let mods = Mods {
        cmd: true,
        ctrl: true,
        shift: true,
        ..Mods::default()
    };
    key(runtime, Key::Command(letter), mods);
}

fn paste(runtime: &mut Runtime<App>, text: &str) {
    let asked = runtime.take_clipboard_read_requests();
    let read = asked.first().expect("the clipboard is read");
    runtime.complete_clipboard_read(read.id, ClipboardContent::new(text));
    settle(runtime);
}

#[test]
fn what_is_typed_goes_to_the_login_in_order_and_is_printed_nowhere() {
    let (mut runtime, stream) = open("Paste your token: ");
    assert_eq!(screen(&runtime), "Paste your token:");
    assert!(all_said(&runtime).contains("Complete sign-in in the terminal below."));
    let before = sent(&runtime).len();

    // Without a press: the terminal has the keyboard when it appears.
    for letter in "ok".chars() {
        press(&mut runtime, Key::Text(letter.to_string()));
    }
    press(&mut runtime, Key::Enter);
    let responses = take_all(&mut runtime, before);
    assert_eq!(typed(&responses), "ok\r");
    assert!(responses.iter().all(|one| one["type"] == "terminal"));

    let before = sent(&runtime).len();
    chord(&mut runtime, 'v');
    paste(&mut runtime, "invented-token-4711");
    assert_eq!(sent(&runtime).len(), before + 1);
    // Neither what is printed of the calls nor the window says it.
    assert!(!format!("{:?}", actions(&runtime)).contains("invented-token"));
    assert!(!all_said(&runtime).contains("invented-token"));
    assert_eq!(
        typed(&take_all(&mut runtime, before)),
        "invented-token-4711"
    );

    // Escape is the program's; Tab leaves the terminal and is not.
    let before = sent(&runtime).len();
    press(&mut runtime, Key::Escape);
    assert_eq!(typed(&take_all(&mut runtime, before)), "\x1b");
    assert!(runtime.find("sign-in-screen").is_some(), "the dialog stays");
    let before = sent(&runtime).len();
    press(&mut runtime, Key::Tab);
    assert_eq!(sent(&runtime).len(), before);

    // Only what is new is written, also when the server has dropped the start.
    told(&mut runtime, stream, asking("Paste your token: ****", None));
    assert_eq!(screen(&runtime), "Paste your token: ****");
    told(
        &mut runtime,
        stream,
        asking("token: ****\r\nChecking", Some(32)),
    );
    assert_eq!(screen(&runtime), "Paste your token: ****\nChecking");
}

#[test]
fn a_long_paste_goes_in_as_one_and_a_question_of_the_program_is_answered() {
    // The program asks where the cursor is, and to be told what is pasted.
    let mut runtime = scene("sign-in");
    let stream = followed(&runtime, "claudeAgent");
    told(&mut runtime, stream, asking("\x1b[?2004h\x1b[6n", None));
    let first = take_all(&mut runtime, 0);
    assert_eq!(first[0]["data"], "\x1b[1;1R");
    let before = sent(&runtime).len();
    chord(&mut runtime, 'v');
    let long = "x".repeat(5_000);
    paste(&mut runtime, &long);
    let parts = take_all(&mut runtime, before);
    assert_eq!(parts.len(), 2);
    assert_eq!(typed(&parts), format!("\x1b[200~{long}\x1b[201~"));
}

#[test]
fn an_input_that_did_not_arrive_is_said_in_fixed_words_and_the_rest_is_dropped() {
    for (tag, words) in [("ProviderSetupError", GONE), (NOT_REACHED, UNSENT)] {
        let (mut runtime, _) = open("Password: ");
        let before = sent(&runtime).len();
        press(&mut runtime, Key::Text("a".to_owned()));
        press(&mut runtime, Key::Text("b".to_owned()));
        let number = sent(&runtime)[before].0;
        let refusal = Refusal {
            tag: tag.to_owned(),
            text: "invented words of the server".to_owned(),
        };
        let answer = Err(refusal);
        heard(&mut runtime, Event::Answered { number, answer });
        assert!(all_said(&runtime).contains(words), "{tag}");
        assert!(!all_said(&runtime).contains("invented words"));
        assert_eq!(sent(&runtime).len(), before + 1, "b is not sent");
    }
}

#[test]
fn the_terminal_goes_when_the_attempt_ends_or_the_connection_is_lost() {
    for end in ["succeeded", "failed", "cancelled"] {
        let (mut runtime, stream) = open("Password: ");
        told(&mut runtime, stream, state(end));
        assert!(runtime.find("sign-in-screen").is_none(), "{end}");
    }
    let (mut runtime, stream) = open("Password: ");
    let before = sent(&runtime).len();
    press(&mut runtime, Key::Text("a".to_owned()));
    press(&mut runtime, Key::Text("b".to_owned()));
    let number = sent(&runtime)[before].0;
    heard(
        &mut runtime,
        Event::Streamed {
            number: stream,
            news: News::Again,
        },
    );
    assert!(runtime.find("sign-in-screen").is_none());
    answered(&mut runtime, number, state("waiting"));
    // What was typed before the loss does not go after it; the size does.
    assert_eq!(sent(&runtime).len(), before + 1);
    told(&mut runtime, stream, asking("Password: ", None));
    assert_eq!(screen(&runtime), "Password:");
    let again = take_all(&mut runtime, before + 1);
    assert_eq!(again.len(), 1);
    assert!(again[0]["size"]["cols"].is_number());
}

/// The middle of a cell of the grid.
fn at(runtime: &Runtime<App>, col: u8, row: u8) -> (f32, f32) {
    let grid = { runtime.elements().into_iter() }
        .find(|element| element.key.as_deref() == Some("sign-in-screen"))
        .expect("the grid");
    let terminal = main_of(runtime).sign_in_terminal().expect("a terminal");
    let wide = terminal.cell_width().expect("a letter was measured");
    let x = grid.rect[0] + 12.0 + (f32::from(col) + 0.25) * wide;
    let y = grid.rect[1] + 8.0 + (f32::from(row) + 0.5) * 17.0;
    (x, y)
}

#[test]
fn a_link_opens_and_selected_words_are_copied() {
    let (mut runtime, _) = open("Open https://example.com/device\r\nCode WXYZ");
    let link = at(&runtime, 12, 0);
    runtime.pointer_move(link.0, link.1);
    settle(&mut runtime);
    runtime.pointer_down(link.0, link.1);
    runtime.pointer_up(link.0, link.1);
    settle(&mut runtime);
    assert_eq!(runtime.take_url_requests(), ["https://example.com/device"]);

    let (from, to) = (at(&runtime, 5, 1), at(&runtime, 9, 1));
    runtime.pointer_down(from.0, from.1);
    runtime.frame(FRAME);
    runtime.pointer_move(to.0, to.1);
    runtime.frame(FRAME);
    runtime.pointer_up(to.0, to.1);
    settle(&mut runtime);
    chord(&mut runtime, 'c');
    let copied = runtime.take_copy_request().map(|write| write.to_string());
    assert_eq!(copied.as_deref(), Some("WXYZ"));

    // The menu of a right click does the same.
    runtime.secondary_down(to.0, to.1);
    runtime.secondary_up(to.0, to.1);
    settle(&mut runtime);
    click(&mut runtime, "sign-in-menu-paste");
    let before = sent(&runtime).len();
    paste(&mut runtime, "from the menu");
    assert_eq!(typed(&take_all(&mut runtime, before)), "from the menu");
}
