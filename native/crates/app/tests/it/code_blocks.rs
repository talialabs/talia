//! What a code block and a table offer: wrap, language, other forms.

use rune::clipboard;
use rune::{ElementInfo, Runtime};
use serde_json::{Value, json};
use talia_native::app::right::Surface;
use talia_native::app::{App, Server};
use talia_native_client::{Action, Event, News, Refusal};

use crate::{FRAME, scene, settle};

/// The element keyed `key` inside the block `block` of the answer.
fn element(runtime: &Runtime<App>, block: &str, key: &str) -> ElementInfo {
    let inside = format!("{block}/");
    let found = { runtime.elements().into_iter() }
        .find(|element| element.key.as_deref() == Some(key) && element.path.contains(&inside));
    found.unwrap_or_else(|| panic!("{block}/{key} is drawn"))
}

/// The lines of the source that the block `block` shows.
fn lines(runtime: &Runtime<App>, block: &str) -> Vec<String> {
    let inside = format!("{block}/");
    { runtime.elements().into_iter() }
        .filter(|element| element.path.contains(&inside) && element.path.contains("source/"))
        .filter(|element| element.role == "text")
        .filter_map(|element| element.text)
        .collect()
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
        .filter_map(|element| element.label)
        .collect()
}

#[test]
fn a_code_block_names_its_file_or_language() {
    let runtime = scene("code");
    // A file says its name, a language with an icon of its own shows that, others their word.
    assert_eq!(heads(&runtime), ["src/signal.rs", "Language: sh", "text"]);
}

/// The web app wraps inside a word when it has to (`overflow-wrap: anywhere`).
#[test]
fn a_word_with_no_place_to_break_wraps_and_stays_in_sight() {
    let runtime = scene("long-words");
    let part = |key: &str| {
        let inside = "text:answer/";
        let found = { runtime.elements().into_iter() }
            .find(|element| element.key.as_deref() == Some(key) && element.path.contains(inside));
        found.unwrap_or_else(|| panic!("{key} of the answer is drawn"))
    };
    // A paragraph, a list, code in a line and a link: each is several lines, not one that runs out.
    for key in ["b0", "b1", "b2", "b3"] {
        let rect = part(key).rect;
        assert!(rect[3] > 60.0, "{key} is {} high", rect[3]);
    }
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
    let source = lines(&runtime, "code-0");
    assert_eq!(
        source[..2],
        ["flowchart LR", "  A[Sounding] --> B{Below the limit?}"]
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
    assert_eq!(lines(&runtime, "code-0"), ["not a diagram"]);
    let buttons: Vec<String> = { runtime.elements().into_iter() }
        .filter(|element| element.role == "button" && element.path.contains("code-0"))
        .filter_map(|element| element.label)
        .collect();
    assert_eq!(buttons, ["Disable line wrap", "Copy code"]);
    assert_eq!(element(&runtime, "code-0", "copy").role, "button");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    runtime.click("code-0/copy");
    settle(&mut runtime);
    let copied = board.text().expect("something was copied");
    assert_eq!(*copied, "not a diagram");
}

#[test]
fn a_diff_has_the_head_of_a_code_block_and_its_switch() {
    let mut runtime = scene("diff-block");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    assert_eq!(heads(&runtime), ["Language: diff"]);
    let block = |runtime: &Runtime<App>| keyed(runtime, "code-1048576").rect;
    let wrapped = block(&runtime);
    runtime.click("code-1048576/wrap");
    settle(&mut runtime);
    let label = element(&runtime, "code-1048576", "wrap").label;
    assert_eq!(label.as_deref(), Some("Wrap lines"));
    assert_eq!(block(&runtime)[2], wrapped[2]);
    runtime.click("code-1048576/copy");
    settle(&mut runtime);
    let copied = board.text().expect("something was copied");
    assert!(
        copied.contains("-    limit: 800,\n+    limit: 900,"),
        "{:?}",
        *copied
    );
}

#[test]
fn a_mermaid_block_stays_source_while_it_arrives() {
    let runtime = scene("diagram-arriving");
    assert_eq!(heads(&runtime), ["mermaid"]);
    let labels: Vec<String> = { runtime.elements().into_iter() }
        .filter_map(|element| element.label)
        .collect();
    assert!(
        !labels
            .iter()
            .any(|label| label == "Show code" || label == "Expand diagram")
    );
    let source = lines(&runtime, "code-0");
    assert_eq!(source.first().map(String::as_str), Some("flowchart LR"));
}

#[test]
fn a_diagram_is_shown_large_and_closed_again() {
    let mut runtime = scene("diagram");
    let small = labelled(&runtime, "button", "Expand diagram");
    runtime.click(&small.path);
    settle(&mut runtime);
    let large = labelled(
        &runtime,
        "dialog",
        "Expanded image preview: Mermaid diagram",
    );
    assert!(
        large.rect[2] > small.rect[2],
        "{:?} {:?}",
        large.rect,
        small.rect
    );
    let close = labelled(&runtime, "button", "Close image preview").path;
    runtime.click(&close);
    settle(&mut runtime);
    assert!(runtime.find("preview").is_none());
}

/// The payloads of the calls of one method that the app has asked for.
fn calls(runtime: &Runtime<App>, method: &str) -> Vec<Value> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    { actions.iter() }
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_line_of_a_shell_is_run_in_a_new_terminal() {
    let mut runtime = scene("code");
    runtime.click("code-1/run");
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "terminal.open").len(), 1);
    assert!(calls(&runtime, "terminal.write").is_empty());
    let numbers: Vec<u64> = {
        let main = runtime.state.main().expect("the main screen");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        { actions.iter() }
            .filter_map(|action| match action {
                Action::Call { number, call, .. } if call.method == "terminal.open" => {
                    Some(*number)
                }
                _ => None,
            })
            .collect()
    };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        for number in numbers {
            let answer = Ok(json!({}));
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(&mut runtime);
    let typed = &calls(&runtime, "terminal.write")[0]["data"];
    assert_eq!(typed, "cargo test -p signal -- --nocapture\r");
}

