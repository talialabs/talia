//! The question before the actions of other machines are replaced with the page's: which machine's
//! list goes where, the commands of it, and what is lost there.

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{ScrollBar as _, ScrollBarStyle};
use serde_json::Value;
use talia_native_client::places::actions::visible;
use talia_native_client::shell::ProjectAction;
use talia_native_parts::button::{Button, Variant};

use crate::actions::DOUBLE_CLICK;
use crate::app::action_copies::There;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::preferences_view::listed;
use crate::sign_in_view::form_over_window;

const WIDTH: f32 = 480.0;

/// What of a saved action is told in words, or changes nothing of what runs. The rest is shown as
/// it is saved.
const TOLD: [&str; 9] = [
    "id",
    "name",
    "command",
    "icon",
    "runOnWorktreeCreate",
    "runOnSettle",
    "stopOnSettle",
    "previewUrl",
    "autoOpenPreview",
];

pub(super) fn dialog(look: &Look, app: &App, main: &Main, window: (f32, f32)) -> Option<El> {
    let question = main.same_question()?;
    let own = app.machine_name(app.shown_server(), main);
    let machines: Vec<String> = { question.targets.iter() }
        .map(|one| one.machine.clone())
        .collect();
    let words = |key: &'static str, said: String| {
        let said = text(said).font(SMALL.lh(18.0)).color(look.muted).wrap();
        col().key(key).child(said)
    };
    let problem = if question.stale {
        Some(format!(
            "The actions on {own} were changed just now, or it is not connected. Close this and \
             look at them again."
        ))
    } else if machines.is_empty() {
        Some("No machine is left that can get these actions now.".to_owned())
    } else {
        None
    };
    let holds = question.holds();
    let about = holds.then(|| {
        words(
            "same-actions-about",
            format!(
                "The list of {own} goes to {} in place of the one there. What is lost there \
                 cannot be brought back. Nothing changes on {own}.",
                listed(&machines)
            ),
        )
    });
    let lists = holds.then(|| {
        let gets = part(
            look,
            "same-actions-given".to_owned(),
            &format!("{} gets", listed(&machines)),
            &question.list.iter().collect::<Vec<_>>(),
            "No actions at all.",
        );
        let lost = question
            .targets
            .iter()
            .map(|one| lost(look, one, &question.list));
        col()
            .key("same-actions-lists")
            // It takes the keyboard to be scrolled with it, so it has to have a name.
            .role("group")
            .label("The actions that are given and lost")
            .max_h((window.1 - 330.0).clamp(120.0, 420.0))
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .focusable(true)
            .child(col().gap(14.0).pr(12.0).child(gets).children(lost))
            // That there is more to read is seen.
            .scroll_bar_styled(
                ScrollBarStyle::native(look.muted, look.text)
                    .inside()
                    .always_visible(),
            )
    });
    let [away, late] = main.same_question_leaves_out();
    let left = [
        ("same-actions-away", "Not connected, so left out", away),
        (
            "same-actions-late",
            "Left out until this is opened again",
            late,
        ),
    ];
    let left = { left.into_iter() }
        .filter(|(_, _, names)| !names.is_empty())
        .map(|(key, why, names)| words(key, format!("{why}: {}.", listed(&names))));
    let yes = match &machines[..] {
        _ if !holds => "Replace".to_owned(),
        [_] | [_, _] => format!("Replace on {}", listed(&machines)),
        _ => format!("Replace on {} machines", machines.len()),
    };
    let buttons = row()
        .key("same-actions-buttons")
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            answer(
                look,
                "leave-actions",
                "Cancel",
                Variant::Secondary,
                true,
                Main::leave_same_question,
            )
            .autofocus(),
        )
        .child(answer(
            look,
            "replace-actions",
            &yes,
            Variant::DestructiveOutline,
            holds,
            Main::replace_actions,
        ));
    let content = col()
        .key("same-actions")
        .gap(12.0)
        .on_mount(|app: &mut App, tx: &mut Tx| {
            let now = tx.clock();
            if let Some(main) = app.main_mut() {
                main.same_question_shown(now);
            }
        })
        .child(
            text("Replace the actions on other machines?")
                .font(TITLE)
                .color(look.text)
                .wrap(),
        )
        .children(problem.map(|said| words("same-actions-problem", said)))
        .children(about)
        .children(lists)
        .children(left)
        .child(buttons);
    // The second press of a double click beside it does not close it.
    Some(form_over_window(
        look,
        "Replace the actions on other machines",
        WIDTH.min(window.0 - 32.0),
        Main::leave_same_question,
        content,
    ))
}

