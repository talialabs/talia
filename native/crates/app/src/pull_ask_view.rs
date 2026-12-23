//! On a pull request's page: the buttons that take it, or a remark on it, into a thread.

use rune::{El, row};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pull_ask;
use talia_native_client::pull_talk::Item;

use crate::app::pull_ask::Ask;
use crate::app::{App, Main};
use crate::look::Look;

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// "Ask a question", "Explain this PR", "Check out".
pub(crate) fn actions(look: &Look, main: &Main) -> Option<El> {
    let page = main.pull_key()?;
    let button = |key: &'static str, words: &'static str, press: fn(&mut Main, &str)| {
        let page = page.clone();
        Button::new(words)
            .variant(ButtonVariant::Neutral)
            .on_press(move |app: &mut App| act(app, |main| press(main, &page)))
            .build(&look.kit)
            .key(key)
    };
    Some(
        row()
            .key("pull-ask")
            .gap(8.0)
            .child(button(
                "pull-ask-question",
                "Ask a question",
                |main, page| {
                    main.ask_about_pull(page, Ask::Question);
                },
            ))
            .child(button("pull-explain", "Explain this PR", |main, page| {
                main.ask_about_pull(page, Ask::Explain);
            }))
            .child(button("pull-checkout", "Check out", Main::check_out_pull)),
    )
}

/// "Add to chat" under a remark, while a thread is beside the page.
pub(crate) fn chat(look: &Look, main: &Main, detail: &Detail, item: &Item) -> Option<El> {
    if !main.hands_off() {
        return None;
    }
    let page = main.pull_key()?;
    let number = main.shown_pull()?.number;
    let (id, record) = match item {
        Item::Comment(said) => (&said.id, pull_ask::comment(detail, number, said)?),
        Item::Thread(thread) => (&thread.id, pull_ask::conversation(detail, number, thread)?),
    };
    let button = Button::new("Add to chat")
        .variant(ButtonVariant::Ghost)
        .on_press(move |app: &mut App| {
            let record = record.clone();
            act(app, |main| main.add_remark_to_chat(&page, record));
        })
        .build(&look.kit)
        .key(format!("pull-chat:{id}"));
    Some(row().child(button))
}
