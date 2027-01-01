//! What is put into the message field: a paste, Return in lists, quotes and code, and the
//! language of a code block.

use rune::{ClipboardContent, Key, KeyEvent, Mods, Runtime};
use talia_native::app::{App, PaneId};
use talia_native_client::Action;
use talia_native_client::writing::matching_languages;

use crate::attached_words::told;
use crate::panes::both;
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

/// The key of a part of the list of languages, which each pane has for itself: "-trigger", "-option-rust".
fn of_list(runtime: &Runtime<App>, part: &str) -> String {
    format!("code-language:{}{part}", main_of(runtime).pane_key())
}

fn has(runtime: &Runtime<App>, part: &str) -> bool {
    let key = of_list(runtime, part);
    let mut all = runtime.elements().into_iter();
    all.any(|one| one.key.as_deref() == Some(&*key) && !one.exiting)
}

fn presses(runtime: &mut Runtime<App>, part: &str) {
    let key = of_list(runtime, part);
    runtime.click(&key);
    settle(runtime);
}

#[test]
fn the_language_of_a_code_block_is_chosen_from_a_list_that_can_be_searched() {
    let mut runtime = field();
    assert!(!has(&runtime, "-trigger"));
    type_in(&mut runtime, "```");
    key(&mut runtime, Key::Enter, false);
    type_in(&mut runtime, "x");
    presses(&mut runtime, "-trigger");
    assert!(has(&runtime, "-option-asm"));
    type_in(&mut runtime, "py");
    assert!(has(&runtime, "-option-python"));
    assert!(!has(&runtime, "-option-rust"));
    key(&mut runtime, Key::Enter, false);
    assert_eq!(draft(&runtime), "```python\nx\n```");
    assert!(!has(&runtime, "-content"));
    // The field has the keyboard again, where the caret was.
    type_in(&mut runtime, "y");
    assert_eq!(draft(&runtime), "```python\nxy\n```");

    presses(&mut runtime, "-trigger");
    type_in(&mut runtime, "nothing has this");
    assert!(!has(&runtime, "-option-python"));
    key(&mut runtime, Key::Enter, false);
    assert!(has(&runtime, "-content"), "there is nothing to take");
    key(&mut runtime, Key::Escape, false);
    assert!(!has(&runtime, "-content"));
    type_in(&mut runtime, "z");
    assert_eq!(draft(&runtime), "```python\nxyz\n```");
    presses(&mut runtime, "-trigger");
    type_in(&mut runtime, "plain");
    presses(&mut runtime, "-option-");
    assert_eq!(draft(&runtime), "```\nxyz\n```");
}

/// As the web app's list, whose answers the client's tests are held to.
#[test]
fn a_language_is_found_by_its_name_its_word_and_by_what_else_it_is_called() {
    let mut runtime = field();
    type_in(&mut runtime, "```brainstorm");
    key(&mut runtime, Key::Enter, false);
    presses(&mut runtime, "-trigger");
    // One that is not listed stands over the others.
    assert!(has(&runtime, "-option-brainstorm"));
    for (typed, own) in [
        ("ts", false),
        ("yml", false),
        ("RS", false),
        ("script", false),
        ("sh", false),
        ("c", false),
        ("brain", true),
    ] {
        type_in(&mut runtime, typed);
        let start = of_list(&runtime, "-option-");
        let mut shown: Vec<_> = { runtime.elements().into_iter() }
            .filter(|one| !one.exiting)
            .filter_map(|one| Some((one.rect[1], one.key?.strip_prefix(&start)?.to_owned())))
            .collect();
        shown.sort_by(|one, other| one.0.total_cmp(&other.0));
        let shown: Vec<_> = shown.into_iter().map(|(_, id)| id).collect();
        let found = matching_languages(typed).into_iter().map(|(id, _)| id);
        let found: Vec<_> = { own.then_some("brainstorm").into_iter() }
            .chain(found)
            .collect();
        assert!(!shown.is_empty(), "{typed}");
        // Only those in sight are made.
        assert_eq!(shown, found[..shown.len()], "{typed}");
        for _ in typed.chars() {
            key(&mut runtime, Key::Backspace, false);
        }
    }
}