/// A button of the question. None answers so soon that a double click could have pressed it.
fn answer(
    look: &Look,
    key: &'static str,
    words: &str,
    variant: Variant,
    works: bool,
    press: fn(&mut Main),
) -> El {
    let button = Button::new(words)
        .variant(variant)
        .disabled(!works)
        .build(look.paint())
        .key(key);
    if !works {
        return button;
    }
    button
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let (now, double_click) = (tx.clock(), tx.double_click_interval());
            let Some(main) = app.main_mut() else { return };
            let asked = main.same_question().and_then(|question| question.asked);
            if asked.is_some_and(|asked| now - asked >= double_click.max(DOUBLE_CLICK)) {
                press(main);
            }
        })
        .press_on_return()
}

/// What this machine has and `list` has not.
fn lost(look: &Look, there: &There, list: &[Value]) -> El {
    let gone = there.list.iter().filter(|one| !list.contains(one));
    let gone: Vec<&Value> = gone.collect();
    // These would look the same above and here.
    let bare = |one: &Value| {
        let mut one = one.clone();
        if let Some(fields) = one.as_object_mut() {
            fields.remove("icon");
            fields.remove("id");
            for flag in ["runOnWorktreeCreate", "runOnSettle", "stopOnSettle"] {
                if fields.get(flag) == Some(&Value::Bool(false)) {
                    fields.remove(flag);
                }
            }
        }
        one
    };
    let alike = { gone.iter() }.any(|one| list.iter().any(|other| bare(other) == bare(one)));
    let alike = alike.then(|| {
        text("Where an action is in both lists, only its icon, its inner name or a switch that is off \
             is another. A shortcut set for it there may stop working.")
            .font(TINY)
            .color(look.muted)
            .wrap()
    });
    part(
        look,
        format!("same-actions-lost-{}", there.server),
        &format!("{} loses", there.machine),
        &gone,
        "Nothing: these are all in the other list.",
    )
    .children(alike)
}

fn part(look: &Look, key: String, title: &str, actions: &[&Value], none: &str) -> El {
    let title = text(title).font(SMALL_MEDIUM).color(look.text).wrap();
    let none = actions
        .is_empty()
        .then(|| text(none).font(SMALL).color(look.muted).wrap());
    col()
        .key(key)
        .gap(6.0)
        .child(title)
        .children(none)
        .children(actions.iter().map(|action| one(look, action)))
}

/// All that a person has to know of an action before a machine gets it or loses it.
fn one(look: &Look, saved: &Value) -> El {
    let Some(action) = ProjectAction::read(saved) else {
        // Nothing goes to a machine unseen, also what only a newer app can read.
        let raw = visible(&saved.to_string());
        return col().child(text(raw).font(TINY.mono()).color(look.text).wrap_anywhere());
    };
    let more = action.preview_url().map(|url| {
        let opens = if action.opens().is_some() {
            "Opens"
        } else {
            "Preview"
        };
        format!("{opens} {}", visible(url))
    });
    let on = |name: &str| saved[name] == true;
    let waits = on("runOnWorktreeCreate") && saved["async"] == false;
    let when = [
        on("runOnWorktreeCreate").then_some("Runs by itself in every new worktree"),
        waits.then_some("The agent waits until it has finished"),
        on("runOnSettle").then_some("Runs by itself when a thread is settled"),
        on("stopOnSettle").then_some("Is stopped when a thread is settled"),
    ];
    let more = when.into_iter().flatten().map(str::to_owned).chain(more);
    let rest = saved.as_object().into_iter().flatten();
    let rest =
        rest.filter(|(name, _)| !TOLD.contains(&name.as_str()) && !(waits && *name == "async"));
    let more = more.chain(rest.map(|(name, value)| visible(&format!("{name}: {value}"))));
    col()
        .gap(2.0)
        .child(
            text(visible(&action.name))
                .font(SMALL)
                .color(look.text)
                .wrap_anywhere(),
        )
        .child(
            text(visible(&action.command))
                .font(TINY.mono())
                .color(look.text)
                .wrap_anywhere(),
        )
        .children(more.map(|said| text(said).font(TINY).color(look.muted).wrap_anywhere()))
}
