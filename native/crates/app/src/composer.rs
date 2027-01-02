//! The message field. While a turn runs, a message goes into it; the round button then stops it
//! unless there is something to send.

use std::path::PathBuf;
use std::rc::Rc;

use rune::{
    El, EscapeBand, FileDialogOptions, Icon, Key, KeyEvent, Mods, PointerPress, TextDecoration,
    TextEdit, Transition, Tx, col, el, icon, row, text,
};
use rune_kit::TextArea;
use talia_native_client::connection::State as Connection;
use talia_native_client::places::clones::ProjectClone;
use talia_native_client::preferences::Return;
use talia_native_client::time::Millis;
use talia_native_client::ways::{self, Files};

use talia_native_client::requests::Reply;
use talia_native_client::shortcuts::Context;
use talia_native_client::turns::resume;
use talia_native_parts::button::{IconButton, Square, Variant};

use crate::app::continuation::Resume;
use crate::app::dictation::Phase;
use crate::app::missing_folder::MISSING;
use crate::app::pasted::Place;
use crate::app::right::Surface;
use crate::app::threads::Stage;
use crate::app::{App, Main, PaneId};
use crate::browse_view::TreeDrag;
use crate::dialogs;
use crate::field::Menu;
use crate::forks_view::SIDE_FIELD;
use crate::look::{Look, TINY};
use crate::prose::Prose as _;
use crate::sidebar::ThreadDrag;
use crate::thread_pulls_view::PullDrag;
use crate::{
    ask, attachments, choose, dictation_view, drag_view, failed, icons, keys, mentions,
    palette_view, pane_view, pasted_view, queue_view, surfaces,
};

pub const FIELD: &str = "message";

/// Escape in the field comes after every menu, card and dialog.
pub(crate) const LAST: EscapeBand = EscapeBand::new("message", -100);

/// The border of a message field while a row of a file tree is on the pointer.
pub(crate) fn takes_path(look: &Look, corners: [f32; 4]) -> El {
    el().key("takes-path")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .corners(corners)
        .border(2.0, look.link)
        .inert()
}

/// Gives the message field the keyboard, as the web app does when a thread is opened
/// (`useFocusComposerOnThreadOpen`), or what the pane shows instead of a conversation.
pub fn focus(main: &Main, tx: &mut Tx) {
    if main.passes_focus() {
        return;
    }
    if main.with_pane(main.keyboard_pane(), |main| main.tab_page().is_some()) == Some(true) {
        // A page has no field that waits for words: its own keys work.
        tx.blur();
        return;
    }
    let field = main.with_pane(main.keyboard_pane(), |main| {
        main.surface().map(|surface| surfaces::field(main, surface))
    });
    let field = field.flatten().unwrap_or_else(|| FIELD.to_owned());
    tx.focus_when_shown_in(main.keyboard_key(), field, false);
}

/// Follows a link. One to a thread gives that thread the keyboard, as the web app does when it opens
/// a thread, also where it is open in another pane: Rune leaves the caret where it was when a link
/// is pressed, and the next key would be for the thread that was left. Where that thread has no
/// field to write in, the caret is nowhere ([`pane_view::note_link`]).
pub(crate) fn follow<T>(main: &mut Main, tx: &mut Tx, link: impl FnOnce(&mut Main) -> T) -> T {
    // The conversation there. What else is open beside one, as a pull request, is none.
    let shown = |main: &Main| match main.surface() {
        Some(Surface::Side(chat)) => Some(chat.clone()),
        Some(_) => None,
        None => main.thread_id().map(str::to_owned),
    };
    let at = |main: &Main| main.with_pane(main.keyboard_pane(), shown).flatten();
    let before = at(main);
    let done = link(main);
    let now = at(main);
    if now.is_some() && now != before {
        focus(main, tx);
        main.left_by_link = true;
    }
    done
}

/// The same after something was done to a thread of any server: the shown one's field has it.
pub fn focus_shown(app: &App, tx: &mut Tx) {
    if let Some(main) = app.main() {
        focus(main, tx);
    }
}

/// The sign on a chip of a message field, for the links that have one.
pub(crate) fn pill_sign(link: &str) -> Option<&'static Icon> {
    if link.starts_with("[Assistant quote](") {
        Some(&icons::QUOTE)
    } else if link.contains("](t3-context://v1/thread/") {
        Some(&icons::MESSAGES)
    } else if link.contains("](t3-context://v1/environment/") {
        Some(&icons::SERVER)
    } else if link.ends_with("never print it)") {
        // A saved key.
        Some(&icons::KEY)
    } else if link.contains("](t3-context://v1/response/") {
        Some(&icons::REPLY)
    } else if link.contains("](t3-context://v1/terminal/") {
        Some(&icons::TERMINAL)
    } else if link.contains("](t3-context://v1/image/") {
        // Of one that is not here: what is has its own (`attached_words.rs`).
        Some(&icons::PICTURE)
    } else if link.contains("](t3-context://v1/file/") {
        Some(&icons::FILE)
    } else if link.starts_with('$') {
        Some(&icons::ZAP)
    } else if link.starts_with('@') || link.starts_with('[') && !link.contains("](t3-") {
        Some(&icons::FILE)
    } else {
        None
    }
}