/// The numbers of the calls of one method, or of the streams that follow it.
fn numbers(runtime: &Runtime<App>, method: &str) -> Vec<u64> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    { actions.iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some(*number),
            Action::Follow { number, follow } if follow.method == method => Some(*number),
            _ => None,
        })
        .collect()
}

fn hear(runtime: &mut Runtime<App>, event: Event) {
    runtime.update(|app, _| app.main_mut().expect("the main screen").heard(event));
    settle(runtime);
}

/// Answers the newest request for a shell.
fn answer_open(runtime: &mut Runtime<App>, answer: Result<Value, Refusal>) {
    let number = *numbers(runtime, "terminal.open").last().expect("a shell");
    hear(runtime, Event::Answered { number, answer });
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| one.text.is_some_and(|text| text.contains(words)))
}

const NOT_RUN: &str = "The command was not run: cargo test -p signal -- --nocapture";

#[test]
fn a_line_is_not_run_after_the_connection_was_lost() {
    let mut runtime = scene("code");
    runtime.click("code-1/run");
    settle(&mut runtime);
    // The request is asked again on the new connection, and the follows say so first.
    let number = numbers(&runtime, "subscribeTerminalMetadata")[0];
    let news = News::Again;
    hear(&mut runtime, Event::Streamed { number, news });
    answer_open(&mut runtime, Ok(json!({})));
    assert!(calls(&runtime, "terminal.write").is_empty());
    assert!(says(&runtime, NOT_RUN));
}

#[test]
fn a_line_is_not_run_in_a_terminal_opened_again_after_a_refusal() {
    let mut runtime = scene("code");
    // With the server's list heard, a closed terminal's number is free again.
    runtime.update(|app, _| app.main_mut().expect("main").new_terminal());
    settle(&mut runtime);
    let number = numbers(&runtime, "subscribeTerminalMetadata")[0];
    let news = News::Values(Vec::new());
    hear(&mut runtime, Event::Streamed { number, news });
    runtime.update(|app, _| app.main_mut().expect("main").run_in_terminal("make"));
    settle(&mut runtime);
    let refusal = Refusal {
        tag: "TerminalCwdNotFoundError".to_owned(),
        text: "No shell".to_owned(),
    };
    answer_open(&mut runtime, Err(refusal));
    assert!(says(&runtime, "The command was not run: make"));
    let id = calls(&runtime, "terminal.open").last().expect("a shell")["terminalId"]
        .as_str()
        .expect("an id")
        .to_owned();

    let tab = Surface::Terminal(id.clone()).id();
    runtime.update(|app, _| app.main_mut().expect("main").close_surface(&tab));
    settle(&mut runtime);
    runtime.update(|app, _| app.main_mut().expect("main").new_terminal());
    settle(&mut runtime);
    let opened = calls(&runtime, "terminal.open");
    assert_eq!(opened.last().expect("a shell")["terminalId"], id.as_str());
    answer_open(&mut runtime, Ok(json!({})));
    assert!(calls(&runtime, "terminal.write").is_empty());
}

#[test]
fn a_line_is_not_run_once_its_thread_was_left() {
    let mut runtime = scene("code");
    runtime.click("code-1/run");
    settle(&mut runtime);
    let left = runtime.state.main().expect("main").thread_id();
    let left = left.expect("a thread").to_owned();
    runtime.update(|app, _| app.main_mut().expect("main").open_thread("elsewhere"));
    settle(&mut runtime);
    runtime.update(|app, _| app.main_mut().expect("main").open_thread(&left));
    settle(&mut runtime);
    answer_open(&mut runtime, Ok(json!({})));
    assert!(calls(&runtime, "terminal.write").is_empty());
}

/// The words of every element that holds some.
fn words(runtime: &Runtime<App>) -> Vec<String> {
    { runtime.elements().into_iter() }
        .filter_map(|element| element.text)
        .collect()
}

