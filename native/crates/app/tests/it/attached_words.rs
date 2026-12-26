//! A picture or a file of the message being written stands in its words as a chip. Row 5 of the
//! behaviours that are checked on every version, as a table: what is attached, in which way, to
//! which words, and what stands in them then. What the server is sent is compared with the web
//! app's own code in the client crate (`attached/words.rs`).

use rune::{ClipboardContent, ClipboardImage, Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native::app::quotes::written;
use talia_native_client::attached;
use talia_native_client::events::{self, Opens};
use talia_native_client::places::files::Upload;
use talia_native_client::send::Outgoing;
use talia_native_client::thread::Kind;
use talia_native_client::timeline::Row;
use talia_native_client::{Action, Refusal};
use talia_native_testing::Home;

use crate::keyboard::letter;
use crate::places::{asked, reply};
use crate::settings_chat::{hold_pictures, wait_for_pictures};
use crate::window::{actions, main_of};
use crate::{enter_text, scene, settle};

fn png() -> Vec<u8> {
    let picture = ClipboardImage::from_rgba(2, 2, &[90; 16]).expect("a picture");
    picture.png().to_vec()
}

/// A file with this name, on the disk of `home`.
fn file(home: &Home, name: &str) -> std::path::PathBuf {
    let path = home.path().join(name);
    let bytes = match name.rsplit('.').next() {
        Some("png") => png(),
        _ => b"some words".to_vec(),
    };
    std::fs::write(&path, bytes).expect("a file");
    path
}

fn key(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

/// The words of the field, each chip as "<name>" of its link.
pub(crate) fn words(runtime: &Runtime<App>) -> String {
    told(&written(&main_of(runtime).draft))
}

/// The links of `words` to attachments as "<name>".
pub(crate) fn told(words: &str) -> String {
    let mut out = String::new();
    let mut rest = words;
    while let Some(at) = rest.find("](t3-context://v1/") {
        let open = rest[..at].rfind('[').expect("a label");
        let end = at + rest[at..].find(')').expect("the link's end");
        out.push_str(rest[..open].trim_end_matches('!'));
        out.push_str(&format!("<{}>", &rest[open + 1..at]));
        rest = &rest[end + 1..];
    }
    out + rest
}

/// The names of the pictures and of the files that go with the message.
fn carried(runtime: &Runtime<App>) -> Vec<String> {
    let main = main_of(runtime);
    let pictures = main.pictures().iter().map(|one| one.name.clone());
    let files = main.files().iter().map(|one| one.name.clone());
    pictures.chain(files).collect()
}

type Way = (&'static str, fn(&mut Runtime<App>, Vec<std::path::PathBuf>));

const WAYS: &[Way] = &[
    ("pasted", |runtime, paths| {
        let board = rune::clipboard::memory();
        board.set_content(ClipboardContent::new("names").with_files(paths));
        runtime.use_clipboard(&board);
        runtime.update(|_, tx| tx.request_paste());
    }),
    ("dropped or picked", |runtime, paths| {
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.attach_files(&paths);
        });
    }),
];

#[test]
fn what_is_attached_stands_in_the_words_at_the_caret() {
    // What is typed, how far the caret goes back in it, what is attached, and the words then.
    let cases: &[(&str, usize, &[&str], &str)] = &[
        // Without words a picture is only shown over the field, as in the web app.
        ("", 0, &["one.png"], ""),
        ("", 0, &["a.txt"], "<a.txt> "),
        ("", 0, &["one.png", "a.txt"], "<a.txt> "),
        ("Look at", 0, &["one.png"], "Look at <one.png> "),
        ("Look at ", 0, &["a.txt"], "Look at <a.txt> "),
        ("Look at it", 3, &["one.png"], "Look at <one.png> it"),
        (
            "Look at it",
            3,
            &["b.png", "a.txt", "c.png"],
            "Look at <b.png> <a.txt> <c.png> it",
        ),
    ];
    for (way, attach) in WAYS {
        for (typed, back, names, expected) in cases {
            let line = format!("{names:?} {way} into {typed:?}, {back} back");
            let home = Home::new();
            let mut runtime = scene("tools");
            runtime.click("message");
            enter_text(&mut runtime, typed);
            for _ in 0..*back {
                key(&mut runtime, Key::Left);
            }
            attach(
                &mut runtime,
                names.iter().map(|name| file(&home, name)).collect(),
            );
            settle(&mut runtime);
            assert_eq!(words(&runtime), *expected, "{line}");
            assert_eq!(carried(&runtime).len(), names.len(), "{line}");
            // The caret stands behind them: one goes on writing.
            enter_text(&mut runtime, "now");
            let last = expected.rfind("> ").map_or(0, |at| at + 2);
            let (before, after) = expected.split_at(last);
            assert_eq!(words(&runtime), format!("{before}now{after}"), "{line}");
        }
    }
}

fn with_both(home: &Home) -> Runtime<App> {
    let mut runtime = scene("tools");
    runtime.click("message");
    enter_text(&mut runtime, "Compare");
    let paths = ["one.png", "a.txt"].map(|name| file(home, name));
    (WAYS[1].1)(&mut runtime, paths.to_vec());
    settle(&mut runtime);
    assert_eq!(words(&runtime), "Compare <one.png> <a.txt> ");
    runtime
}

#[test]
fn a_chip_says_the_name_and_the_size_and_a_file_has_no_row_beside_it() {
    let home = Home::new();
    let runtime = with_both(&home);
    let main = main_of(&runtime);
    let size = png().len();
    assert_eq!(
        &*main.draft.text,
        format!("Compare one.png · {size} B a.txt · 10 B ")
    );
    assert!(runtime.find("picture-0").is_some(), "the picture's tile");
    let tag = main.files()[0].tag;
    assert!(runtime.find(&format!("file-{tag}")).is_none());
}

#[test]
fn backspace_takes_the_chip_and_what_it_stands_for_and_undo_brings_both_back() {
    let home = Home::new();
    let mut runtime = with_both(&home);
    let before = written(&main_of(&runtime).draft);
    key(&mut runtime, Key::Backspace);
    assert_eq!(carried(&runtime), ["one.png", "a.txt"], "only the blank");
    key(&mut runtime, Key::Backspace);
    assert_eq!(words(&runtime), "Compare <one.png> ");
    assert_eq!(carried(&runtime), ["one.png"]);
    key(&mut runtime, Key::Backspace);
    key(&mut runtime, Key::Backspace);
    assert_eq!(words(&runtime), "Compare ");
    assert_eq!(carried(&runtime), Vec::<String>::new());
    for _ in 0..8 {
        letter(&mut runtime, 'z');
        settle(&mut runtime);
        if written(&main_of(&runtime).draft) == before {
            break;
        }
    }
    assert_eq!(written(&main_of(&runtime).draft), before);
    assert_eq!(carried(&runtime), ["one.png", "a.txt"]);
}

/// The caret stays where it is, unlike with Backspace.
#[test]
fn delete_takes_the_chip_behind_the_caret_and_what_it_stands_for() {
    let home = Home::new();
    let mut runtime = with_both(&home);
    // Before the blank, the file, the blank, the picture.
    for _ in 0..4 {
        key(&mut runtime, Key::Left);
    }
    key(&mut runtime, Key::Delete);
    assert_eq!(words(&runtime).matches('<').count(), 1);
    assert_eq!(carried(&runtime), ["a.txt"]);

    let mut runtime = scene("side-pictures");
    let count = |runtime: &Runtime<App>| main_of(runtime).files_for("aside").len();
    runtime.click("side-field-aside");
    (WAYS[0].1)(&mut runtime, vec![file(&home, "a.txt")]);
    settle(&mut runtime);
    assert_eq!(count(&runtime), 1);
    key(&mut runtime, Key::Left);
    key(&mut runtime, Key::Left);
    key(&mut runtime, Key::Delete);
    assert_eq!(count(&runtime), 0);

    // So does what is pasted as text over it.
    (WAYS[0].1)(&mut runtime, vec![file(&home, "b.txt")]);
    settle(&mut runtime);
    assert_eq!(count(&runtime), 1);
    let board = rune::clipboard::memory();
    board.set_content(ClipboardContent::new("words"));
    runtime.use_clipboard(&board);
    let press = |runtime: &mut Runtime<App>, key: char, shift: bool| {
        let mods = Mods {
            cmd: true,
            shift,
            ..Mods::default()
        };
        runtime.key(KeyEvent {
            key: Key::Command(key),
            mods,
        });
        settle(runtime);
    };
    press(&mut runtime, 'a', false);
    press(&mut runtime, 'v', true);
    let side = main_of(&runtime).side_chat("aside").expect("a side chat");
    assert_eq!(side.field.text, "words");
    assert_eq!(count(&runtime), 0);
}

#[test]
fn the_tiles_cross_takes_the_chip_too() {
    let home = Home::new();
    let mut runtime = with_both(&home);
    runtime.click("remove-picture");
    settle(&mut runtime);
    assert_eq!(carried(&runtime), ["a.txt"]);
    assert_eq!(words(&runtime), "Compare <a.txt> ");
    runtime.click("message");
    letter(&mut runtime, 'z');
    settle(&mut runtime);
    assert_eq!(words(&runtime), "Compare <one.png> <a.txt> ");
    assert_eq!(carried(&runtime), ["one.png", "a.txt"]);
}

#[test]
fn what_is_cut_and_pasted_elsewhere_in_the_words_keeps_its_attachments() {
    let home = Home::new();
    let mut runtime = with_both(&home);
    let board = rune::clipboard::memory();
    runtime.use_clipboard(&board);
    letter(&mut runtime, 'a');
    letter(&mut runtime, 'x');
    settle(&mut runtime);
    assert_eq!(words(&runtime), "");
    assert_eq!(carried(&runtime), Vec::<String>::new());
    enter_text(&mut runtime, "Now: ");
    letter(&mut runtime, 'v');
    settle(&mut runtime);
    assert_eq!(words(&runtime), "Now: Compare <one.png> <a.txt> ");
    assert_eq!(carried(&runtime), ["one.png", "a.txt"]);
    // Copied within the message it is the same attachment twice.
    letter(&mut runtime, 'v');
    settle(&mut runtime);
    assert_eq!(carried(&runtime), ["one.png", "a.txt"]);
}

#[test]
fn a_press_on_the_chip_of_a_picture_opens_it() {
    let home = Home::new();
    let mut runtime = with_both(&home);
    let link = {
        let mut chips = main_of(&runtime).draft.pills();
        chips.next().expect("the picture's chip").1.to_owned()
    };
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let thread = main.thread_id().expect("a thread").to_owned();
        assert!(main.open_attached(&thread, &link));
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).viewer().is_some());
}

