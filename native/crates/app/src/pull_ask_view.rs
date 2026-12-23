//! On a pull request's page: the buttons that take it, or a remark on it, into a thread.

use rune::{El, row};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pull_ask;
use talia_native_client::pull_talk::{Item, Thread};
use talia_native_client::review::Record;

use crate::app::pull_ask::Ask;
use crate::app::{App, Main};
use crate::look::Look;

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// "Ask a question", "Explain this PR", "Check out".
pub(crate) fn actions(look: &Look, main: &Main, detail: &Detail) -> Option<El> {
    let page = main.pull_key()?;
    let button = |key: &'static str, words: String, press: fn(&mut Main, &str)| {
        let page = page.clone();
        Button::new(words)
            .variant(ButtonVariant::Neutral)
            .on_press(move |app: &mut App| act(app, |main| press(main, &page)))
            .build(&look.kit)
            .key(key)
    };
    let (short, _) = pull_ask::terms(&detail.url);
    let question = |main: &mut Main, page: &str| main.ask_about_pull(page, Ask::Question);
    let explain = |main: &mut Main, page: &str| main.ask_about_pull(page, Ask::Explain);
    Some(
        row()
            .key("pull-ask")
            .gap(8.0)
            .child(button(
                "pull-ask-question",
                "Ask a question".to_owned(),
                question,
            ))
            .child(button(
                "pull-explain",
                format!("Explain this {short}"),
                explain,
            ))
            .child(button(
                "pull-checkout",
                "Check out".to_owned(),
                Main::check_out_pull,
            )),
    )
}

/// "Add to chat" for one record, while a thread is beside the page.
fn chat_button(look: &Look, main: &Main, id: &str, record: Record) -> Option<El> {
    if !main.hands_off() {
        return None;
    }
    let page = main.pull_key()?;
    let button = Button::new("Add to chat")
        .variant(ButtonVariant::Ghost)
        .on_press(move |app: &mut App| {
            let record = record.clone();
            act(app, |main| main.add_remark_to_chat(&page, record));
        })
        .build(&look.kit)
        .key(format!("pull-chat:{id}"));
    Some(row().key("pull-chat-row").child(button))
}

/// Under a remark of the conversation.
pub(crate) fn chat(look: &Look, main: &Main, detail: &Detail, item: &Item) -> Option<El> {
    let number = main.shown_pull()?.number;
    match item {
        Item::Comment(said) => {
            let talk = main.pull_page()?.talk.as_ref()?;
            let record = pull_ask::comment(detail, number, said, talk)?;
            chat_button(look, main, &said.id, record)
        }
        Item::Thread(thread) => chat_thread(look, main, detail, thread),
    }
}

/// Under a conversation on a line, here and in the Code tab.
pub(crate) fn chat_thread(
    look: &Look,
    main: &Main,
    detail: &Detail,
    thread: &Thread,
) -> Option<El> {
    let number = main.shown_pull()?.number;
    let record = pull_ask::conversation(detail, number, thread)?;
    chat_button(look, main, &thread.id, record)
}

/// Under a review of the Timeline tab that has words.
pub(crate) fn chat_review(
    look: &Look,
    main: &Main,
    detail: &Detail,
    id: &str,
    author: &str,
    body: &str,
) -> Option<El> {
    let number = main.shown_pull()?.number;
    // What the conversation holds of it has its link, which a review's line comments go by.
    let talk = main.pull_page().and_then(|page| page.talk.as_ref());
    let held = talk.and_then(|talk| {
        let said = talk.items.iter().find_map(|item| match item {
            Item::Comment(said) if said.id == id => Some(said),
            _ => None,
        })?;
        Some((said, talk))
    });
    let record = match held {
        Some((said, talk)) => pull_ask::comment(detail, number, said, talk)?,
        None => pull_ask::remark(detail, number, id, author, body, None)?,
    };
    chat_button(look, main, id, record)
}