#[test]
fn a_table_too_wide_to_be_drawn_says_so_and_is_copied_whole() {
    let mut runtime = scene("wide-table");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let said = "128 of 200 columns are shown. “Copy table” has all of them.";
    let notes = { words(&runtime).into_iter() }
        .filter(|words| words.contains("columns are shown"))
        .collect::<Vec<_>>();
    assert_eq!(notes, [said]);
    let button = labelled(&runtime, "button", "Copy table").path;
    runtime.click(&button);
    settle(&mut runtime);
    let item = labelled(&runtime, "menuitem", "Copy as CSV").path;
    runtime.click(&item);
    settle(&mut runtime);
    let copied = board.text().expect("something was copied");
    assert!(copied.contains(",h199,h200"), "the head has every column");
    assert!(copied.contains(",v199,v200"), "the row has every column");
}

#[test]
fn a_long_table_has_its_last_row() {
    let runtime = scene("long-table");
    let words = words(&runtime);
    let cut = words.iter().find(|words| words.contains("more row"));
    assert_eq!(cut, None);
    assert!(words.iter().any(|words| words == "mark 2100"));
}

#[test]
fn a_table_is_copied_as_a_picture() {
    let mut runtime = scene("table");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let button = labelled(&runtime, "button", "Copy table").path;
    runtime.click(&button);
    settle(&mut runtime);
    let item = labelled(&runtime, "menuitem", "Copy as PNG").path;
    runtime.click(&item);
    settle(&mut runtime);
    for _ in 0..30 {
        runtime.update(|_, _| ());
        runtime.frame(FRAME);
    }
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.notice, None);
    assert!(main.code_blocks.picture().is_none(), "the drawing is gone");
    let content = board.content().expect("something was copied");
    let (width, height) = content.image().expect("a picture").size();
    assert!(width > 150 && height > 60, "{width} by {height}");
}

#[test]
fn without_word_wrap_a_block_runs_on_until_its_switch_says_otherwise() {
    let mut runtime = scene("code");
    let wrapped = keyed(&runtime, "code-0").rect[3];
    runtime.update(|app, _| app.main_mut().expect("main").apply_word_wrap(false));
    settle(&mut runtime);
    let label = element(&runtime, "code-0", "wrap").label;
    assert_eq!(label.as_deref(), Some("Wrap lines"));
    assert!(keyed(&runtime, "code-0").rect[3] < wrapped);
    runtime.click("code-0/wrap");
    settle(&mut runtime);
    assert_eq!(keyed(&runtime, "code-0").rect[3], wrapped);
}

#[test]
fn alerts_and_insights_are_named_and_keep_their_words() {
    let runtime = scene("callouts");
    let words: Vec<(String, String)> = { runtime.elements().into_iter() }
        .filter_map(|element| Some((element.path, element.text?)))
        .collect();
    for (name, said) in [
        ("Warning", "float sticks"),
        ("Insight", "second reading"),
        ("Tip", "Tap the pipe"),
    ] {
        let inside = format!("{}/", labelled(&runtime, "note", name).path);
        let has = |part: &str| {
            { words.iter() }.any(|(path, text)| path.starts_with(&inside) && text.contains(part))
        };
        assert!(has(name) && has(said), "{name}: {words:?}");
    }
    let answer = format!("{}/", labelled(&runtime, "article", "Answer").path);
    let marked: Vec<&(String, String)> = { words.iter() }
        .filter(|(path, _)| path.starts_with(&answer))
        .filter(|(_, text)| text.contains("[!") || text.contains('★'))
        .collect();
    assert!(marked.is_empty(), "{marked:?}");
}

#[test]
fn footnotes_are_numbered_and_listed_below_the_answer() {
    let runtime = scene("footnotes");
    let notes = labelled(&runtime, "group", "Footnotes");
    let words: Vec<(String, String)> = { runtime.elements().into_iter() }
        .filter_map(|element| Some((element.path, element.text?)))
        .collect();
    assert!(!words.iter().any(|(_, text)| text.contains("[^")));
    let inside = format!("{}/", notes.path);
    let listed = |part: &str| {
        { words.iter() }.any(|(path, text)| path.starts_with(&inside) && text.contains(part))
    };
    assert!(listed("old gauge") && listed("gauge-2"), "{words:?}");
    assert!(words.iter().any(|(_, text)| text.contains("twice¹")));
}

#[test]
fn a_table_in_a_list_or_a_quote_or_a_sent_message_has_its_rows_and_says_of_its_columns() {
    let mut runtime = scene("nested-tables");
    let words_at_first = words(&runtime);
    let cut = words_at_first
        .iter()
        .find(|words| words.contains("more row"));
    assert_eq!(cut, None);
    assert!(words_at_first.iter().any(|words| words == "mark 2100"));
    let noted = |runtime: &Runtime<App>, note: &str| words(runtime).iter().any(|one| one == note);
    assert!(noted(
        &runtime,
        "Of a table above, 128 of 200 columns are shown."
    ));
    // The sent message is far above the long answer: it is built once it is scrolled to.
    for _ in 0..3 {
        runtime.wheel(800.0, 450.0, 200_000.0);
        settle(&mut runtime);
    }
    assert!(noted(
        &runtime,
        "Of a table above, 128 of 130 columns are shown."
    ));
}
