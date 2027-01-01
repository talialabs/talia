//! Browsing a project: its tree, going to a file, searching in all files.

use std::cell::Cell;
use std::rc::Rc;

use rune::clipboard;
use rune::{Env, Key, KeyEvent, Mods, PhysicalInput, QuitKeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::conversation::Opened;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main};
use talia_native::web_engine::scripted::Scripted;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::attached::{File, Source};
use talia_native_client::{Action, Event, Store};
use talia_native_parts::values::TIP_WAIT;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::workflows::calls;
use crate::{FRAME, beside, enter, settle};

thread_local! {
    /// How long after the scene's noon it is.
    static LATER: Cell<i64> = const { Cell::new(0) };
}

/// [`crate::scene`] with a clock that [`wait`] moves.
fn timed(name: &str) -> Runtime<App> {
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), || scenes::NOW + LATER.get());
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == name)
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    runtime
}

/// What was typed has rested long enough.
fn wait(runtime: &mut Runtime<App>) {
    LATER.set(LATER.get() + 600);
    runtime.update(|_, _| ());
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

/// ⌘ and a letter, with Shift where `shift`.
fn command(runtime: &mut Runtime<App>, letter: char, shift: bool) {
    let mods = Mods {
        cmd: true,
        logo: cfg!(target_os = "macos"),
        shift,
        ..Mods::default()
    };
    let mut event = KeyEvent::from(Key::Command(letter));
    event.mods = mods;
    runtime.key(event);
    settle(runtime);
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    let all: Vec<String> = runtime
        .elements()
        .iter()
        .map(|one| one.path.clone())
        .collect();
    assert!(runtime.find(key).is_some(), "no {key} DEBUG {all:#?}");
    runtime.click(key);
    settle(runtime);
}

/// The requests of `method`, oldest first.
fn asked(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

/// The server answers the newest request of `method`.
pub(crate) fn answer(runtime: &mut Runtime<App>, method: &str, value: Value) {
    let number = asked(runtime, method).last().expect("a request").0;
    runtime.update(move |app, _| {
        app.main_mut()
            .expect("the main screen")
            .heard(Event::Answered {
                number,
                answer: Ok(value),
            });
    });
    settle(runtime);
}

fn labels(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    elements.into_iter().filter_map(|one| one.label).collect()
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    elements
        .iter()
        .any(|one| one.label.as_deref() == Some(words) || one.text.as_deref() == Some(words))
}

fn open_file(runtime: &Runtime<App>) -> Option<String> {
    match main_of(runtime).surface() {
        Some(Surface::File(path)) => Some(path.clone()),
        _ => None,
    }
}

#[test]
fn a_folder_is_read_when_it_is_opened_and_a_file_opens_from_the_tree() {
    let mut runtime = timed("project-files");
    assert!(shows(&runtime, "signal"), "{:?}", labels(&runtime));
    let listed = |runtime: &Runtime<App>| -> Vec<String> {
        let calls = asked(runtime, "projects.listEntries");
        calls
            .iter()
            .map(|(_, payload)| payload["directoryPath"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(listed(&runtime), ["", "src"]);
    // Git's marks: of the file, and of the folders above it.
    assert!(shows(&runtime, "src, has changes"));
    assert!(shows(&runtime, "docs, has changes"));
    click(&mut runtime, "src/signal");
    assert_eq!(listed(&runtime), ["", "src", "src/signal"]);
    answer(
        &mut runtime,
        "projects.listEntries",
        json!({"entries": [{"path": "src/signal/horn.rs", "kind": "file"}], "truncated": false}),
    );
    assert!(
        shows(&runtime, "horn.rs, modified"),
        "{:?}",
        labels(&runtime)
    );

    click(&mut runtime, "src/signal/horn.rs");
    assert_eq!(open_file(&runtime).as_deref(), Some("src/signal/horn.rs"));
    let main = main_of(&runtime);
    assert!(main.is_preview(main.held().expect("a file's tab")));
    // The tree's own tab goes.
    assert_eq!(beside::tabs(&runtime), ["file:src/signal/horn.rs"]);
    assert_eq!(asked(&runtime, "projects.readFile").len(), 1);
    // The next file opened from the tree takes the tab.
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .open_project_file("src/lamp.rs", None, true);
    });
    settle(&mut runtime);
    assert_eq!(beside::tabs(&runtime), ["file:src/lamp.rs"]);
    // The side panel is wide enough for both: the tree stays beside the file.
    assert!(runtime.find("src/lamp.rs").is_some());
    assert!(runtime.find("file-preview").is_some());
}

#[test]
fn refresh_reads_the_picture_that_is_open_again_and_waits_for_the_answer() {
    let mut runtime = timed("project-files");
    let pictures = |runtime: &Runtime<App>| asked(runtime, "assets.createUrl").len();
    let before = pictures(&runtime);
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .open_project_file("lamp.png", None, true);
    });
    settle(&mut runtime);
    assert_eq!(pictures(&runtime), before + 1);
    // The folders are read again since the scene's change; all of it is here now.
    let folders = asked(&runtime, "projects.listEntries");
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        for (number, _) in folders {
            let answer = Ok(json!({"entries": [], "truncated": false}));
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(&mut runtime);
    assert!(shows(&runtime, "Refresh files"), "{:?}", labels(&runtime));
    click(&mut runtime, "files-refresh");
    assert_eq!(pictures(&runtime), before + 2);
    // Until the folders are here a press has nothing to add.
    assert!(shows(&runtime, "Refreshing…"));
    click(&mut runtime, "files-refresh");
    assert_eq!(pictures(&runtime), before + 2);
}

#[test]
fn the_filter_shows_what_the_server_finds_with_the_folders_above() {
    let mut runtime = timed("project-files");
    click(&mut runtime, "files-filter");
    enter_slowly(&mut runtime, "horn");
    assert!(asked(&runtime, "projects.searchEntries").is_empty());
    wait(&mut runtime);
    let search = asked(&runtime, "projects.searchEntries");
    assert_eq!(search.last().unwrap().1["query"], "horn");
    assert_eq!(search.last().unwrap().1.get("kind"), None);
    answer(
        &mut runtime,
        "projects.searchEntries",
        json!({"entries": [{"path": "deep/down/horn.txt", "kind": "file"}], "truncated": true}),
    );
    assert!(shows(&runtime, "horn.txt"), "{:?}", labels(&runtime));
    assert!(shows(&runtime, "deep/down"));
    assert!(shows(
        &runtime,
        "More matches available. Refine your search."
    ));
    assert!(runtime.find("Cargo.toml").is_none());
    press(&mut runtime, Key::Enter);
    assert_eq!(open_file(&runtime).as_deref(), Some("deep/down/horn.txt"));
}

fn enter_slowly(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        press(runtime, Key::Text(letter.to_string()));
    }
}

#[test]
fn command_p_finds_a_file_by_its_name_and_return_opens_it() {
    let mut runtime = timed("project-files");
    command(&mut runtime, 'p', false);
    assert!(runtime.find("file-picker").is_some());
    // The files there are, before anything is typed.
    let search = asked(&runtime, "projects.searchEntries");
    assert_eq!(search.last().unwrap().1["query"], "");
    assert_eq!(search.last().unwrap().1["kind"], "file");
    assert!(shows(&runtime, "Indexing workspace files…"));
    enter_slowly(&mut runtime, "horn");
    wait(&mut runtime);
    let search = asked(&runtime, "projects.searchEntries");
    assert_eq!(search.last().unwrap().1["query"], "horn");
    answer(
        &mut runtime,
        "projects.searchEntries",
        json!({"entries": [
            {"path": "src/signal/horn.rs", "kind": "file"},
            {"path": "tests/the_horn_sounds.rs", "kind": "file"},
        ], "truncated": false}),
    );
    // As the command palette lays it out: under the project's name, with the keys at the foot.
    assert!(runtime.find("picker-group").is_some());
    assert!(shows(&runtime, "Navigate"));
    assert!(shows(&runtime, "Open file"));
    press(&mut runtime, Key::Down);
    press(&mut runtime, Key::Enter);
    assert!(runtime.find("file-picker").is_none());
    assert_eq!(
        open_file(&runtime).as_deref(),
        Some("tests/the_horn_sounds.rs")
    );
    // The same keys close it.
    command(&mut runtime, 'p', false);
    command(&mut runtime, 'p', false);
    assert!(runtime.find("file-picker").is_none());
}

#[test]
fn command_shift_f_searches_the_contents_and_opens_at_the_line() {
    let mut runtime = timed("project-files");
    command(&mut runtime, 'f', true);
    assert!(shows(&runtime, "Type to search across your project."));
    enter_slowly(&mut runtime, "lamp ");
    assert!(shows(&runtime, "Searching…"));
    wait(&mut runtime);
    let search = asked(&runtime, "projects.searchContents");
    assert_eq!(
        search.last().unwrap().1,
        json!({"cwd": "/work/lighthouse", "query": "lamp ", "limit": 500,
            "caseSensitive": false, "wholeWord": false, "useRegex": false})
    );
    let found = json!({"truncated": false, "matches": [
        {"path": "src/lamp.rs", "lineNumber": 7, "lineContent": "let lamp = Lamp;",
         "matchRanges": [{"start": 4, "end": 9}]},
    ]});
    answer(&mut runtime, "projects.searchContents", found.clone());
    assert!(
        shows(&runtime, "1 result in 1 file"),
        "{:?}",
        labels(&runtime)
    );
    // A switch asks again, and what was found goes until the answer.
    click(&mut runtime, "switch-regex");
    assert!(!shows(&runtime, "1 result in 1 file"));
    wait(&mut runtime);
    let search = asked(&runtime, "projects.searchContents");
    assert_eq!(search.last().unwrap().1["useRegex"], true);
    let mut bad = found.clone();
    bad["regexFallbackError"] = json!("missing )");
    answer(&mut runtime, "projects.searchContents", bad);
    assert!(shows(&runtime, "Invalid regular expression"));
    press(&mut runtime, Key::Enter);
    assert!(runtime.find("content-search").is_none());
    assert_eq!(open_file(&runtime).as_deref(), Some("src/lamp.rs"));
    assert_eq!(main_of(&runtime).opened_line("src/lamp.rs"), Some(7));
}

/// What the search in all files finds, a line of each of these numbers.
fn found_at(runtime: &mut Runtime<App>, numbers: &[u32]) {
    let line = |number: &u32| {
        json!({"path": "src/lamp.rs", "lineNumber": number, "lineContent": "let lamp = Lamp;",
            "matchRanges": [{"start": 4, "end": 8}]})
    };
    let lines: Vec<_> = numbers.iter().map(line).collect();
    answer(
        runtime,
        "projects.searchContents",
        json!({"truncated": false, "matches": lines}),
    );
}

/// The row with the mark is the one the pointer moved to, and not one that came up under it.
#[test]
fn a_list_that_comes_up_under_a_resting_pointer_leaves_the_mark_of_the_search() {
    let mut runtime = timed("project-files");
    command(&mut runtime, 'f', true);
    let (x, y) = runtime.find("results").expect("the list");
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    enter_slowly(&mut runtime, "lamp");
    wait(&mut runtime);
    let numbers: Vec<u32> = (1..40).collect();
    found_at(&mut runtime, &numbers);
    let marked = |runtime: &Runtime<App>| {
        let search = main_of(runtime).content_search();
        search.expect("the search").selected
    };
    assert_eq!(marked(&runtime), 0);
    let under = { runtime.elements().into_iter() }
        .filter_map(|one| Some((one.key?.strip_prefix("hit-")?.parse().ok()?, one.rect)))
        .find(|(_, [_, top, _, high]): &(usize, [f32; 4])| (*top..top + high).contains(&y));
    let (under, _) = under.expect("a row under the pointer");
    assert_ne!(
        under, 0,
        "the first row is there, which has the mark anyway"
    );
    runtime.pointer_move(x + 2.0, y);
    settle(&mut runtime);
    assert_eq!(marked(&runtime), under);
}

/// The column is as wide as in the web app, and wider for a number that has no room in it.
#[test]
fn the_number_of_a_line_has_room_however_long_it_is() {
    for (last, wide) in [(9, 40.0), (12_345, 40.0), (123_456, 0.0), (12_345_678, 0.0)] {
        let mut runtime = timed("project-files");
        command(&mut runtime, 'f', true);
        enter_slowly(&mut runtime, "lamp");
        wait(&mut runtime);
        found_at(&mut runtime, &[7, last]);
        let all = runtime.elements();
        let written = |words: &str| {
            let one = all.iter().find(|one| one.text.as_deref() == Some(words));
            one.unwrap_or_else(|| panic!("no {words}"))
        };
        let (short, long) = (written("7").rect, written(&last.to_string()));
        let row = all.iter().find(|one| one.key.as_deref() == Some("hit-1"));
        let left = row.expect("its row").rect[0];
        let needs = long.text_size.expect("its size")[0];
        assert!(
            long.rect[2] >= needs - 0.5,
            "{last}: {:?} {needs}",
            long.rect
        );
        assert!(long.rect[0] >= left, "{last}: {:?} {left}", long.rect);
        let end = |rect: [f32; 4]| rect[0] + rect[2];
        assert!(
            (end(short) - end(long.rect)).abs() < 0.6,
            "{last}: one column"
        );
        let column = end(long.rect) - left;
        assert!(
            wide == 0.0 || (column - wide - 8.0).abs() < 0.6,
            "{last}: {column}"
        );
    }
}

/// "Aa", "ab|" and ".*" do not say by themselves what they do.
#[test]
fn the_switches_of_the_content_search_are_named_under_the_pointer() {
    let mut runtime = timed("project-files");
    command(&mut runtime, 'f', true);
    for (key, name) in [
        ("switch-case", "Match case"),
        ("switch-word", "Match whole word"),
        ("switch-regex", "Use regular expression"),
    ] {
        let (x, y) = runtime.find(key).expect(key);
        runtime.pointer_move(x, y);
        runtime.frame(FRAME);
        runtime.frame(FRAME);
        runtime.frame(f64::from(TIP_WAIT) + 0.05);
        let said = runtime.help_tooltip().map(|(text, _)| text);
        assert_eq!(said, Some(name), "{key}");
    }
}

/// The lines of the open file, once they are there.
fn lines_of(runtime: &Runtime<App>, path: &str) -> Option<Vec<String>> {
    match runtime.state.main()?.opened_file(path)? {
        Opened::Ready { lines, .. } => Some(lines.to_vec()),
        _ => None,
    }
}

#[test]
fn a_file_no_message_names_is_found_by_name_and_by_content_on_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    std::fs::create_dir_all(folder.join("src/deep")).expect("folders");
    std::fs::write(folder.join("README.md"), "A lighthouse.\n").expect("a file");
    std::fs::write(
        folder.join("src/deep/quiet_corner.rs"),
        "// Nothing here.\n// Nor here.\nconst PAINTER: &str = \"ochre\";\n",
    )
    .expect("a file");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    // The tree: the folders of the project, read as they are opened.
    runtime.update(|app, _| app.main_mut().expect("the main screen").open_files());
    until(&mut runtime, "the listing", |runtime| {
        runtime.find("README.md").is_some()
    });
    // The only folder in `src` opens with it.
    runtime.click("src");
    until(&mut runtime, "the folder's file", |runtime| {
        runtime.find("src/deep/quiet_corner.rs").is_some()
    });

    // By name.
    command(&mut runtime, 'p', false);
    enter_slowly(&mut runtime, "quiet");
    until(&mut runtime, "the file by its name", |runtime| {
        let picker = runtime.state.main().and_then(|main| main.picker());
        picker.is_some_and(|one| !one.pending && one.found.len() == 1)
    });
    press(&mut runtime, Key::Enter);
    until(&mut runtime, "its lines", |runtime| {
        lines_of(runtime, "src/deep/quiet_corner.rs").is_some()
    });

    // By content.
    command(&mut runtime, 'f', true);
    enter_slowly(&mut runtime, "ochre");
    until(&mut runtime, "the line by its content", |runtime| {
        let search = runtime.state.main().and_then(|main| main.content_search());
        search.is_some_and(|one| !one.pending && one.results.lines.len() == 1)
    });
    press(&mut runtime, Key::Enter);
    until(&mut runtime, "the file at its line", |runtime| {
        lines_of(runtime, "src/deep/quiet_corner.rs").is_some()
    });
    assert_eq!(
        main_of(&runtime).opened_line("src/deep/quiet_corner.rs"),
        Some(3)
    );
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_mention_added_to_the_message_leaves_its_quotes_as_they_are() {
    let mut runtime = timed("quoted");
    let before = main_of(&runtime).draft_words();
    assert_eq!(main_of(&runtime).draft.pills().count(), 1);
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .add_to_message("src/lamp.rs");
    });
    settle(&mut runtime);
    let main = main_of(&runtime);
    let words = main.draft_words();
    assert!(words.starts_with(before.trim_end()), "{words}");
    assert!(words.ends_with("lamp.rs](src/lamp.rs) "), "{words}");
    // The quote's chip and the file's own.
    assert_eq!(main.draft.pills().count(), 2);
}

