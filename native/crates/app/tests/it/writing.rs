//! What is put into the message field: a paste, Return in lists, quotes and code, and the
//! language of a code block.

use rune::{ClipboardContent, Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native_client::Action;

use crate::attached_words::told;
use crate::window::{actions, main_of};
use crate::{scene, settle};

fn command(key: Key, shift: bool) -> KeyEvent {
    let mut event = KeyEvent::from(key);
    event.mods = Mods {
        cmd: true,
        shift,
        ..Mods::NONE
    };
    event
}

fn field() -> Runtime<App> {
    let mut runtime = scene("tools");
    // No picture is on the clipboard, whatever the machine's own holds.
    runtime.state.clipboard = || None;
    runtime.click("message");
    runtime
}

fn type_in(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// Ctrl or ⌘ with V, and the clipboard's answer.
fn paste(runtime: &mut Runtime<App>, text: &str) {
    runtime.key(command(Key::Command('v'), false));
    settle(runtime);
    let asked = runtime.take_paste_requests();
    let id = asked.first().expect("the clipboard is asked").id;
    runtime.complete_paste(id, Some(ClipboardContent::new(text)));
    settle(runtime);
}

fn draft(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft.text.to_string()
}

fn files(runtime: &Runtime<App>) -> Vec<(String, usize)> {
    let files = main_of(runtime).files().iter();
    files
        .map(|file| (file.name.clone(), file.bytes.len()))
        .collect()
}

#[test]
fn a_long_pasted_text_becomes_a_file_of_the_message() {
    let mut runtime = field();
    type_in(&mut runtime, "See ");
    let long = "x".repeat(40_000);
    paste(&mut runtime, &long);
    paste(&mut runtime, &long);
    // Each stands in the words as its chip, which says all that a row would.
    let words = told(&main_of(&runtime).draft_words());
    assert_eq!(words, "See <pasted-text.txt> <pasted-text-2.txt> ");
    let names = [("pasted-text.txt", 40_000), ("pasted-text-2.txt", 40_000)];
    let names = names.map(|(name, size)| (name.to_owned(), size));
    assert_eq!(files(&runtime), names);
    assert!(runtime.find("files").is_none());
}

#[test]
fn a_paste_as_plain_text_stays_in_the_message_however_long() {
    let mut runtime = field();
    runtime.key(command(Key::Command('v'), true));
    settle(&mut runtime);
    let asked = runtime.take_clipboard_read_requests();
    let id = asked.first().expect("the clipboard is read").id;
    let long = "x".repeat(40_000);
    runtime.complete_clipboard_read(id, ClipboardContent::new(long.clone()));
    settle(&mut runtime);
    assert_eq!(draft(&runtime), long);
    assert!(files(&runtime).is_empty());
}

#[test]
fn a_text_too_long_for_a_message_is_refused_as_plain_text() {
    let mut runtime = field();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.paste_plain(&"x".repeat(120_001));
    });
    settle(&mut runtime);
    assert_eq!(draft(&runtime), "");
    let notice = main_of(&runtime).notice.clone().expect("it is said");
    assert!(notice.starts_with("Pasted text is too large for this message."));
}

#[test]
fn pasted_lines_go_on_with_the_list_and_the_quote_they_are_pasted_into() {
    let mut runtime = field();
    type_in(&mut runtime, "- ");
    paste(&mut runtime, "one\r\ntwo");
    assert_eq!(draft(&runtime), "- one\n- two");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let end = main.draft.text.len();
        main.draft.set_selection(0, end);
    });
    type_in(&mut runtime, "> ");
    paste(&mut runtime, "one\ntwo");
    assert_eq!(draft(&runtime), "> one\n> two");
    // What is only text is the field's own to paste.
    paste(&mut runtime, " three");
    assert_eq!(draft(&runtime), "> one\n> two three");
}

fn key(runtime: &mut Runtime<App>, key: Key, shift: bool) {
    let mut event = KeyEvent::from(key);
    event.mods = Mods {
        shift,
        ..Mods::NONE
    };
    runtime.key(event);
    settle(runtime);
}

fn sent(runtime: &Runtime<App>) -> Option<String> {
    match actions(runtime).last() {
        Some(Action::Send { message, .. }) => Some(message.text.clone()),
        _ => None,
    }
}

