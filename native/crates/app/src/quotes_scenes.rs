//! Made-up quotes (`scenes.rs`): an answer to cite from, and a message that quotes it.

use std::sync::Arc;

use talia_native_client::quotes::{self, Quote};
use talia_native_client::thread::{Item, RunStatus};

use crate::app::{App, Main};
use crate::scenes::{answer, show, thread_of, user};

const SAID: &str = "The fog signal waits for two readings below the limit before it starts.\n\n\
                    That is why it comes late on a calm morning:\n\n\
                    - one reading a minute\n- two readings before it starts\n\n\
                    I can make it start with the first reading.";

/// An answer the server has a message for, which is what a quote names.
fn said(id: &str, run: &str, words: &str) -> Arc<Item> {
    let mut item = answer(id, run, words);
    Arc::make_mut(&mut item).message = Some(format!("message-{id}"));
    item
}

/// The quote of `words` of the first answer.
fn quote(words: &str, comment: &str) -> Quote {
    let from = SAID.find(words).unwrap_or_default();
    let utf16 = |end: usize| SAID[..end].encode_utf16().count();
    let selector = quotes::selector(SAID, utf16(from), utf16(from + words.len()));
    Quote {
        environment: "environment".to_owned(),
        thread: "t1".to_owned(),
        message: "message-source".to_owned(),
        selector: selector.unwrap_or_else(|| quotes::Selector {
            text: words.to_owned(),
            start: 0,
            end: words.len(),
            prefix: String::new(),
            suffix: String::new(),
        }),
        comment: (!comment.is_empty()).then(|| comment.to_owned()),
    }
}

fn open(app: &mut App, dark: bool, items: Vec<Arc<Item>>) -> Option<&mut Main> {
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    let main = app.main_mut()?;
    main.quotes.environment = "environment".to_owned();
    Some(main)
}

/// An answer whose words can be cited.
pub(crate) fn cite(app: &mut App, dark: bool) {
    let items = vec![
        user("ask", "r0", "Why does the fog signal start so late?"),
        said("source", "r0", SAID),
    ];
    open(app, dark, items);
}

/// A sent message that quotes, and another quote waiting in the field.
pub(crate) fn quoted(app: &mut App, dark: bool) {
    let sent = format!(
        "{} Can this be one reading?",
        quote("waits for two readings below the limit", "Too slow for us").link()
    );
    let items = vec![
        user("ask", "r0", "Why does the fog signal start so late?"),
        said("source", "r0", SAID),
        user("again", "r1", &sent),
        said("new", "r1", "It now starts with the first reading."),
    ];
    let draft = format!(
        "{} and keep the old limit",
        quote("start with the first reading", "").link()
    );
    if let Some(main) = open(app, dark, items) {
        main.set_draft_words(&draft);
    }
}

/// The comment of a quote in the field, open.
pub(crate) fn comment(app: &mut App, dark: bool) {
    cite(app, dark);
    let link = quote("comes late on a calm morning", "Only on calm ones?").link();
    if let Some(main) = app.main_mut() {
        main.set_draft_words(&format!("{link} "));
        main.open_comment(&link, [420.0, 600.0]);
    }
}