#[test]
fn expanding_all_ends_at_a_link_to_a_folder_above() {
    let mut runtime = timed("project-files");
    click(&mut runtime, "files-all");
    let mut answered = Vec::new();
    let mut deepest = 0;
    // Every folder holds `up`, which leads to the folder above it, without end.
    while let Some((number, payload)) = { asked(&runtime, "projects.listEntries").into_iter() }
        .find(|(number, _)| !answered.contains(number))
    {
        answered.push(number);
        assert!(answered.len() < 500, "still asking at {payload}");
        let folder = payload["directoryPath"].as_str().unwrap().to_owned();
        let below = if folder.is_empty() {
            "up".to_owned()
        } else {
            format!("{folder}/up")
        };
        deepest = deepest.max(below.matches('/').count());
        let value = json!({"entries": [{"path": below, "kind": "directory"}], "truncated": false});
        runtime.update(move |app, _| {
            app.main_mut()
                .expect("the main screen")
                .heard(Event::Answered {
                    number,
                    answer: Ok(value),
                });
        });
        settle(&mut runtime);
    }
    assert_eq!(deepest, 64);
    assert!(shows(&runtime, "Collapse all folders"));
}

#[test]
fn a_row_of_the_tree_dragged_to_the_field_is_mentioned_there() {
    let mut runtime = timed("project-files");
    let drag = |runtime: &mut Runtime<App>, from: &str| {
        let (x, y) = runtime.find(from).unwrap_or_else(|| panic!("no {from}"));
        let (to_x, to_y) = runtime.find("message").expect("the message field");
        runtime.pointer_down(x, y);
        runtime.pointer_move(x + 20.0, y);
        runtime.pointer_move(to_x, to_y);
        settle(runtime);
        // The field shows that it takes it.
        assert!(runtime.find("takes-path").is_some());
        // What is carried is the card, not a copy of the row: that would be as wide as the row.
        let card = runtime.app_drag_preview_rect().expect("the carried card");
        let row = runtime.active_app_drag().expect("a drag").source_size();
        assert!(card[2] < row[0], "{card:?} in {row:?}");
        runtime.pointer_up(to_x, to_y);
        settle(runtime);
    };
    drag(&mut runtime, "README.md");
    drag(&mut runtime, "src");
    let words = main_of(&runtime).draft_words();
    assert!(
        words.ends_with("[README.md](README.md) [src](./src) "),
        "{words}"
    );
    assert!(runtime.find("takes-path").is_none());
}