/// The keyboard came into a message field, or left it: the digits on a question's choices say so.
pub(crate) fn notes_field(app: &mut App, within: bool, _: &mut Tx) {
    app.in_field = within;
}

/// The least width of the message field beside its buttons.
pub(crate) const FIELD_LEAST: f32 = 140.0;

pub fn view(app: &App, main: &Main, dark: bool, details: bool, narrow: bool) -> El {
    let look = app.look(dark);
    let is_there = main.thread_id().is_some();
    let pane = main.pane();
    let thread = main.thread_id().unwrap_or_default();
    let signs = Rc::new(main.attached_signs(look, thread, &main.draft));
    let pictures = Rc::clone(&signs);
    let words = dictation_view::hint(main)
        .or(main.prompt_suggestion())
        .unwrap_or_else(|| placeholder(main));
    // The usual words take one line, however narrow the field is: with more of them the first letter
    // would make it lower, and move the conversation. The others say something to be read whole.
    let bare = main.draft.text.is_empty() && !main.draft.is_composing();
    let lines = if bare && words == USUAL_WORDS { 1 } else { 10 };
    let field = TextArea::new(&main.draft)
        .label("Message")
        .placeholder(words)
        .caret_color(dictation_view::caret(look, main))
        .plain()
        .width(None)
        .auto_grow(1, lines)
        .disabled(!is_there)
        .on_edit(move |app: &mut App| app.text_in(pane, |pane| Some(&mut pane.draft)))
        .on_key_preview(key)
        .on_input_selection(typed)
        // Delete takes out the chip behind the caret, which stays where it is.
        .on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut()
                && let Some(thread) = main.thread_id().map(str::to_owned)
            {
                main.follow_chips(&thread);
            }
        })
        // Also a press that moves no caret is the person's.
        .on_input_press(|app: &mut App, _, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.touched_field();
            }
            false
        })
        .on_input_paste(crate::writing_view::pasted)
        // A quoted answer, and another link to what goes with the words, is a chip in the field.
        .pill_icon(pill_sign)
        .pill_image(move |link| pictures.picture(link))
        .pill_style(move |link| signs.style(link))
        .pill_colors(look.link.alpha(0.0), Some(look.link))
        .pill_copy_text(crate::app::quotes::copy_of)
        .on_pill_press(|app: &mut App, link, press: PointerPress, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            let thread = main.thread_id().map(str::to_owned);
            if main.open_mention(link)
                || thread.is_some_and(|thread| main.open_attached(&thread, link))
            {
                return true;
            }
            let opened = main.open_comment(link, [press.x, press.y]);
            // Escape closes a comment's card.
            if main.quotes.peek.is_some() {
                tx.focus_when_shown(crate::diff_comments::PEEK, false);
            }
            opened
        })
        .on_submit(|app: &mut App, tx: &mut Tx| sends(app, tx, Main::send))
        .build(&look.field)
        .prose()
        // A page's own writing in the web app, not a form field.
        .data(crate::broadcast_view::Mask::Written)
        .key(FIELD);
    let notice = { main.notice.as_deref() }.map(|notice| failed::notice(look, main, notice));
    // The card has the branches' list while it is there, beside the conversation or over it.
    let on_card = (details || main.card_floats()) && main.card_shows("branch");
    let elsewhere = on_card && main.menu() == Some(Menu::Branch) && !main.menu_under;
    // The list of `@` stands over this. By a key of the pane: the first of one key in the window is
    // the left pane's.
    let over = pane_view::way_back(main, "written");
    // While a list is open it is the upper part of the card.
    let listed = main.suggestions();
    let corners = mentions::corners(listed.is_some());
    let mut floating = Vec::new();
    let code = crate::writing_view::code(look, main, &mut floating);
    let written = col().key(over.clone()).corners(corners);
    let written = look
        .composer_face(written)
        .children(crate::banners_view::lines(look, main))
        .children(crate::reply_view::bar(look, main))
        .children(queue_view::view(look, main))
        .children(attachments::kept(look, main, None))
        .children(
            (main.edit_files(None))
                .or_else(|| main.thread_id().map(str::to_owned))
                .and_then(|key| attachments::view(look, main, &key)),
        )
        .children(notice)
        .children(crate::outside_view::linked(look, main))
        .children(dictation_view::preview(look, main))
        .children(crate::read_aloud_view::bar(look, main))
        .children(crate::ways_view::held(look, main))
        .children(crate::ways_view::menu(look, main, app.now))
        .children(code)
        .child(
            row()
                // The banner over it comes and goes.
                .key("write-row")
                .pl(6.0)
                .pr(8.0)
                .py(8.0)
                .gap(8.0)
                .items_end()
                // In a narrow pane the buttons go under the field, which keeps a width to type in.
                .flex_wrap()
                .justify_end()
                .child(
                    col()
                        .key(pane_view::way_back(main, FIELD))
                        // The basis after `grow`, which sets it to nothing.
                        .grow(1.0)
                        .flex_basis(FIELD_LEAST)
                        .min_w(0.0)
                        .on_focus_within_change(notes_field)
                        .children(dictation_view::in_field(look, main, field)),
                )
                .child(
                    row()
                        .gap(8.0)
                        .items_end()
                        .children(crate::ways_view::suggestion(look, main))
                        .children(compaction(look, main))
                        .child(attach(look, main, is_there))
                        .children(dictation_view::button(look, main, is_there))
                        .child(action(look, main, app.now)),
                ),
        )
        // Floating over its button. The branches of the card are the card's own.
        .children(
            choose::menu(look, main, app.now, over.clone(), details)
                .filter(|_| !elsewhere && main.menu_of().is_none())
                .into_iter()
                .flatten(),
        )
        .children(floating);
    let card = col()
        .key("composer")
        .w_full()
        .max_w(look.column)
        .corners(corners)
        .fill(look.strip)
        .box_shadow(look.raised_shadow)
        .on_drop_files(|app: &mut App, paths, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.attach_files(paths);
            }
        })
        .on_payload_drop_as(move |app: &mut App, row: &ThreadDrag, _, _: &mut Tx| {
            crate::pane_view::act_in(app, pane, |app| app.drop_on_message(row, pane));
        })
        .on_payload_drop_as(move |app: &mut App, dragged: &PullDrag, _, _: &mut Tx| {
            crate::pane_view::act_in(app, pane, |app| {
                app.dragging.path = false;
                if let Some(main) = app.main_mut() {
                    main.drop_pull(dragged, None);
                }
            });
        })
        .on_payload_drop_as(move |app: &mut App, dragged: &TreeDrag, _, _: &mut Tx| {
            crate::pane_view::act_in(app, pane, |app| {
                app.dragging.path = false;
                if let Some(main) = app.main_mut() {
                    main.drop_path(dragged, None);
                }
            });
        })
        .child(written)
        .child(
            // The strip below has the branch where it stays.
            choose::line(look, main, None, details || main.keeps_context(), narrow)
                .children(crate::ways_view::badge(look, main)),
        )
        .children(choose::context(look, app, main, details, narrow))
        // Keys that were pasted wait under the field.
        .children(
            main.thread_id()
                .and_then(|thread| pasted_view::view(look, main, &Place::message(thread))),
        )
        .children(listed.map(|shown| {
            let room = pane_view::way_back(main, "room");
            mentions::view(look, main, &shown, over, room)
        }))
        // Lit while a file of a tree is on the pointer.
        .children(app.dragging.path.then(|| takes_path(look, corners)))
        .on_key(choose::key);
    let card = if main.draft.focused {
        card.on_escape(escape).escape_band(LAST)
    } else {
        card
    };
    // The web app's field stands 4 points left of the conversation's words.
    // By key: a subagent's question can appear between the conversation and this.
    col()
        .key("under")
        .items_center()
        .pl(main.lane_pad())
        .pr(main.lane_pad() + 8.0)
        .pb(18.0)
        .pt(6.0)
        .children(dictation_view::level(look, main, app.now).map(|line| line.max_w(look.column)))
        .child(drag_view::field(look, main, card))
}

