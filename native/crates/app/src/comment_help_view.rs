//! A markdown field of a pull request's page with its list after `@`, `#` and `!`.

use std::rc::Rc;

use rune::{El, Icon, Key, KeyEvent, Tx, col, el, icon, row, text};
use rune_kit::TextArea;
use talia_native_client::comment_help::Completion;
use talia_native_parts::button::Square;
use talia_native_parts::values;

use crate::app::comment_help::{Field, List};
use crate::app::dictation::Phase;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::pane_view;
use crate::prose::Prose as _;
use crate::{dictation_view, icons};

/// What a field's Send button does.
type Send = Rc<dyn Fn(&mut App)>;

/// The microphone of a field, and what is happening beside it; none where this app cannot record
/// or has nowhere to send the sound, or the field takes no dictation. Where only the model is
/// missing it leads to the voice settings (`TextFieldSpeechControls` opens its dialog there), and
/// what is written waits in the field.
pub fn microphone(look: &Look, main: &Main, field: Field, key: &'static str) -> Option<El> {
    if !Main::field_takes_speech(field) {
        return None;
    }
    let shown = main.dictating_field(field);
    if shown.is_none() && main.voice_way().is_none() {
        return main.voice_needs_model().then(|| {
            row()
                .key(format!("comment-dictation:{key}"))
                .child(dictation_view::set_up(
                    look,
                    format!("dictate:{key}"),
                    Square::Sm,
                ))
        });
    }
    let other = main.field_waits_for_another(field);
    let cleaning = shown.as_ref().is_some_and(|shown| shown.cleaning);
    let phase = shown.as_ref().map(|shown| shown.phase);
    let (name, said) = match phase {
        Some(Phase::Preparing) => ("Cancel voice input", "Waiting for microphone access"),
        Some(Phase::Recording) => ("Stop voice input", "Recording"),
        Some(Phase::Transcribing) if cleaning => ("Skip cleanup", "Cleaning up…"),
        Some(Phase::Transcribing) => ("Transcribing…", "Transcribing…"),
        Some(Phase::Failed { message, again }) => {
            let name = if *again {
                "Retry transcription"
            } else {
                "Record again"
            };
            (name, message.as_str())
        }
        Some(Phase::Silent { .. }) => ("Start voice input", "No speech heard"),
        None if other => (
            "Start voice input",
            "Another voice recording is already active.",
        ),
        None => ("Start voice input", ""),
    };
    let submits = shown.is_none() && main.field_submits(field);
    let off = other || submits || (matches!(phase, Some(Phase::Transcribing)) && !cleaning);
    let button = el()
        .key(format!("dictate:{key}"))
        .role("button")
        .focusable(true)
        .label(name)
        .help(if said.is_empty() { name } else { said }.to_owned())
        .aria_disabled(off)
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .hover_fill(look.hover)
        .child(dictation_view::sign(look, shown.as_ref()));
    let button = if off {
        button
    } else {
        button.on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.press_field_dictation(field);
                pane_view::focus(main, tx, key);
            }
        })
    };
    let words = (shown.is_some() && !said.is_empty()).then(|| {
        text(said.to_owned())
            .key("dictation-said")
            .role("status")
            .font(TINY)
            .color(look.muted)
            .wrap()
    });
    // While it opens the microphone, its own button is the way out.
    let cancel = matches!(phase, Some(Phase::Recording | Phase::Transcribing)).then(|| {
        el().key(format!("dictate-cancel:{key}"))
            .role("button")
            .focusable(true)
            .label("Cancel voice input")
            .help("Cancel voice input")
            .size(28.0, 28.0)
            .radius(8.0)
            .center()
            .hover_fill(look.hover)
            .child(icon(&icons::CLOSE, 12.0).color(look.muted))
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.cancel_field_dictation(field);
                    pane_view::focus(main, tx, key);
                }
            })
    });
    Some(
        row()
            .key(format!("comment-dictation:{key}"))
            .items_center()
            .gap(6.0)
            .child(button)
            .children(cancel)
            .children(words),
    )
}

/// The field `area`, which has the key `key`, with what helps with writing in it.
pub fn field(look: &Look, main: &Main, field: Field, key: &str, area: TextArea) -> El {
    helped(look, main, field, key, area, None)
}

/// A [`field`] with a Send, which Return with the command key is too. A field that holds still for
/// dictation does not hear that by itself.
pub fn sending_field(
    look: &Look,
    main: &Main,
    field: Field,
    key: &str,
    area: TextArea,
    send: impl Fn(&mut App) + 'static,
) -> El {
    let send = Rc::new(send);
    let submit = Rc::clone(&send);
    let area = area.on_submit(move |app: &mut App, _: &mut Tx| submit(app));
    helped(look, main, field, key, area, Some(send))
}