/// The scene "files" with `src/lamp.rs` open and read.
fn reading() -> Runtime<App> {
    reading_of(true)
}

/// The same; a file that may be written is in the editor.
fn reading_of(read_only: bool) -> Runtime<App> {
    let contents = "fn lamp() {\n    let Lamp = lamps;\n}\n";
    reading_text("src/lamp.rs", contents, read_only)
}

fn reading_text(path: &str, contents: &str, read_only: bool) -> Runtime<App> {
    let mut runtime = timed("project-files");
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .open_project_file(path, None, true);
    });
    settle(&mut runtime);
    answer(
        &mut runtime,
        "projects.readFile",
        json!({
            "contents": contents,
            "truncated": false,
            "readOnly": read_only,
        }),
    );
    runtime
}

#[test]
fn the_find_field_counts_steps_and_takes_its_switches() {
    let mut runtime = reading();
    assert!(runtime.find("file-find").is_none());
    command(&mut runtime, 'f', false);
    assert!(runtime.find("file-find").is_some());
    enter_slowly(&mut runtime, "lamp");
    assert!(shows(&runtime, "1 of 3"), "{:?}", labels(&runtime));
    press(&mut runtime, Key::Enter);
    assert!(shows(&runtime, "2 of 3"));
    press(&mut runtime, Key::Enter);
    press(&mut runtime, Key::Enter);
    assert!(shows(&runtime, "1 of 3"));
    click(&mut runtime, "find-previous");
    assert!(shows(&runtime, "3 of 3"));
    // Onward from the lit match's line.
    click(&mut runtime, "find-word");
    assert!(shows(&runtime, "2 of 2"), "{:?}", labels(&runtime));
    click(&mut runtime, "find-case");
    assert!(shows(&runtime, "1 of 1"), "{:?}", labels(&runtime));
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("file-find").is_none());
}