/// The text or the caret of the message field changed, or that of the side chat `side`: its lists
/// follow, with what the app knows of the other machines now.
pub(crate) fn follow_lists(app: &mut App, side: Option<&str>) {
    let now = app.time();
    let paired: Vec<(String, String)> = (app.machines.known.iter())
        .map(|one| (one.environment_id.clone(), one.label.clone()))
        .collect();
    let elsewhere = (app.machines.every_parked_by_id())
        .map(|(id, other)| (id.to_owned(), other.view.shell.threads.clone()))
        .collect();
    if let Some(main) = app.main_mut() {
        main.places.mentions.paired = paired;
        main.places.mentions.elsewhere = elsewhere;
        main.typed_in(side, now);
    }
}

/// The field's text or caret changed.
fn typed(app: &mut App, _: &mut Tx) {
    let now = app.time();
    if let Some(main) = app.main_mut() {
        // Only the person's own keys and pointer come here: what the app writes does not.
        main.touched_field();
        main.secrets.moved_on();
        main.pill_typed(now);
        main.recall_typed();
        main.chips_for_links();
        if let Some(thread) = main.thread_id().map(str::to_owned) {
            main.follow_chips(&thread);
        }
    }
    follow_lists(app, None);
}

/// What is typed or pasted while nothing has the keyboard, such as after a press on the
/// conversation, goes to the end of the message, whose field has the keyboard from then on
/// (`composerFocusRedirect.ts`, `usePasteToFocusComposer.ts`).
pub(crate) fn typed_beside(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    // A press on the words of a side chat gives the keyboard to its pane.
    let side = app
        .main()
        .is_some_and(|main| main.side_has_keyboard().is_some());
    if tx.focused().is_some() && !(side && pane_view::is_nowhere(tx)) {
        return false;
    }
    let mods = event.mods;
    let pastes = mods.cmd && !mods.alt && keys::letter(event) == Some('v');
    let letter = match &event.key {
        Key::Text(typed) if !(mods.cmd || mods.ctrl || mods.alt || mods.logo) => {
            Some(typed.clone()).filter(|typed| typed.chars().count() == 1)
        }
        _ => None,
    };
    let main = app.main_mut().filter(|_| pastes || letter.is_some());
    // The tab in front may be of a server that is not there: the words are for no other thread.
    let Some(main) = main.filter(|main| main.has_focus()) else {
        return false;
    };
    // Never a letter of a secret: its field, in this pane or beside, may have lost the keyboard.
    if main.secrets.takes_stray_keys() {
        return false;
    }
    if let Some(side) = main.side_has_keyboard().map(str::to_owned) {
        // A subagent without a field takes no words, and they are not for the thread beside it.
        return !main.meant_for_gone()
            && main.takes_thread_keys()
            && main.writes_beside(&side)
            && typed_in_side(main, side, letter, event, tx);
    }
    // Beside a diff or a page it is the message of the same thread.
    let pane = main.talk_pane();
    let written = main.with_pane(pane, |main| {
        // Never a letter of a secret: its field may have lost the keyboard, or gone.
        let takes = main.is_drawn() && !main.secrets.takes_stray_keys();
        main.thread_id().filter(|_| takes).map(str::to_owned)
    });
    let Some(thread) = written.flatten() else {
        return false;
    };
    if main.meant_for_gone() || !main.takes_thread_keys() {
        return false;
    }
    let Some(letter) = letter else {
        let event = event.clone();
        keys::uncovered_beside(tx, move |app, tx| {
            pasted_beside(app, pane, thread, &event, tx)
        });
        return true;
    };
    // The digits of a question, the letters of a new tab, and the one command whose key a letter
    // can be. The button that had the keyboard may have gone with a question's answer, and the
    // second of two presses of Space was meant for that.
    if ask::takes_digit(main, &letter)
        || surfaces::opens_with(main, event)
        || letter == " " && main.ask().is_some()
        || ask::repeats_digit(main, &letter, tx)
        || main.shortcut(event, tx).as_deref() == Some("chat.citeSelection")
    {
        return false;
    }
    keys::uncovered_beside(tx, move |app, tx| {
        at_end(app, pane, &thread, tx, |app, _| {
            if let Some(main) = app.main_mut() {
                main.draft.insert(&letter);
            }
        });
    });
    true
}

