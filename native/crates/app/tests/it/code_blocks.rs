//! What a code block and a table offer: wrap, language, other forms.

use rune::clipboard;
use rune::{ElementInfo, Runtime};
use talia_native::app::App;

use crate::{scene, settle};

/// The element keyed `key` inside the block `block` of the answer.
fn element(runtime: &Runtime<App>, block: &str, key: &str) -> ElementInfo {
    let inside = format!("{block}/");
    let found = { runtime.elements().into_iter() }
        .find(|element| element.key.as_deref() == Some(key) && element.path.contains(&inside));
    found.unwrap_or_else(|| panic!("{block}/{key} is drawn"))
}

fn keyed(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    let found =
        { runtime.elements().into_iter() }.find(|element| element.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("{key} is drawn"))
}

fn labelled(runtime: &Runtime<App>, role: &str, label: &str) -> ElementInfo {
    let found = { runtime.elements().into_iter() }
        .find(|element| element.role == role && element.label.as_deref() == Some(label));
    found.unwrap_or_else(|| panic!("a {role} {label:?} is drawn"))
}

/// The words in the heads of the blocks, in order.
fn heads(runtime: &Runtime<App>) -> Vec<String> {
    { runtime.elements().into_iter() }
        .filter(|element| element.key.as_deref() == Some("language"))
        .filter_map(|element| element.text)
        .collect()
}

#[test]
fn a_code_block_names_its_file_or_language() {
    let runtime = scene("code");
    assert_eq!(heads(&runtime), ["src/signal.rs", "sh", "text"]);
}

#[test]
fn the_switch_of_a_code_block_lets_its_lines_run_on_and_wraps_them_again() {
    let mut runtime = scene("code");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let label = |runtime: &Runtime<App>| element(runtime, "code-0", "wrap").label;
    assert_eq!(label(&runtime).as_deref(), Some("Disable line wrap"));
    let wrapped = keyed(&runtime, "code-0").rect[3];
    let page = keyed(&runtime, "rows").rect;
    let other = keyed(&runtime, "code-1").rect;
    runtime.click("code-0/wrap");
    settle(&mut runtime);
    assert_eq!(label(&runtime).as_deref(), Some("Wrap lines"));
    let block = keyed(&runtime, "code-0").rect;
    // The long line is one line now, and only this block changed: it scrolls, the page does not.
    assert!(block[3] < wrapped, "{} then {}", wrapped, block[3]);
    assert_eq!(keyed(&runtime, "rows").rect[2], page[2]);
    assert!(block[2] <= page[2], "{block:?} in {page:?}");
    assert_eq!(keyed(&runtime, "code-1").rect[3], other[3]);
    runtime.click("code-0/copy");
    settle(&mut runtime);
    let copied = board.text().expect("something was copied");
    assert!(
        copied.starts_with("/// The signal") && copied.ends_with("900.0;"),
        "{:?}",
        *copied
    );
    runtime.click("code-0/wrap");
    settle(&mut runtime);
    assert_eq!(label(&runtime).as_deref(), Some("Disable line wrap"));
    assert_eq!(keyed(&runtime, "code-0").rect[3], wrapped);
}

#[test]
fn the_button_of_a_table_copies_it_in_each_of_the_web_apps_forms() {
    let mut runtime = scene("table");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let button = |runtime: &Runtime<App>| labelled(runtime, "button", "Copy table");
    let copy = |runtime: &mut Runtime<App>, form: &str| {
        let pressed = button(runtime).path;
        runtime.click(&pressed);
        settle(runtime);
        let item = labelled(runtime, "menuitem", form).path;
        runtime.click(&item);
        settle(runtime);
        // The menu is gone, and the button says for a moment what happened.
        let left = runtime
            .elements()
            .into_iter()
            .filter(|element| element.role == "menuitem");
        assert_eq!(left.count(), 0);
        labelled(runtime, "button", "Copied");
        let state = &mut runtime
            .state
            .main_mut()
            .expect("the main screen")
            .code_blocks;
        assert!(state.expire(i64::MAX));
        runtime.update(|_, _| ());
        settle(runtime);
    };
    copy(&mut runtime, "Copy as CSV");
    let csv = "Reading,Depth,Signal\nfirst,912,no\nsecond,884,yes\nthird,861,yes";
    assert_eq!(board.text().expect("copied").as_str(), csv);
    copy(&mut runtime, "Copy as Markdown");
    let text = board.text().expect("copied");
    assert!(
        text.starts_with("| Reading | Depth | Signal |\n| --- | ---: | :---: |"),
        "{:?}",
        *text
    );
    copy(&mut runtime, "Copy as HTML");
    let text = board.text().expect("copied");
    assert!(text.starts_with("<table dir=\"ltr\""), "{:?}", *text);
    copy(&mut runtime, "Copy for chat apps");
    let text = board.text().expect("copied");
    assert!(
        text.starts_with("```\nReading  Depth  Signal\n"),
        "{:?}",
        *text
    );
}

#[test]
fn a_mermaid_block_is_drawn_and_shows_its_code_on_request() {
    let mut runtime = scene("diagram");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    assert!(heads(&runtime).is_empty());
    runtime.click("code-0/view");
    settle(&mut runtime);
    assert_eq!(heads(&runtime), ["mermaid"]);
    let source = keyed(&runtime, "source").text.unwrap_or_default();
    assert!(
        source.starts_with("flowchart LR\n  A[Sounding]"),
        "{source}"
    );
    runtime.click("code-0/copy");
    settle(&mut runtime);
    let copied = board.text().expect("something was copied");
    assert!(copied.ends_with("B -->|no| D[Wait]"), "{:?}", *copied);
    assert_eq!(
        element(&runtime, "code-0", "view").label.as_deref(),
        Some("Show diagram")
    );
    runtime.click("code-0/view");
    settle(&mut runtime);
    assert!(heads(&runtime).is_empty());
}

#[test]
fn a_diagram_that_cannot_be_drawn_is_a_code_block() {
    let mut runtime = scene("diagram-wrong");
    assert_eq!(heads(&runtime), ["mermaid"]);
    let source = keyed(&runtime, "source").text.unwrap_or_default();
    assert_eq!(source, "not a diagram");
    let buttons: Vec<String> = { runtime.elements().into_iter() }
        .filter(|element| element.role == "button" && element.path.contains("code-0"))
        .filter_map(|element| element.label)
        .collect();
    assert_eq!(buttons, ["Disable line wrap", "Copy code"]);
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    runtime.click("code-0/copy");
    settle(&mut runtime);
    let copied = board.text().expect("something was copied");
    assert_eq!(*copied, "not a diagram");
}