#[test]
fn a_file_in_the_editor_is_looked_through_as_it_is_typed_and_its_lines_wrap() {
    let mut runtime = reading_of(false);
    assert!(runtime.find("editor").is_some());
    let selected = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        let edit = &main.editing("src/lamp.rs").expect("the editor").edit;
        (edit.anchor, edit.focus)
    };
    command(&mut runtime, 'f', false);
    assert!(runtime.find("file-find").is_some());
    enter_slowly(&mut runtime, "lamp");
    assert!(shows(&runtime, "1 of 3"), "{:?}", labels(&runtime));
    assert_eq!(selected(&runtime), (3, 7));
    press(&mut runtime, Key::Enter);
    assert_eq!(selected(&runtime), (20, 24));

    // What is typed is looked through too, though it is not written yet.
    runtime.update(|app, tx| {
        let now = app.time();
        let main = app.main_mut().expect("the main screen");
        let edit = main.file_editor_mut("src/lamp.rs").expect("the editor");
        edit.text.push_str("// lamp");
        main.file_typed("src/lamp.rs", now, tx);
    });
    settle(&mut runtime);
    assert!(shows(&runtime, "2 of 4"), "{:?}", labels(&runtime));

    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    click(&mut runtime, "file-copy");
    let copied = board.text().expect("a copy").to_string();
    assert!(copied.ends_with("// lamp"));
    click(&mut runtime, "file-wrap");
    assert!(shows(&runtime, "Enable word wrap"));
}