/// [`typed_beside`] in a side chat whose card with the keyboard has gone, or whose words were
/// pressed: at the end of what is in its field.
fn typed_in_side(
    main: &Main,
    side: String,
    letter: Option<String>,
    event: &KeyEvent,
    tx: &mut Tx,
) -> bool {
    // The digits and the second press of Space were meant for its question.
    let for_question = |letter: &String| letter == " " || letter.parse::<u8>().is_ok();
    if main.side_asked(&side).is_some() && letter.as_ref().is_some_and(for_question) {
        return true;
    }
    let pane = main.pane();
    let event = event.clone();
    keys::uncovered_beside(tx, move |app, tx| {
        pane_view::act_in(app, pane, |app| {
            let Some(main) = app.main_mut() else {
                return;
            };
            pane_view::focus_now(main, tx, &format!("{SIDE_FIELD}{side}"), false);
            if let Some(field) = main.side_field(&side) {
                field.set_caret(field.text.len());
                if let Some(letter) = &letter {
                    field.insert(letter);
                }
            }
            main.side_typed(&side);
            follow_lists(app, Some(&side));
            if letter.is_none() {
                crate::writing_view::paste_in_side(app, pane, side, &event, tx);
            }
        });
    });
    true
}

/// ⌘V beside the field: as in it, but at the end of the message.
fn pasted_beside(app: &mut App, pane: PaneId, thread: String, event: &KeyEvent, tx: &mut Tx) {
    if paste(app, event, &thread) {
        return at_end(app, pane, &thread, tx, |_, _| {});
    }
    let plain = event.mods.shift;
    tx.read_clipboard(move |app: &mut App, content, tx| {
        let formatted = crate::writing_view::words_of(content);
        let content = formatted.as_ref().unwrap_or(content);
        if content.text().is_empty() && content.image().is_none() {
            return;
        }
        at_end(app, pane, &thread, tx, |app, tx| {
            if !plain && crate::writing_view::pasted(app, content, tx) {
                return;
            }
            if let Some(main) = app.main_mut() {
                main.paste_plain(content.text());
            }
        });
    });
}

