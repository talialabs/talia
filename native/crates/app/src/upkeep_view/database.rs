//! "Reclaim freed database space" (`DatabaseStorageNotice.tsx`). The words that speak of a restart
//! are changed: this server rewrites its database while it runs. Beside it the switch that deletes
//! old tool calls, which the web app has under Labs.

use rune::{El, Tx, col, row, text};
use talia_native_client::upkeep::database::DELETES_OLD;
use talia_native_parts::button::{Button, Size, Variant};

use super::{asked, locked, policy, section};
use crate::app::{App, Main};
use crate::look::{Look, SMALL};
use crate::settings_page::{setting, switch};

/// The section, when there is something in it.
pub(super) fn rows(look: &Look, main: &Main, layer: &mut Vec<El>) -> Option<El> {
    let mut rows: Vec<El> = old_tool_calls(look, main, layer).into_iter().collect();
    rows.extend(offer(look, main, layer).into_iter().flatten());
    (!rows.is_empty()).then(|| section(look, "storage-database", "Database", rows))
}

/// The switch of this machine alone.
fn old_tool_calls(look: &Look, main: &Main, layer: &mut Vec<El>) -> Option<El> {
    let on = main.deletes_old_tool_calls()?;
    let machine = main.machine_name();
    let why = policy(main, &[DELETES_OLD]);
    let control = switch(look, on)
        .key("old-tool-calls")
        .label("Delete old tool calls")
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.press_old_tool_calls();
            }
        });
    let size = main.database_size();
    let size = size.map_or_else(String::new, |size| {
        format!(" The database on {machine} is {size} now.")
    });
    let about = format!(
        "Deletes for good what agents did step by step in threads that nobody has used for 30 \
         days: commands, file edits, searches, other tool calls and reasoning. Messages and \
         answers stay.{size}"
    );
    if main.asking_old_tool_calls() {
        layer.push(old_tool_calls_question(look, main));
    }
    let title = format!("Delete old tool calls on {machine}");
    let control = vec![locked(control, why.as_deref())];
    Some(setting(look, &title, &about, None, control).key("old-tool-calls-row"))
}

fn old_tool_calls_question(look: &Look, main: &Main) -> El {
    let machine = main.machine_name();
    let size = main.database_size();
    let size = size.map_or_else(String::new, |size| format!("The database is {size} now. "));
    let words = [
        "This cannot be undone. talia deletes:".to_owned(),
        "• 30 days after a thread was last used, its commands, file edits, searches, other tool \
         calls and reasoning. In the thread of a subagent, after 2 days."
            .to_owned(),
        "• 2 days after a thread was compacted, the long input and output of the tool calls \
         before that. The calls themselves stay."
            .to_owned(),
        "Messages, answers, plans, failed steps and checkpoints stay. Side chats, and what a fork \
         still shows, stay whole."
            .to_owned(),
        format!(
            "{size}talia looks every 6 hours, and deletes only while the database is larger than \
             1 GiB."
        ),
    ];
    let words = words.map(|words| text(words).font(SMALL.lh(18.0)).color(look.muted).wrap());
    let words = col()
        .gap(8.0)
        .children(words)
        .key("old-tool-calls-question-words");
    let cancel = Button::new("Cancel")
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.keep_old_tool_calls();
            }
        })
        .key("old-tool-calls-cancel")
        .press_on_return()
        // It has the keyboard when the question opens, so that Return says no.
        .autofocus();
    let go = Button::new("Delete old tool calls")
        .variant(Variant::Destructive)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.confirm_old_tool_calls(tx.clock(), tx.double_click_interval());
            }
        })
        .key("old-tool-calls-confirm")
        .press_on_return();
    let buttons = row().gap(8.0).justify_end().child(cancel).child(go);
    asked(
        look,
        "old-tool-calls-question",
        format!("Delete old tool calls on {machine}?"),
        vec![words, buttons],
        Main::old_tool_calls_question_shown,
        Main::keep_old_tool_calls,
    )
}

/// The two rows of the offer, when there is something to offer.
fn offer(look: &Look, main: &Main, layer: &mut Vec<El>) -> Option<[El; 2]> {
    let offer = main.database_offer()?;
    let may = main.may_reclaim(&offer);
    let about = if may {
        "These databases still hold space freed by history cleanup."
    } else {
        "These databases still hold space freed by history cleanup. Run the command on each \
         machine to reclaim it, while the server there is stopped."
    };
    let head = setting(
        look,
        "Reclaim freed database space",
        about,
        None,
        Vec::new(),
    )
    .key("database-head");
    let amount = offer.amount();
    let machine = main.machine_name();
    let dismiss = Button::new("Dismiss")
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.dismiss_database_offer();
            }
        })
        .key("database-dismiss");
    let (words, action) = if may {
        let words = match &offer.failure {
            Some(why) => format!("The last attempt failed: {why}"),
            None => format!(
                "Rebuilds the database there. Writes wait for about {} min.",
                offer.minutes()
            ),
        };
        let reclaiming = main.reclaiming(&offer);
        let button = Button::new(if reclaiming {
            "Reclaiming…"
        } else {
            "Reclaim"
        })
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .disabled(reclaiming)
        .build(look.paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.ask_reclaim();
            }
        })
        .key("database-reclaim");
        (words, button)
    } else {
        let command = offer.command.clone();
        let button = Button::new("Copy command")
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(command.clone()))
            .key("database-copy");
        (offer.command.clone(), button)
    };
    let title = format!("{amount} on {machine}");
    let row_ = setting(look, &title, &words, None, vec![action, dismiss]).key("database-row");
    if main.asking_reclaim() {
        layer.push(question(look, &amount, machine, offer.minutes()));
    }
    Some([head, row_])
}

fn question(look: &Look, amount: &str, machine: &str, minutes: u64) -> El {
    let words = format!(
        "talia on {machine} rebuilds its database while it runs, which takes about {minutes} min. \
         Writes wait until it is done. It says no while an agent works."
    );
    let cancel = Button::new("Cancel")
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.keep_database();
            }
        })
        .key("database-cancel")
        .press_on_return()
        // It has the keyboard when the question opens, so that Return says no.
        .autofocus();
    let go = Button::new("Reclaim")
        .variant(Variant::Default)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.confirm_reclaim(tx.clock(), tx.double_click_interval());
            }
        })
        .key("database-confirm")
        .press_on_return();
    let body = text(words)
        .font(SMALL.lh(18.0))
        .color(look.muted)
        .wrap()
        .key("database-question-words");
    let buttons = row().gap(8.0).justify_end().child(cancel).child(go);
    asked(
        look,
        "database-question",
        format!("Reclaim {amount} on {machine}?"),
        vec![body, buttons],
        Main::reclaim_question_shown,
        Main::keep_database,
    )
}