/// ⌘S in the editor is the file's: the message stays in its field (finding 290).
#[test]
fn a_file_is_saved_by_its_key_and_the_message_is_not_put_aside() {
    let mut runtime = reading_of(false);
    // The file stands in a pane beside the thread's, and has the keyboard while it is edited.
    let draft = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        let words = { main.panes().into_iter() }
            .filter_map(|pane| main.with_pane(pane, |main| main.draft_words()));
        words.collect::<String>()
    };
    // A write looks at the file first.
    let looks = |runtime: &Runtime<App>| calls(runtime, "projects.readFile").len();
    click(&mut runtime, "message");
    enter_slowly(&mut runtime, "light it");
    assert_eq!(draft(&runtime), "light it");
    click(&mut runtime, "editor");
    enter_slowly(&mut runtime, "X");
    let main = runtime.state.main().expect("the main screen");
    let edit = &main.editing("src/lamp.rs").expect("the editor").edit;
    assert!(edit.text.contains('X'), "{}", edit.text);
    assert_eq!(draft(&runtime), "light it");
    let before = looks(&runtime);
    command(&mut runtime, 's', false);
    assert_eq!(draft(&runtime), "light it");
    assert!(runtime.find("stash-badge").is_none());
    assert_eq!(looks(&runtime), before + 1);
    // In the message field the key puts the message aside, as before.
    click(&mut runtime, "message");
    command(&mut runtime, 's', false);
    assert_eq!(draft(&runtime), "");
    assert!(runtime.find("stash-badge").is_some());
}

#[test]
fn holding_command_q_asks_about_a_file_that_is_not_written() {
    let mut runtime = reading_of(false);
    runtime.update(|app, tx| {
        let now = app.time();
        let main = app.main_mut().expect("the main screen");
        let edit = main.file_editor_mut("src/lamp.rs").expect("the editor");
        edit.text.push_str("typed");
        main.file_typed("src/lamp.rs", now, tx);
    });
    runtime.quit_key(QuitKeyEvent::Pressed);
    wait(&mut runtime);
    wait(&mut runtime);
    runtime.quit_key(QuitKeyEvent::Released);
    settle(&mut runtime);
    assert_eq!(runtime.take_shell_request(), None);
    // No server answers the write, so in the end the person is asked.
    for _ in 0..8 {
        wait(&mut runtime);
    }
    assert_eq!(runtime.take_shell_request(), None);
    assert!(runtime.find("quit-question").is_some());
}

#[test]
fn a_files_lines_wrap_until_asked_not_to_and_the_whole_file_is_copied() {
    let mut runtime = reading();
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    assert!(runtime.find("file-sideways").is_none());
    click(&mut runtime, "file-wrap");
    assert!(shows(&runtime, "Enable word wrap"));
    assert!(runtime.find("file-sideways").is_some());
    click(&mut runtime, "file-copy");
    assert_eq!(
        board.text().as_deref().map(String::as_str),
        Some("fn lamp() {\n    let Lamp = lamps;\n}\n")
    );
    assert!(shows(&runtime, "Copied"));
    wait(&mut runtime);
    wait(&mut runtime);
    wait(&mut runtime);
    wait(&mut runtime);
    assert!(shows(&runtime, "Copy contents"));
}

/// The middle of the line number of line `number`, counted from 1, of the editor.
fn number_of(runtime: &Runtime<App>, number: u8) -> (f32, f32) {
    // In parts, where comments stand between the lines.
    let is_numbers = |key: &str| key == "gutter-numbers" || key.starts_with("part-");
    for one in runtime.elements() {
        let numbers = one
            .text
            .as_deref()
            .filter(|_| one.key.as_deref().is_some_and(is_numbers));
        let Some(numbers) = numbers else { continue };
        let rows: Vec<&str> = numbers.lines().collect();
        let Some(at) = rows.iter().position(|row| row.trim() == number.to_string()) else {
            continue;
        };
        let [x, y, width, height] = one.rect;
        let small = |count: usize| f32::from(u8::try_from(count).expect("a short file"));
        let line = height / small(rows.len());
        return (x + width / 2.0, y + line * (small(at) + 0.5));
    }
    panic!("no line {number}");
}

fn shift_press_number(runtime: &mut Runtime<App>, number: u8) {
    runtime.physical_input(PhysicalInput::Modifiers(Mods::SHIFT));
    drag_numbers(runtime, number, number);
    runtime.physical_input(PhysicalInput::Modifiers(Mods::NONE));
    settle(runtime);
}

/// A press on one line number and a release on another, or on the same.
fn drag_numbers(runtime: &mut Runtime<App>, from: u8, to: u8) {
    let (start, end) = (number_of(runtime, from), number_of(runtime, to));
    runtime.pointer_move(start.0, start.1);
    settle(runtime);
    runtime.pointer_down(start.0, start.1);
    settle(runtime);
    runtime.pointer_move(end.0, end.1);
    settle(runtime);
    runtime.pointer_up(end.0, end.1);
    settle(runtime);
}