/// Writes at the end of the message of `thread`, if its pane still shows that, and gives the
/// field the keyboard.
fn at_end(
    app: &mut App,
    pane: PaneId,
    thread: &str,
    tx: &mut Tx,
    write: impl FnOnce(&mut App, &mut Tx),
) {
    pane_view::act_in(app, pane, |app| {
        let Some(main) = { app.main_mut() }.filter(|main| main.thread_id() == Some(thread)) else {
            return;
        };
        let end = main.draft.text.len();
        main.draft.set_caret(end);
        pane_view::focus_now(main, tx, FIELD, false);
        write(app, tx);
        typed(app, tx);
    });
}

/// The keys the field does not take as text: those of an open list, the other way of sending, and
/// pasting a picture.
fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if let Some(main) = app.main_mut()
        && (main.suggestion_key(None, event, tx) || crate::ways_view::key(main, event))
    {
        return true;
    }
    if crate::writing_view::key(app, event, tx) {
        return true;
    }
    if dictation_view::key(app, event, tx) {
        return true;
    }
    if matches!(event.key, Key::Up | Key::Down) && event.mods == Mods::default() {
        let back = event.key == Key::Up;
        // The editor inside has the keyboard, not the element with the field's key.
        let field = tx.focused_path().unwrap_or_default();
        let edge = tx.input_at_visual_edge(field, back) == Some(true);
        let repeated = tx.key_repeat();
        return edge
            && app
                .main_mut()
                .is_some_and(|main| main.recall(back, repeated));
    }
    // Escape alone comes to `escape`, after whatever lies over the window.
    if event.key == Key::Escape && event.mods != Mods::default() && keys::key(app, event, tx) {
        return true;
    }
    if event.key == Key::Enter {
        return enter(app, event, tx);
    }
    let thread = app.main().and_then(Main::thread_id).map(str::to_owned);
    thread.is_some_and(|thread| paste(app, event, &thread))
}

/// Escape in a message field, also a side chat's, when nothing that lies over the window was there
/// to be closed (`deferEscapeStop` in `useChatShortcuts.ts`). The thread's own stops the turn, but
/// only while it is empty. The field keeps the keyboard, whatever comes of it: it would lose it by
/// itself, and the next Escape would then stop a turn while words stand in it.
pub(crate) fn escape(app: &mut App, tx: &mut Tx) {
    let several = app.main_mut().is_some_and(|main| {
        let side = main.side_has_keyboard().map(str::to_owned);
        let field = match &side {
            Some(thread) => main.side_field(thread),
            None => Some(&mut main.draft),
        };
        field.is_some_and(TextEdit::clear_extra_carets)
    });
    // More than one caret becomes one again, as in every field of this app.
    if !several {
        keys::key(app, &KeyEvent::from(Key::Escape), tx);
    }
}

/// ⌘V with a picture on the clipboard, and no text that goes before it, attaches it to the
/// message of `thread`.
pub(crate) fn paste(app: &mut App, event: &KeyEvent, thread: &str) -> bool {
    if !event.mods.cmd || keys::letter(event) != Some('v') {
        return false;
    }
    // Text on the clipboard is the field's to paste.
    let Some((picture, main)) = (app.clipboard)().zip(app.main_mut()) else {
        return false;
    };
    main.attach_to(thread, picture);
    true
}

/// The one way Return and the button send. A new thread's machine is looked at in the same press
/// (`spread_tick`), not left to the next time something wakes the window (B3-19: after Return
/// nothing was sent and nothing said until the next press).
fn sends(app: &mut App, tx: &mut Tx, send: impl FnOnce(&mut Main, &mut Tx)) {
    if let Some(main) = app.main_mut() {
        send(main, tx);
    }
    app.spread_tick(tx);
}