#[test]
fn a_draft_keeps_its_chips_and_attachments_while_another_thread_is_open() {
    let home = Home::new();
    let mut runtime = with_both(&home);
    let before = written(&main_of(&runtime).draft);
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let mut open = |thread: String| {
        runtime.update(move |app, _| {
            app.main_mut().expect("main").open_thread(&thread);
        });
        settle(&mut runtime);
    };
    open("t3".to_owned());
    open(thread);
    assert_eq!(written(&main_of(&runtime).draft), before);
    assert_eq!(main_of(&runtime).draft.pills().count(), 2);
    // Typing on takes none of them away.
    runtime.click("message");
    enter_text(&mut runtime, "!");
    assert_eq!(carried(&runtime), ["one.png", "a.txt"]);
}

#[test]
fn a_file_that_did_not_arrive_says_so_beside_the_words() {
    let home = Home::new();
    let mut runtime = with_both(&home);
    let tag = main_of(&runtime).files()[0].tag;
    let number = asked(&runtime, "attachments.createUploadUrl")[0].0;
    let refusal = Refusal {
        tag: String::new(),
        text: "No room.".into(),
    };
    reply(&mut runtime, number, Err(refusal));
    assert!(matches!(
        main_of(&runtime).files()[0].upload,
        Upload::Failed(_)
    ));
    assert!(runtime.find(&format!("retry-file-{tag}")).is_some());
    // Taken away there, its chip goes too.
    runtime.click(&format!("remove-file-{tag}"));
    settle(&mut runtime);
    assert_eq!(words(&runtime), "Compare <one.png> ");
    assert_eq!(carried(&runtime), ["one.png"]);
}