#[test]
fn a_comment_on_a_files_lines_goes_into_the_message_and_stays_with_its_lines() {
    let mut runtime = reading_of(false);
    drag_numbers(&mut runtime, 2, 3);
    assert!(shows(&runtime, "L2 to L3"), "{:?}", labels(&runtime));
    // The box is under the last of the lines, and what follows is under the box.
    let (_, card) = runtime.find("diff-comment-new").expect("the box");
    let (above, below) = (number_of(&runtime, 3).1, number_of(&runtime, 4).1);
    assert!(above < card && card < below, "{above} {card} {below}");
    assert!(below - above > 100.0, "{above} {below}");
    enter_slowly(&mut runtime, "Why twice?");
    // Shift and a press on another number: the same comment reaches to it.
    shift_press_number(&mut runtime, 1);
    assert!(shows(&runtime, "L1 to L3"), "{:?}", labels(&runtime));
    assert!(shows(&runtime, "Why twice?"));
    click(&mut runtime, "comment-cancel");
    drag_numbers(&mut runtime, 2, 3);
    enter_slowly(&mut runtime, "Why twice?");
    click(&mut runtime, "comment-done");
    let draft = |runtime: &Runtime<App>| beside::talk(runtime, Main::draft_words);
    assert!(draft(&runtime).contains("[lamp.rs L2 to L3](t3-context://v1/review-comment/"));
    assert!(shows(&runtime, "Why twice?"));
    let kept = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        let record = main.file_comments("src/lamp.rs")[0].clone();
        (record.range_label, record.diff, record.section_title)
    };
    let before = kept(&runtime);
    assert_eq!(before.2, "File comment");

    // A line typed above: the comment stays with what it quotes.
    runtime.update(|app, tx| {
        let now = app.time();
        let main = app.main_mut().expect("the main screen");
        let edit = main.file_editor_mut("src/lamp.rs").expect("the editor");
        edit.text.insert_str(0, "// one more\n");
        main.file_typed("src/lamp.rs", now, tx);
    });
    settle(&mut runtime);
    let after = kept(&runtime);
    assert_eq!(after.0, "L3 to L4");
    assert_eq!(after.1, before.1);

    let delete = format!(
        "comment-delete:{}",
        main_of(&runtime).file_comments("src/lamp.rs")[0].context_id
    );
    click(&mut runtime, &delete);
    assert!(!draft(&runtime).contains("t3-context"));
    assert!(!shows(&runtime, "Why twice?"));
    let apart = number_of(&runtime, 4).1 - number_of(&runtime, 3).1;
    assert!(apart < 40.0, "{apart}");

    // One line, quoted with nothing said: a chip and no card.
    drag_numbers(&mut runtime, 1, 1);
    click(&mut runtime, "comment-quote");
    assert!(draft(&runtime).contains("[lamp.rs L1]"));
    assert!(runtime.find("diff-comment-new").is_none());
    let main = main_of(&runtime);
    assert!(main.file_comments("src/lamp.rs").is_empty());
}

#[test]
fn a_plus_beside_the_line_under_the_pointer_begins_a_comment() {
    let mut runtime = reading_of(false);
    assert!(runtime.find("comment-line").is_none());
    let (x, y) = number_of(&runtime, 2);
    // Far to the right of the words, too.
    runtime.pointer_move(x + 150.0, y);
    settle(&mut runtime);
    let (_, plus) = runtime.find("comment-line").expect("a plus");
    assert!((plus - y).abs() < 4.0, "{plus} {y}");
    click(&mut runtime, "comment-line");
    assert!(shows(&runtime, "L2"), "{:?}", labels(&runtime));
    assert!(runtime.find("comment-line").is_none());
    enter_slowly(&mut runtime, "Why\there?");
    // What is typed is the comment's, not the file's.
    let main = main_of(&runtime);
    let file = &main.editing("src/lamp.rs").expect("the editor").edit;
    assert_eq!(&*file.text, "fn lamp() {\n    let Lamp = lamps;\n}\n");
    click(&mut runtime, "comment-done");
    // The line below it, past the comment.
    let (x, y) = number_of(&runtime, 3);
    runtime.pointer_move(x + 150.0, y);
    settle(&mut runtime);
    let (_, plus) = runtime.find("comment-line").expect("a plus");
    assert!((plus - y).abs() < 4.0, "{plus} {y}");
}

#[test]
fn a_file_follows_the_setting_word_wrap() {
    let mut runtime = reading_of(false);
    assert!(shows(&runtime, "Disable word wrap"));
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .apply_word_wrap(false);
    });
    settle(&mut runtime);
    assert!(shows(&runtime, "Enable word wrap"));
}

/// In a side pane as it opens the tree stands beside the file, and its edge moves by the keys.
#[test]
fn the_tree_stands_beside_the_file_and_is_made_wider() {
    let mut runtime = reading();
    let rect = |runtime: &Runtime<App>, key: &str| {
        let mut all = runtime.elements().into_iter();
        let found = all.find(|one| one.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let [file, tree] = ["file-preview", "file-explorer-pane"].map(|key| rect(&runtime, key));
    assert!(
        file[2] >= 250.0 && file[0] + file[2] <= tree[0] + 1.0,
        "{file:?} {tree:?}"
    );
    assert!((file[1] - tree[1]).abs() < 1.0, "{file:?} {tree:?}");
    runtime.update(|_, tx| tx.focus("file-explorer-edge", true));
    settle(&mut runtime);
    press(&mut runtime, Key::Home);
    assert!((rect(&runtime, "file-explorer-pane")[2] - 160.0).abs() < 1.0);
    press(&mut runtime, Key::Left);
    assert!((rect(&runtime, "file-explorer-pane")[2] - 176.0).abs() < 1.0);
}

/// Where the element with this key is drawn, if it is there and stays.
fn place_of(runtime: &Runtime<App>, key: &str) -> Option<[f32; 4]> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| !one.exiting && one.key.as_deref() == Some(key))
        .map(|one| one.rect)
}

/// The edge between the conversation and the file is dragged to the right, `steps` of 10 points, and
/// to the left where that is less than none. `look` sees each.
pub(crate) fn narrow_by(
    runtime: &mut Runtime<App>,
    steps: i16,
    mut look: impl FnMut(&Runtime<App>),
) {
    let edge = main_of(runtime).pane_columns()[0].id.clone();
    let face = format!("edge:{edge}/face");
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.path.ends_with(&face));
    let [x, y, w, h] = found.expect("an edge").rect;
    let (mut x, y) = (x + w / 2.0, y + h / 2.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    for _ in 0..steps.abs() {
        x += 10.0 * f32::from(steps.signum());
        runtime.pointer_move(x, y);
        settle(runtime);
        look(runtime);
    }
    runtime.pointer_up(x, y);
    settle(runtime);
}