/// Return, as the "Send shortcut" says: a new line, or the message sent. True when the field is not
/// to do its own thing with it, which is to send on Return and break the line on Shift.
fn enter(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    let (command, shift) = (event.mods.cmd, event.mods.shift);
    // In a code block Return is a line of code, whatever sends the message.
    if !command && main.return_in_code() {
        return true;
    }
    let does = main.return_does(command, shift);
    // A held Return approved, say, and the field has the keyboard since: that sends no draft.
    if matches!(does, Return::Send { .. }) && tx.key_repeat() {
        return true;
    }
    // Nor does the second of two presses, the first of which answered what was here before.
    let (clock, wait) = (tx.clock(), tx.double_click_interval());
    if matches!(does, Return::Send { .. }) && !main.return_settled(None, clock, wait) {
        return true;
    }
    // A link's words are not sent by a key until the person has touched them.
    if matches!(does, Return::Send { .. }) && main.holds_linked() {
        return true;
    }
    match does {
        // Lists and quotes go on; elsewhere the field breaks the line itself.
        Return::Line if shift => main.new_list_line(),
        Return::Line => {
            if !main.new_list_line() {
                main.draft.insert("\n");
            }
            true
        }
        Return::Send { .. } if !command && !shift => false,
        Return::Send { queue } => {
            sends(app, tx, |main, tx| main.send_as(tx, queue));
            true
        }
    }
}

/// The same in the field of the side chat `side`. Return alone goes on with the answer to a question,
/// which is written there too.
pub(crate) fn side_enter(app: &mut App, side: &str, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut().filter(|_| event.key == Key::Enter) else {
        return false;
    };
    let (command, shift) = (event.mods.cmd, event.mods.shift);
    if main.side_asked(side).is_some() {
        return false;
    }
    match main.return_does_of(Some(side), command, shift) {
        Return::Line if shift => false,
        Return::Line => {
            if let Some(field) = main.side_field(side) {
                field.insert("\n");
            }
            true
        }
        Return::Send { .. } if !command && !shift => false,
        Return::Send { queue } => {
            let (clock, wait) = (tx.clock(), tx.double_click_interval());
            if !tx.key_repeat() && main.return_settled(Some(side), clock, wait) {
                main.send_side_as(side, queue);
            }
            true
        }
    }
}

fn attach(look: &Look, main: &Main, on: bool) -> El {
    let button = attach_button(look, "attach", !on);
    if !on {
        return button;
    }
    if main.can_store_keys() {
        return pasted_view::attach(look, main, button);
    }
    button.on_press(pick_files)
}

/// The same button beside a message field and beside a side chat's.
pub(crate) fn attach_button(look: &Look, key: &str, off: bool) -> El {
    IconButton::new(&icons::ATTACH, "Attach files")
        .size(Square::Lg)
        .variant(Variant::GhostMuted)
        .icon_size(16.0)
        .unavailable(off)
        .build(look.paint())
        .key(key.to_owned())
}

/// Opens the system's dialog for files that go with the message.
pub(crate) fn pick_files(app: &mut App, tx: &mut Tx) {
    choose_files(app, tx, Main::attach_files);
}

/// The same for what is kept under `key`: a side chat's message, or the answer to a question.
pub(crate) fn pick_files_for(app: &mut App, tx: &mut Tx, key: String) {
    choose_files(app, tx, move |main, paths| {
        main.attach_files_to(&key, paths)
    });
}

fn choose_files(app: &mut App, tx: &mut Tx, attach: impl FnOnce(&mut Main, &[PathBuf]) + 'static) {
    let asked_from = app.place();
    let pane = app.main().map(Main::pane);
    dialogs::open_several(tx, FileDialogOptions::default(), move |app, paths| {
        let Some(entered) = pane.and_then(|pane| app.enter_pane(pane)) else {
            return;
        };
        // The files were chosen for the thread the button was pressed on.
        if app.place() == asked_from
            && let Some(main) = app.main_mut()
        {
            attach(main, &paths);
        }
        app.leave_pane(entered);
    });
}

/// What the empty field says when nothing asks for an answer (`composerPlaceholder.ts`).
const USUAL_WORDS: &str = "Ask anything. @ files, $ skills, / commands";

/// What the empty field says.
fn placeholder(main: &Main) -> &'static str {
    let waiting = main
        .approvals()
        .find(|one| one.waiting.reply != Reply::Lost);
    match waiting.map(|one| one.waiting.reply) {
        Some(Reply::LiveFeedback) => "Send feedback to decline this request",
        Some(_) => "Send a message to decline and redirect the agent",
        None => USUAL_WORDS,
    }
}

/// Why nothing is sent or stopped without a connection.
pub(crate) const RECONNECTING: &str =
    "Reconnecting to the environment. Try again once it is connected.";

