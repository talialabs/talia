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
        &*copied
    );
    runtime.click("code-0/wrap");
    settle(&mut runtime);
    assert_eq!(label(&runtime).as_deref(), Some("Disable line wrap"));
    assert_eq!(keyed(&runtime, "code-0").rect[3], wrapped);
}