/// The same until there is no room for the tree beside the file any more: after how many steps.
pub(crate) fn narrow_to_one(runtime: &mut Runtime<App>) -> i16 {
    let beside = |runtime: &Runtime<App>| place_of(runtime, "file-explorer-pane").is_some();
    assert!(beside(runtime), "both have room at first");
    for steps in 1..=60 {
        narrow_by(runtime, 1, |_| ());
        if !beside(runtime) {
            return steps;
        }
    }
    panic!("the tree stays beside the file");
}

/// The panel is dragged over the width from which both have room: the file never gets less than
/// its least, and the button of the tree stays where it is.
#[test]
fn the_tree_gives_way_to_the_file_in_a_narrow_panel_and_comes_back() {
    let mut runtime = reading();
    let button = |runtime: &Runtime<App>| place_of(runtime, "file-explorer").expect("the button");
    let start = button(&runtime);
    let both = place_of(&runtime, "file-explorer-pane").expect("the tree beside");
    let mut beside = Vec::new();
    let mut look = |runtime: &Runtime<App>| {
        let file = place_of(runtime, "file-preview").expect("the file");
        assert!(file[2] >= 255.0, "{file:?}");
        let tree = place_of(runtime, "file-explorer-pane");
        assert!(tree.is_none_or(|tree| tree[2] >= 159.0), "{tree:?}");
        let now = button(runtime);
        assert!((now[0] - start[0]).abs() < 1.0, "{now:?} {start:?}");
        beside.push(tree.is_some());
    };
    narrow_by(&mut runtime, 11, &mut look);
    narrow_by(&mut runtime, -11, &mut look);
    let turns = beside.windows(2).filter(|two| two[0] != two[1]).count();
    assert_eq!((beside[0], turns), (true, 2), "{beside:?}");
    let now = place_of(&runtime, "file-explorer-pane").expect("the tree beside");
    assert!((now[2] - both[2]).abs() < 1.0, "{now:?} {both:?}");
}

/// One button shows the tree and the file again, by the mouse and by the keyboard, and what was
/// chosen for a wide panel is not touched by it.
#[test]
fn in_a_narrow_panel_the_tree_opens_instead_of_the_file() {
    let mut runtime = reading();
    let is_tree = |runtime: &Runtime<App>| {
        // The file stays there without room while the tree is in its place.
        let [tree, file] = ["files-head", "file-preview"]
            .map(|key| place_of(runtime, key).is_some_and(|[_, _, wide, _]| wide > 0.0));
        assert_ne!(tree, file, "one of them");
        tree
    };
    // Hidden while there is room for it.
    click(&mut runtime, "file-explorer");
    assert!(!is_tree(&runtime));
    narrow_by(&mut runtime, 11, |_| ());
    assert!(!is_tree(&runtime));
    assert!(shows(&runtime, "Show file explorer"));

    let before = place_of(&runtime, "file-explorer");
    click(&mut runtime, "file-explorer");
    assert!(is_tree(&runtime));
    assert!(shows(&runtime, "Hide file explorer"));
    assert_eq!(place_of(&runtime, "file-explorer"), before);
    click(&mut runtime, "file-explorer");
    assert!(!is_tree(&runtime));

    runtime.update(|_, tx| tx.focus("file-explorer", true));
    settle(&mut runtime);
    press(&mut runtime, Key::Enter);
    assert!(is_tree(&runtime));
    press(&mut runtime, Key::Enter);
    assert!(!is_tree(&runtime), "the button keeps the keyboard");

    // The row of the file leads back to it too.
    press(&mut runtime, Key::Enter);
    assert!(is_tree(&runtime));
    click(&mut runtime, "src/lamp.rs");
    assert!(!is_tree(&runtime));
    assert_eq!(open_file(&runtime).as_deref(), Some("src/lamp.rs"));

    // It is still hidden where there is room, and shown there again it stays so.
    click(&mut runtime, "file-explorer");
    assert!(is_tree(&runtime));
    narrow_by(&mut runtime, -11, |_| ());
    assert!(!is_tree(&runtime));
    click(&mut runtime, "file-explorer");
    assert!(place_of(&runtime, "file-explorer-pane").is_some());
    narrow_by(&mut runtime, 11, |_| ());
    assert!(!is_tree(&runtime));
    narrow_by(&mut runtime, -11, |_| ());
    assert!(place_of(&runtime, "file-explorer-pane").is_some());
}

/// Something in 200 lines, for each of which `line` is asked.
/// A web page that the system's engine runs, behind the tree: by the button, and because the panel was
/// made narrow.
#[test]
fn a_web_page_is_quiet_while_the_tree_is_in_its_place() {
    let mut runtime = timed("file-page");
    let engine = Scripted::default();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_web_engine(Some(Rc::new(engine.clone())), None);
        main.draw_file_page_again();
    });
    settle(&mut runtime);
    let address = json!({"relativeUrl": "/api/assets/made-up/index.html"});
    answer(&mut runtime, "assets.createUrl", address);
    let all = actions(&runtime);
    let number = { all.iter().rev() }
        .find_map(|action| match action {
            Action::Fetch {
                number,
                source: Source::Shown { .. },
                ..
            } => Some(*number),
            _ => None,
        })
        .expect("the page is got for the engine");
    let bytes = json!({"address": "http://127.0.0.1:1/a/index.html", "size": 1}).to_string();
    let file = Ok(File {
        bytes: bytes.into_bytes().into(),
        decoded: None,
    });
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Fetched { number, file });
    });
    settle(&mut runtime);
    let page = engine.0.borrow().last().cloned().expect("it runs");
    let quiet = || page.is_quiet.get();

    let steps = narrow_to_one(&mut runtime);
    assert!(!quiet(), "the page is what is shown");
    click(&mut runtime, "file-explorer");
    assert!(quiet());
    click(&mut runtime, "file-explorer");
    assert!(!quiet());
    click(&mut runtime, "file-explorer");
    assert!(quiet());
    narrow_by(&mut runtime, -steps, |_| ());
    assert!(!quiet(), "the tree is beside it");
    narrow_by(&mut runtime, steps, |_| ());
    assert!(quiet(), "without a press");
    click(&mut runtime, "file-explorer");
    assert!(!quiet());
    assert_eq!(engine.0.borrow().len(), 1, "the same page all the time");
}