fn action(look: &Look, main: &Main, now: Millis) -> El {
    let editing = main.editing_queued().is_some();
    let coming = main.thread_id().is_some_and(|id| main.is_awaited(id));
    let attached = !editing && (!main.pictures().is_empty() || !main.files().is_empty() || coming);
    let has_text = !main.draft.text.trim().is_empty() || attached;
    let connected = matches!(main.view.connection, Connection::Connected { .. });
    // Words that are being dictated are something to send: the press stops the recording and waits
    // for them. Stop does not stand there meanwhile, to become Send under the pointer.
    let dictated = main.dictation_can_send();
    let asking = { main.dictating() }.is_some_and(|shown| *shown.phase == Phase::Preparing);
    let has_words = has_text || (dictated && !asking);
    if main.is_running() && !has_text && !dictated && !editing {
        // It keeps its place while there is no connection, and cannot be pressed.
        if !connected {
            return round(look, "stop", "Stop", &icons::STOP, false).help(RECONNECTING);
        }
        if main.turn_stopping(now) {
            return round(look, "stop", "Stopping", &icons::STOP, false).help("Stopping…");
        }
        let stop = keys::meant_here(|app: &mut App, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.stop(now);
            }
        });
        let button = round(look, "stop", "Stop", &icons::STOP, true).on_press(stop);
        return takes_the_place(button, main, "stop");
    }
    if let Some(offer) = main.resume_offer() {
        return resume(look, main, &offer);
    }
    // A message waits until the project has its repository, and none goes into a thread that is
    // being rewound. While files are on their way it can be pressed all the same, and goes when
    // they are up.
    let held = main.open_clone().and_then(ProjectClone::holds_back);
    // Nor into one whose folder is gone; a waiting message can be changed all the same.
    let missing = (!editing && main.missing_folder().is_some()).then_some(MISSING);
    let held = missing.or(held);
    let failed = !editing && matches!(ways::files(main.files()), Files::Failed(_));
    // An edit is saved once what it adds is at the server.
    let adding = main.edit_is_adding(None);
    // Nor before it is known whether the thread was started.
    let asked = main.new_draft().map(|draft| &draft.stage);
    let asked = matches!(asked, Some(Stage::Asked(_)));
    let moved = main.handoff_closes_composer();
    let can = has_words && connected && !failed && held.is_none() && !asked && !moved;
    let blocked = main.keys_block();
    let can = can && !main.sending_is_held() && !main.rewinding() && !main.asks_commands();
    let can = can && blocked.is_none() && !adding;
    // Into the turn that runs, or behind it: the "Follow-up behavior". Words for a turn that is about to run say it too. Without any the button keeps its look.
    let follows = main.is_running() || has_words && main.turn_is_ahead();
    // With ⌘ (Ctrl) held the button shows what a click does then (`watchModifier`).
    let queues = follows && main.follow_up_queues(main.command_held);
    // While the history is offered for compaction, Send does that first.
    let offer = main
        .compaction_offer()
        .filter(|offer| !editing && resume::compacts_first(offer.keep, main.draft_words().trim()));
    let (name, sign) = if editing {
        ("Update queued message", &icons::CHECK)
    } else if offer.is_some() {
        ("Compact and send", &icons::SEND)
    } else if queues {
        ("Queue message", &icons::SEND)
    } else if follows {
        ("Steer message", &icons::STEER)
    } else {
        ("Send", &icons::SEND)
    };
    // Stop comes in its place as soon as the server has started the turn: until then it keeps its
    // look, and does not turn grey for a moment between the two.
    let starting = { main.thread_id() }.is_some_and(|id| main.is_starting_turn(id));
    let starts = !has_words && !editing && connected && starting;
    // A press on it leaves the keyboard in the field: the next key is for the next message.
    let send = round_as(look, "send", name, sign, can, can || starts).preserve_focus_on_press(true);
    let send = takes_the_place(send, main, "send");
    let send = match blocked.or(held) {
        Some(why) => send.help(why),
        None if main.asks_commands() => send.help("Waiting for this project's worktree commands."),
        None if moved => send.help("This thread moves to another machine, or has moved there."),
        None if !connected => send.help(RECONNECTING),
        None if editing => send,
        None if let Some(offer) = offer => send.help(format!(
            "Summarize {} tokens of history, then send",
            resume::tokens(offer.tokens)
        )),
        None if follows => send.help(follows_help(main, None)),
        None => send,
    };
    if can {
        send.on_press(keys::meant_here(|app, tx| {
            // With ⌘ (Ctrl) the other of queue and steer (`handleSubmitMessage`).
            let other = tx.mods().cmd;
            sends(app, tx, move |main, tx| {
                main.send_as(tx, main.follow_up_queues(other));
            });
        }))
    } else {
        send
    }
}

