//! "Reclaim freed database space" (`DatabaseStorageNotice.tsx`). The words that speak of a restart
//! are changed: this server rewrites its database while it runs. Beside it the switch that deletes
//! old tool calls, which the web app has under Labs.

use rune::{El, Tx, row, text};
use talia_native_client::upkeep::database::DELETES_OLD;
use talia_native_parts::button::{Button, Size, Variant};

use super::{asked, locked, policy, section};
use crate::app::{App, Main};
use crate::look::{Look, SMALL};
use crate::settings_page::{setting, switch};

/// The section, when there is something in it.
pub(super) fn rows(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> Option<El> {
    let mut rows: Vec<El> = old_tool_calls(look, app, main, layer).into_iter().collect();
    rows.extend(offer(look, main, layer).into_iter().flatten());
    (!rows.is_empty()).then(|| section(look, "storage-database", "Database", rows))
}

/// The switch of this machine alone, which is named where there is more than one.
fn old_tool_calls(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> Option<El> {
    let on = main.deletes_old_tool_calls()?;
    let mut title = "Delete old tool calls".to_owned();
    if app.machines.known.len() > 1 {
        title = format!("{title} on {}", main.machine_name());
    }
    let why = policy(main, &[DELETES_OLD]);
    let control = switch(look, on)
        .key("old-tool-calls")
        .label("Delete old tool calls")
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.press_old_tool_calls();
            }
        });
    let mut about = "Deletes agents' tool calls and reasoning in threads unused for 30 days. \
                     Messages stay."
        .to_owned();
    if let Some(size) = main.database_size() {
        about = format!("{about} Database: {size}.");
    }
    if main.asking_old_tool_calls() {
        layer.push(old_tool_calls_question(look, &title));
    }
    let control = vec![locked(control, why.as_deref())];
    Some(setting(look, &title, &about, None, control).key("old-tool-calls-row"))
}

fn old_tool_calls_question(look: &Look, title: &str) -> El {
    let words = "Tool calls and reasoning are deleted for good in threads unused for 30 days \
                 (subagents: 2 days). In compacted threads, long tool input and output go after 2 \
                 days. Messages, answers and plans stay.";
    let words = text(words)
        .font(SMALL.lh(18.0))
        .color(look.muted)
        .wrap()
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
    let go = Button::new("Delete")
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
        format!("{title}?"),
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