fn helped(
    look: &Look,
    main: &Main,
    field: Field,
    key: &str,
    area: TextArea,
    send: Option<Send>,
) -> El {
    let area = area
        .read_only(main.field_is_held(field))
        .on_input_selection(move |app: &mut App, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.help_typed(field, now);
            }
        })
        .build(&look.kit)
        .prose()
        .key(key.to_owned());
    // Two fields of the guide can be open: the list hangs on the one with the caret.
    let over = pane_view::way_back(main, &format!("comment-help:{key}"));
    let (hung, seen, gone) = (over.clone(), over.clone(), over.clone());
    col()
        // With the pane: two pull requests side by side have the same field.
        .key(over)
        .w_full()
        .on_focus_within_change(move |app: &mut App, on: bool, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.help_focus(field, on, now);
                if on {
                    main.help_hang(&hung);
                }
            }
        })
        .on_visible(move |app: &mut App, on: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.help_seen(&seen, on);
            }
        })
        .on_unmount(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.help_seen(&gone, true);
            }
        })
        // Before the field's own keys: Escape closes the list and leaves the field.
        .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let mods = event.mods;
            let sends = event.key == Key::Enter && mods.cmd && !mods.shift && !mods.alt;
            let held = || app.main().is_some_and(|main| main.field_is_held(field));
            if let Some(send) = send.as_ref().filter(|_| sends && held()) {
                send(app);
                return true;
            }
            app.main_mut().is_some_and(|main| {
                let dropped = event.key == Key::Escape && main.cancel_field_dictation(field);
                dropped || main.help_key(field, event)
            })
        })
        .child(area)
        .children(
            main.dictating_field(field)
                .and_then(|shown| dictation_view::live(look, shown)),
        )
}

/// The open list, under the field that has the caret. It is mounted at the window's root: inside
/// the page, what comes after the field would be painted over it and would take its presses.
pub(crate) fn overlay(look: &Look, main: &Main) -> Option<El> {
    let field = main.help_focused_field()?;
    let list = main.help_list(field)?;
    Some(suggestions(look, field, &list, main.help_hung_on()))
}

/// What an empty list says.
fn empty(list: &List) -> &'static str {
    match (list.trigger.mention(), list.pending, list.failed) {
        (true, true, _) => "Searching users...",
        (true, false, true) => "Couldn't search users on the host",
        (true, false, false) => "No matching users",
        (false, true, _) => "Searching...",
        (false, false, true) => "Couldn't search the host",
        (false, false, false) => "No matching issues or change requests",
    }
}

fn sign(look: &Look, completion: &Completion) -> (El, Option<&'static str>) {
    let mark = |sign: &'static Icon, color| icon(sign, 15.0).color(color);
    match completion {
        Completion::Mention(_) => (mark(&icons::USER, look.muted), None),
        Completion::Reference(one) => {
            let (sign, color, said) = match (one.kind.as_str(), one.state.as_str()) {
                ("change-request", "merged") => (&icons::MERGE, look.muted, "Merged"),
                ("change-request", "closed") => (&icons::PULL_REQUEST, look.failed, "Closed"),
                ("change-request", _) => (&icons::PULL_REQUEST, look.added, "Open"),
                (_, "open") => (&icons::CIRCLE_DOT, look.added, "Open issue"),
                _ => (&icons::CIRCLE_CHECK, look.muted, "Closed issue"),
            };
            (mark(sign, color), Some(said))
        }
    }
}

fn suggestions(look: &Look, field: Field, list: &List, over: &str) -> El {
    let name = if list.trigger.mention() {
        "Mention a user"
    } else {
        "Reference an issue or change request"
    };
    let rows = list.rows.iter().enumerate().map(|(index, completion)| {
        let token = completion.token();
        let (mark, state) = sign(look, completion);
        let (first, second) = match completion {
            Completion::Mention(user) => (
                user.login.clone(),
                (user.name.clone()).filter(|name| !name.is_empty() && *name != user.login),
            ),
            Completion::Reference(one) => (one.reference.clone(), Some(one.title.clone())),
        };
        let label = [state, Some(&first), second.as_deref()];
        let label = label.into_iter().flatten().collect::<Vec<_>>().join(" ");
        let chosen = token.clone();
        let line = row()
            .key(format!("comment-suggestion:{token}"))
            .role("option")
            .label(label)
            .a11y_selected(index == list.active)
            .px(8.0)
            .py(5.0)
            .gap(8.0)
            .radius(8.0)
            .items_center()
            .hover_fill(look.hover)
            .child(mark)
            .child(text(first).font(SMALL_MEDIUM).color(look.text))
            .children(second.map(|words| {
                el().grow(1.0)
                    .min_w(0.0)
                    .child(text(words).font(SMALL).color(look.muted).truncate())
            }))
            // The keys are on the row under the pointer.
            .on_hover_change(move |app: &mut App, over: bool, _: &mut Tx| {
                if let Some(main) = app.main_mut().filter(|_| over) {
                    main.help_highlight(field, index);
                }
            })
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.help_choose(field, &chosen);
                }
            });
        if index == list.active {
            line.fill(look.hover)
        } else {
            line
        }
    });
    let body = if list.rows.is_empty() {
        col().px(8.0).py(6.0).child(
            text(empty(list))
                .font(TINY)
                .color(look.muted)
                .role("status"),
        )
    } else {
        col()
            .key("comment-suggestions-list")
            .role("listbox")
            .label(name)
            .children(rows)
    };
    let width = if list.trigger.mention() { 280.0 } else { 380.0 };
    col()
        .key("comment-suggestions")
        .anchored_fit(over, rune::Side::Bottom, rune::Align::Start, 4.0)
        .w(width)
        .padding(4.0)
        .radius(values::CARD)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .hit()
        // A press keeps the keyboard in the field.
        .preserve_focus_on_press(true)
        // It ends here: `hit` alone lets the pointer through to a button underneath.
        .on_press(|_: &mut App| {})
        .child(body)
}