/// `dispatchTooltip`: what a click does while a turn runs, and what does the other. In the field of
/// the side chat `side`, or of the open thread.
pub(crate) fn follows_help(main: &Main, side: Option<&str>) -> String {
    let stops = side.map_or_else(|| main.open_is_stopping(), |side| main.is_stopping(side));
    if stops {
        return "Click to queue. The turn is being stopped.".to_owned();
    }
    if main.only_queues(side) {
        return "Click to queue. This agent takes no message into a turn that begins.".to_owned();
    }
    let by_default = main.follow_up_queues_of(side, false);
    let (click, other) = if by_default {
        ("queue", "steer")
    } else {
        ("steer", "queue")
    };
    // As the keys are bound while the field has the keyboard and a turn runs.
    let context = Context {
        mac: cfg!(target_os = "macos"),
        composer_focus: true,
        turn_running: true,
        composer_requires_modifier: matches!(main.return_does_of(side, false, false), Return::Line),
        ..Context::default()
    };
    let keys = palette_view::keys_while(main, "composer.sendAlternate", context)
        .map_or_else(String::new, |keys| format!(" or {keys}"));
    format!("Click to {click}, {}-click{keys} to {other}", keys::MOD)
}

/// "Resume thread", in the place of the button that sends.
fn resume(look: &Look, main: &Main, offer: &Resume) -> El {
    let on = offer.status.is_none();
    let name = if offer.busy {
        "Submitting message"
    } else {
        "Resume thread"
    };
    let button = if offer.busy {
        let spinner = look.spinner(14.0, look.muted);
        el().key("resume")
            .role("button")
            .label(name)
            .aria_disabled(true)
            .size(32.0, 32.0)
            .radius(10.0)
            .center()
            .fill(look.code)
            .transition(Transition::none())
            .child(spinner)
    } else {
        let button = round(look, "resume", name, &icons::RESUME, on);
        takes_the_place(button, main, "resume")
    };
    let button = button.help(offer.status.unwrap_or(name));
    if on {
        button.on_press(keys::meant_here(|app, tx| {
            sends(app, tx, Main::resume_thread);
        }))
    } else {
        button
    }
}

/// The history whose prompt cache has run out: whether Send compacts it first.
fn compaction(look: &Look, main: &Main) -> Option<El> {
    let offer = main.compaction_offer()?;
    // Nor beside "Resume thread", which compacts nothing.
    if main.editing_queued().is_some() || main.resume_offer().is_some() {
        return None;
    }
    let tokens = resume::tokens(offer.tokens);
    let (next, press) = if offer.keep {
        (
            format!("Next send keeps all {tokens} tokens."),
            "Click to compact first",
        )
    } else {
        (
            format!("Next send compacts {tokens} tokens first."),
            "Click to keep full history",
        )
    };
    let said = text(tokens.clone()).font(TINY).color(look.muted);
    let said = if offer.keep {
        said.text_decoration(TextDecoration::strikethrough(0..tokens.len()))
    } else {
        said
    };
    Some(
        row()
            .key("compact-first")
            .role("button")
            .label(format!("Compact {tokens} tokens of history before sending"))
            .checked(!offer.keep)
            .help(format!("Compact {tokens} tokens\n{next}\n{press}"))
            .h(32.0)
            .px(8.0)
            .gap(4.0)
            .radius(10.0)
            .items_center()
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_keep_history();
                }
            })
            .child(icon(&icons::MINIMIZE, 14.0).color(look.muted))
            .child(said),
    )
}

/// Send, Stop and "Resume thread" stand in one place, and one gives way to another without a press:
/// a turn ends, or a dictation without words. A press that was for the one does not do the other.
/// Nor do they fade over each other where a key is pressed just then ([`round_as`]).
fn takes_the_place(button: El, main: &Main, key: &str) -> El {
    let thread = main.thread_id().unwrap_or_default();
    keys::comes(button, format!("{}:{thread}:{key}", main.pane_key()))
}

fn round(look: &Look, key: &str, name: &str, sign: &'static rune::Icon, on: bool) -> El {
    round_as(look, key, name, sign, on, on)
}

/// `on`: it can be pressed. `filled`: it looks like it.
fn round_as(
    look: &Look,
    key: &str,
    name: &str,
    sign: &'static rune::Icon,
    on: bool,
    filled: bool,
) -> El {
    // A style has a send button of its own; the Standard one is the words' color, filled.
    let pill = look
        .finishes
        .filter(|_| filled)
        .map(|finishes| finishes.pill);
    let (fill, ink) = match pill {
        Some(pill) => (pill.middle(), pill.ink.unwrap_or(look.text)),
        None if filled => (look.text, look.raised),
        None => (look.code, look.muted),
    };
    let button = el()
        .key(key)
        .role("button")
        .label(name)
        .help(name)
        .aria_disabled(!on)
        .size(32.0, 32.0)
        .radius(10.0)
        .center()
        .fill(fill)
        .transition(Transition::none())
        .child(icon(sign, 16.0).color(ink));
    match pill {
        Some(pill) => pill.paint(button, 32.0),
        None => button,
    }
}