fn long(line: impl Fn(u8) -> String) -> String {
    (1..=200).map(line).collect()
}

/// How high the twentieth line of [`long`] stands; in the editor all of them are one text.
fn twentieth(runtime: &Runtime<App>) -> f32 {
    let mut all = runtime.elements().into_iter();
    let found = all.find(|one| {
        let text = one.text.as_deref().unwrap_or_default();
        !one.exiting && one.rect[2] > 0.0 && text.contains("lamp_20")
    });
    found.expect("the line").rect[1]
}

fn scroll_file(runtime: &mut Runtime<App>) {
    let top = twentieth(runtime);
    let [x, y, wide, high] = place_of(runtime, "file-preview").expect("the file");
    runtime.wheel(x + wide / 2.0, y + high / 2.0, -200.0);
    settle(runtime);
    let now = twentieth(runtime);
    assert!(top - now > 100.0, "{top} {now}");
}

/// The tree in the place of a file takes nothing from it: the same lines are seen afterwards, and of
/// its path the end, which has less room again.
#[test]
fn a_file_is_where_it_was_after_the_tree_in_its_place() {
    let code = || long(|number| format!("fn lamp_{number}() {{}}\n"));
    let words = long(|number| format!("lamp_{number}\n\n"));
    let table = long(|number| format!("lamp_{number},{number}\n"));
    let name = "the_lamp_at_the_end_of_the_long_quay_of_the_harbour";
    let all = [
        ("rs", code(), true),
        ("rs", code(), false),
        ("md", words.clone(), true),
        ("md", words, false),
        ("csv", format!("name,number\n{table}"), true),
    ];
    let ends = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let end = all.find(|one| {
            let key = one.key.as_deref().unwrap_or_default();
            key.starts_with("file-steps-end:")
        });
        let [x, _, wide, _] = end.expect("the end of the path").rect;
        let [left, _, room, _] = place_of(runtime, "file-steps").expect("the path");
        assert!(
            x >= left && x + wide <= left + room + 0.5,
            "{x} {left} {room}"
        );
    };
    for (kind, contents, read_only) in all {
        let path = format!("src/{name}.{kind}");
        let mut runtime = reading_text(&path, &contents, read_only);
        if kind != "rs" {
            runtime.update(|app, _| {
                let main = app.main_mut().expect("the main screen");
                main.set_rendered(&path, true);
            });
            settle(&mut runtime);
        }
        narrow_by(&mut runtime, 11, |_| ());
        ends(&runtime);
        scroll_file(&mut runtime);
        let before = twentieth(&runtime);
        runtime.update(|_, tx| tx.focus("file-explorer", true));
        settle(&mut runtime);
        for _ in 0..2 {
            press(&mut runtime, Key::Enter);
            assert!(place_of(&runtime, "files-head").is_some(), "{kind}");
            press(&mut runtime, Key::Enter);
            assert!(place_of(&runtime, "files-head").is_none(), "{kind}");
            let after = twentieth(&runtime);
            assert!((after - before).abs() < 1.0, "{kind}: {before} {after}");
            ends(&runtime);
        }
    }
}

/// Another file that is chosen in that tree, which is read anew, begins at its top; and so does one
/// whose tab is gone to while the tree is shown, which is here already.
#[test]
fn another_file_from_the_tree_in_its_place_begins_at_its_top() {
    let contents = long(|number| format!("fn lamp_{number}() {{}}\n"));
    let mut runtime = reading_text("src/lamp.rs", &contents, true);
    narrow_by(&mut runtime, 11, |_| ());
    let top = twentieth(&runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_project_file("src/quay.rs", None, false);
    });
    settle(&mut runtime);
    let value = json!({"contents": contents, "truncated": false, "readOnly": true});
    answer(&mut runtime, "projects.readFile", value.clone());
    scroll_file(&mut runtime);
    click(&mut runtime, "file-explorer");
    click(&mut runtime, "src/lamp.rs");
    assert_eq!(open_file(&runtime).as_deref(), Some("src/lamp.rs"));
    answer(&mut runtime, "projects.readFile", value);
    let now = twentieth(&runtime);
    assert!((now - top).abs() < 1.0, "{top} {now}");

    scroll_file(&mut runtime);
    click(&mut runtime, "file-explorer");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File("src/quay.rs".to_owned()));
    });
    settle(&mut runtime);
    assert_eq!(open_file(&runtime).as_deref(), Some("src/quay.rs"));
    let now = twentieth(&runtime);
    assert!((now - top).abs() < 1.0, "{top} {now}");
}

/// "Find" goes to a match that is not in sight, in the editor too.
#[test]
fn a_match_far_down_in_the_editor_is_scrolled_to() {
    let contents = long(|number| format!("fn lamp_{number}() {{}}\n"));
    let mut runtime = reading_text("src/lamp.rs", &contents, false);
    let top = twentieth(&runtime);
    command(&mut runtime, 'f', false);
    enter_slowly(&mut runtime, "lamp_180");
    assert!(shows(&runtime, "1 of 1"), "{:?}", labels(&runtime));
    let now = twentieth(&runtime);
    assert!(top - now > 1000.0, "{top} {now}");
}