fn sent(runtime: &Runtime<App>) -> Option<Outgoing> {
    let mut all = actions(runtime).iter();
    all.find_map(|action| match action {
        Action::Send { message, .. } => Some(message.clone()),
        _ => None,
    })
}

/// The window goes on while pictures are made ready: what is typed meanwhile stands behind the
/// place where they come, and a message that is sent waits and goes with their chips.
#[test]
fn pictures_that_come_later_stand_where_they_were_put() {
    let home = Home::new();
    let mut runtime = scene("tools");
    let gate = hold_pictures(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_picture_waker(Some(std::sync::Arc::new(|| {})));
    runtime.click("message");
    enter_text(&mut runtime, "Compare");
    let paths = ["one.png", "two.png"].map(|name| file(&home, name));
    (WAYS[0].1)(&mut runtime, paths.to_vec());
    settle(&mut runtime);
    enter_text(&mut runtime, " and tell me.");
    runtime.click("send");
    settle(&mut runtime);
    assert!(sent(&runtime).is_none() && main_of(&runtime).sending_is_held());
    drop(gate);
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    wait_for_pictures(&mut runtime, &thread);
    let message = sent(&runtime).expect("it went with them");
    assert_eq!(
        told(&message.text),
        "Compare <one.png> <two.png> and tell me."
    );
    assert_eq!(message.pictures.len(), 2);
    // It stands in the conversation at once, and its chips are of its own pictures.
    let rows = main_of(&runtime).rows.iter().rev();
    let row = rows.filter_map(|entry| match &entry.row {
        Row::Item(item) if item.message.as_deref() == Some(&*message.id) => Some(&item.kind),
        _ => None,
    });
    let Some(Kind::User {
        text,
        context,
        attachments,
        ..
    }) = { row }.next()
    else {
        panic!("it is not in the conversation");
    };
    let attached = attached::attached(attachments);
    let (shown, chips) = events::chips(text, context, &attached);
    assert_eq!(shown, "Compare one.png two.png and tell me.");
    let opens: Vec<&Opens> = chips.iter().map(|chip| &chip.opens).collect();
    let ids: Vec<Opens> = { attached.iter() }
        .map(|one| Opens::Picture(one.id.clone()))
        .collect();
    assert_eq!(opens, ids.iter().collect::<Vec<_>>());
}

#[test]
fn a_side_chats_field_does_the_same() {
    let home = Home::new();
    let mut runtime = scene("side-pictures");
    let count = |runtime: &Runtime<App>| main_of(runtime).pictures_for("aside").len();
    let before = count(&runtime);
    runtime.click("side-field-aside");
    enter_text(&mut runtime, "See");
    (WAYS[0].1)(&mut runtime, vec![file(&home, "one.png")]);
    settle(&mut runtime);
    let field = |runtime: &Runtime<App>| {
        let chat = main_of(runtime).side_chat("aside").expect("the side chat");
        told(&written(&chat.field))
    };
    assert_eq!(field(&runtime), "See <one.png> ");
    assert_eq!(count(&runtime), before + 1);
    key(&mut runtime, Key::Backspace);
    key(&mut runtime, Key::Backspace);
    assert_eq!(field(&runtime), "See ");
    assert_eq!(count(&runtime), before);
}