#[test]
fn the_list_of_languages_opens_with_an_arrow_and_tab_goes_on_from_its_button() {
    let mut runtime = field();
    type_in(&mut runtime, "```rust");
    key(&mut runtime, Key::Enter, false);
    let held = |runtime: &Runtime<App>| {
        let held = runtime.elements().into_iter().find(|one| one.focused);
        held.map(|one| one.path).unwrap_or_default()
    };
    let button = of_list(&runtime, "-trigger");
    let on_button = |runtime: &mut Runtime<App>| {
        let button = button.clone();
        runtime.update(|_, tx| tx.focus(button, true));
        settle(runtime);
        held(runtime)
    };
    let at = on_button(&mut runtime);
    key(&mut runtime, Key::Tab, false);
    let next = held(&runtime);
    assert_ne!(next, at);
    on_button(&mut runtime);
    key(&mut runtime, Key::Down, false);
    assert!(has(&runtime, "-content"));
    assert!(held(&runtime).contains("-search"), "{}", held(&runtime));
    key(&mut runtime, Key::Tab, false);
    assert!(!has(&runtime, "-content"));
    assert_eq!(held(&runtime), next);
}

/// Two threads side by side, with the caret in a code block of each message.
fn two_with_code() -> (Runtime<App>, [PaneId; 2]) {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    for pane in [left, right] {
        main.in_pane(pane, |main| {
            main.set_draft_words("```c\nx\n```");
            main.draft.set_caret("```c\nx".len());
        });
    }
    settle(&mut runtime);
    (runtime, [left, right])
}

/// Each pane has a code block being written: the list hangs on its own button and writes there.
#[test]
fn the_languages_of_two_panes_are_those_of_their_own_messages() {
    let (mut runtime, [left, right]) = two_with_code();
    for (pane, other) in [(right, left), (left, right)] {
        let words = |runtime: &Runtime<App>, pane| {
            let main = main_of(runtime);
            main.with_pane(pane, |main| main.draft_words())
                .expect("the pane")
        };
        let before = words(&runtime, other);
        let list =
            main_of(&runtime).with_pane(pane, |main| format!("code-language:{}", main.pane_key()));
        let list = list.expect("the pane");
        runtime.click(&format!("{list}-trigger"));
        settle(&mut runtime);
        let find = |runtime: &Runtime<App>, part: &str| {
            let (x, y, wide, high) = runtime.find(&format!("{list}{part}")).expect("shown");
            [x, y, wide, high]
        };
        let (button, panel) = (find(&runtime, "-trigger"), find(&runtime, "-content"));
        assert!((button[0] - panel[0]).abs() < 2.0, "{button:?} {panel:?}");
        type_in(&mut runtime, "rs");
        key(&mut runtime, Key::Enter, false);
        assert!(words(&runtime, pane).starts_with("```rust\n"));
        assert_eq!(words(&runtime, other), before);
    }
}

/// Where the element keyed `key` stands, from its top to its bottom.
fn span(runtime: &Runtime<App>, key: &str) -> (f32, f32) {
    let found = runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key));
    let [_, top, _, height] = found.unwrap_or_else(|| panic!("no {key}")).rect;
    (top, top + height)
}

#[test]
fn the_list_of_languages_opens_on_the_blocks_own_language() {
    let mut runtime = field();
    type_in(&mut runtime, "```rust");
    key(&mut runtime, Key::Enter, false);
    type_in(&mut runtime, "x");
    presses(&mut runtime, "-trigger");
    let [list, row] =
        ["-rows", "-option-rust"].map(|part| span(&runtime, &of_list(&runtime, part)));
    assert!(
        row.0 >= list.0 - 1.0 && row.1 <= list.1 + 1.0,
        "{row:?} in {list:?}"
    );
    // Return takes the one marked, which is the block's own: nothing changes.
    key(&mut runtime, Key::Enter, false);
    assert_eq!(draft(&runtime), "```rust\nx\n```");
}