#[test]
fn shift_return_goes_on_with_a_list_and_a_quote_and_return_sends_the_web_apps_markdown() {
    let mut runtime = field();
    type_in(&mut runtime, "- one");
    key(&mut runtime, Key::Enter, true);
    type_in(&mut runtime, "two");
    key(&mut runtime, Key::Enter, true);
    // From an empty item the list is left.
    key(&mut runtime, Key::Enter, true);
    type_in(&mut runtime, "> said");
    key(&mut runtime, Key::Enter, true);
    type_in(&mut runtime, "twice");
    key(&mut runtime, Key::Enter, true);
    key(&mut runtime, Key::Enter, true);
    type_in(&mut runtime, "done");
    assert_eq!(draft(&runtime), "- one\n- two\n> said\n> twice\ndone");
    key(&mut runtime, Key::Enter, false);
    // The web app sets what follows a quote apart from it.
    assert_eq!(
        sent(&runtime).as_deref(),
        Some("- one\n- two\n> said\n> twice\n\ndone")
    );
}

#[test]
fn return_in_a_code_block_is_a_line_of_code_and_two_empty_ones_leave_it() {
    let mut runtime = field();
    type_in(&mut runtime, "```rust");
    key(&mut runtime, Key::Enter, false);
    type_in(&mut runtime, "    wait();");
    key(&mut runtime, Key::Enter, false);
    assert_eq!(draft(&runtime), "```rust\n    wait();\n    \n```");
    assert_eq!(sent(&runtime), None);
    // Two empty lines at the end of the block, and the caret is behind it.
    key(&mut runtime, Key::Enter, false);
    key(&mut runtime, Key::Enter, false);
    assert_eq!(draft(&runtime), "```rust\n    wait();\n```\n");
    type_in(&mut runtime, "why?");
    key(&mut runtime, Key::Enter, false);
    assert_eq!(
        sent(&runtime).as_deref(),
        Some("```rust\n    wait();\n```\nwhy?")
    );
}

#[test]
fn the_language_of_a_code_block_is_chosen_from_a_list_that_can_be_searched() {
    let mut runtime = field();
    assert!(runtime.find("code-language").is_none());
    type_in(&mut runtime, "```");
    key(&mut runtime, Key::Enter, false);
    type_in(&mut runtime, "x");
    runtime.click("code-language");
    settle(&mut runtime);
    assert!(runtime.find("language:rust").is_some());
    type_in(&mut runtime, "py");
    assert!(runtime.find("language:python").is_some());
    assert!(runtime.find("language:rust").is_none());
    key(&mut runtime, Key::Enter, false);
    assert_eq!(draft(&runtime), "```python\nx\n```");
    assert!(runtime.find("languages").is_none());
    // The field has the keyboard again, where the caret was.
    type_in(&mut runtime, "y");
    assert_eq!(draft(&runtime), "```python\nxy\n```");

    runtime.click("code-language");
    settle(&mut runtime);
    type_in(&mut runtime, "nothing has this");
    assert!(runtime.find("language-none").is_some());
    key(&mut runtime, Key::Escape, false);
    assert!(runtime.find("languages").is_none());
    runtime.click("code-language");
    settle(&mut runtime);
    type_in(&mut runtime, "plain");
    runtime.click("language:");
    settle(&mut runtime);
    assert_eq!(draft(&runtime), "```\nxy\n```");
}

/// Where the element keyed `key` stands, from its top to its bottom.
fn span(runtime: &Runtime<App>, key: &str) -> (f32, f32) {
    let found = runtime.elements().into_iter().find(|element| {
        let last = element.path.rsplit('/').next();
        !element.exiting && last == Some(key)
    });
    let [_, top, _, height] = found.unwrap_or_else(|| panic!("no {key}")).rect;
    (top, top + height)
}

#[test]
fn the_list_of_languages_opens_on_the_blocks_own_language() {
    let mut runtime = field();
    type_in(&mut runtime, "```rust");
    key(&mut runtime, Key::Enter, false);
    type_in(&mut runtime, "x");
    runtime.click("code-language");
    settle(&mut runtime);
    let (list, row) = (span(&runtime, "languages"), span(&runtime, "language:rust"));
    assert!(
        row.0 >= list.0 - 1.0 && row.1 <= list.1 + 1.0,
        "{row:?} in {list:?}"
    );
    // Return takes the one marked, which is the block's own: nothing changes.
    key(&mut runtime, Key::Enter, false);
    assert_eq!(draft(&runtime), "```rust\nx\n```");
}
