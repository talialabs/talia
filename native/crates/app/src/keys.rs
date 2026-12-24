//! Keys that no control takes: the shortcuts, the digits of a question, and, where that is switched
//! on, Return and Escape for an approval that waits.

use std::rc::Rc;

use rune::{ElementInfo, Key, KeyEvent, Mods, Tx};

use crate::app::{App, Main, shortcuts};
use crate::{
    ask, composer, dictation_view, git_actions, pane_view, pull_guide_view, surfaces, tabs_view,
    workflows_view,
};

/// What this machine's keyboard calls the key of the shortcuts, as words and a sign on a key.
pub(crate) const MOD: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl"
};

/// The one character of a key, in lower case. A keyboard gives a letter typed with ⌘ or Ctrl as a
/// command and any other as text, so whatever matches a shortcut asks here.
#[must_use]
pub fn letter(event: &KeyEvent) -> Option<char> {
    let mut typed = match &event.key {
        Key::Command(c) => return Some(c.to_ascii_lowercase()),
        Key::Text(text) => text.chars(),
        _ => return None,
    };
    let first = typed.next()?;
    typed.next().is_none().then(|| first.to_ascii_lowercase())
}

/// What a bare key does nothing under, as in the web app (`ComposerPendingUserInputPanel.tsx`,
/// `TYPE_TO_FOCUS_FLOATING_LAYER_SELECTOR`).
pub(crate) const LAYERS: [&str; 4] = ["menu", "listbox", "dialog", "alertdialog"];

/// Those of them that lie beside the conversation for as long as one likes: the sidebar's search
/// results and what a page asks for in the browser. They count while the keyboard is in them.
const BESIDE: [&str; 4] = [
    "found",
    "browser-sign-in",
    "browser-files",
    "browser-dialog",
];

/// The cards that come up under the pointer. A digit is still for the question, as in the web app;
/// any other key keeps to what one can see, and a card may hide it.
const HOVERS: [&str; 5] = [
    "thread-card-card",
    "agent-card-card",
    "issue-card-card",
    "link-card-card",
    "pull-size-card-card",
];

/// Whether a menu, a list or a dialog lies over the window. `beside`: what does so only with the
/// keyboard in it.
fn layered(shown: &[ElementInfo], beside: &[&[&str]]) -> bool {
    let there = || shown.iter().filter(|one| !one.exiting);
    let held = there().find(|one| one.focused);
    let covers = |one: &ElementInfo| {
        let beside =
            { one.key.as_deref() }.is_some_and(|key| beside.iter().any(|keys| keys.contains(&key)));
        !beside || held.is_some_and(|held| held.path.starts_with(&format!("{}/", one.path)))
    };
    there().any(|one| LAYERS.contains(&one.role) && covers(one))
}

/// Does what a bare key answers, sends or writes, unless the key is for something else: a menu, a
/// list or a dialog lies over the window, or the keyboard is in a field, in what floats over the
/// window, or in another pane.
pub(crate) fn uncovered(tx: &mut Tx, act: impl FnOnce(&mut App, &mut Tx) + 'static) {
    unless_covered(tx, &[&BESIDE], act);
}

/// The same for the digits of a question, which answer under a card that came up under the pointer
/// too.
pub(crate) fn uncovered_digit(tx: &mut Tx, act: impl FnOnce(&mut App, &mut Tx) + 'static) {
    unless_covered(tx, &[&BESIDE, &HOVERS], act);
}

fn unless_covered(
    tx: &mut Tx,
    beside: &'static [&'static [&'static str]],
    act: impl FnOnce(&mut App, &mut Tx) + 'static,
) {
    tx.read_elements(move |app: &mut App, shown, tx| {
        let Some(pane) = app.main().map(Main::keyboard_key) else {
            return;
        };
        if !is_covered(shown, &pane, beside) {
            act(app, tx);
        }
    });
}

fn is_covered(shown: &[ElementInfo], pane: &str, beside: &[&[&str]]) -> bool {
    if layered(shown, beside) {
        return true;
    }
    let Some(held) = shown.iter().find(|one| !one.exiting && one.focused) else {
        return false;
    };
    // The message field is off while a question takes no words of one's own.
    let field = matches!(held.role, "textbox" | "searchbox" | "combobox")
        && held.key.as_deref() != Some(composer::FIELD);
    let mut parts = held.path.split('/');
    let floats = !matches!(
        parts.nth(1),
        Some("main-column" | "sidebar" | "details-column" | "details-toggle")
    );
    let elsewhere = parts.any(|part| part.starts_with("pane:") && part != pane);
    field || floats || elsewhere
}

/// A press that answers. From the keyboard it does nothing while a menu, a list, a dialog or the
/// details card lies over the window: Tab leaves those open, and what it reaches is not seen.
pub(crate) fn answers(act: impl Fn(&mut App) + 'static) -> impl Fn(&mut App, &mut Tx) + 'static {
    let act = Rc::new(act);
    move |app, tx| {
        let Some(pane) = app.main().map(Main::pane).filter(|_| tx.by_keys()) else {
            return act(app);
        };
        let act = Rc::clone(&act);
        tx.read_elements(move |app: &mut App, shown, _| {
            let card =
                |one: &ElementInfo| !one.exiting && one.key.as_deref() == Some("details-behind");
            if !layered(shown, &[&BESIDE]) && !shown.iter().any(card) {
                pane_view::act_in(app, pane, |app| act(app));
            }
        });
    }
}

/// `chat.new`: a thread is begun and its message field has the keyboard.
pub(crate) fn new_thread(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.new_thread();
        composer::focus(main, tx);
    }
}

/// Whether what came up at `since` has stood for longer than the presses of a double click are
/// apart. A press that was under way is not one on it.
pub(crate) fn settled(since: f64, clock: f64, wait: f64) -> bool {
    clock - since >= wait.max(0.5)
}

/// Return approves and Escape declines when the keyboard is in no field, button or dialog
/// (`keepsApprovalKeys` in the web app's `TimelinePendingApprovalRow.tsx`). Of what else takes the
/// keyboard here, the card's scroll boxes keep no keys there. Like a question's digits, the keys do
/// nothing under a menu, nor when they may be meant for a thread that has gone.
fn approval(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let approve = match event.key {
        Key::Enter => true,
        Key::Escape => false,
        _ => return false,
    };
    let free = tx.focused().is_none_or(|key| {
        (key.ends_with("-box") || key == "files" || key == "diff") && tx.focus_within("approval")
    });
    let answers = |main: &Main| {
        main.takes_thread_keys()
            // The details card over a narrow window hides what a key would answer.
            && !main.card_floats()
            // Escape first drops a recording that is not on the screen (the web app's
            // `useDictationShortcut.ts` takes it before anything else).
            && (approve || !main.escape_drops_dictation())
            && !main.meant_for_gone()
            && main.approval_for_key(approve).is_some()
    };
    let on = app.bare_keys_approve;
    if !on || !free || event.mods != Mods::default() || !app.main().is_some_and(answers) {
        return false;
    }
    let (held, clock, wait) = (tx.key_repeat(), tx.clock(), tx.double_click_interval());
    // The second of two quick presses was meant for what the first one closed.
    if app.pressed_at[1].is_some_and(|last| !settled(last, clock, wait)) {
        return true;
    }
    uncovered(tx, move |app, _| {
        if let Some(main) = app.main_mut() {
            main.answer_by_key(approve, held, clock, wait);
        }
    });
    true
}

/// What nothing that has the keyboard has taken.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    // A question has the keyboard to itself; the window keeps its zoom.
    if app.main().is_some_and(Main::question_has_the_keyboard) {
        return crate::app::window_frame::key(app, event);
    }
    // Behind the welcome nothing is seen, so only the window's own keys do something there.
    if app.main().is_some_and(Main::welcome_shown) {
        let left = event.key == Key::Escape && !event.mods.cmd && app.leave_welcome();
        return left || crate::app::window_frame::key(app, event);
    }
    // The command palette has the keyboard to itself.
    if app.main().is_some_and(|main| main.palette().is_some()) {
        return shortcuts::press(app, event, tx, false);
    }
    // A link has just taken the window elsewhere: these keys were meant for what was there.
    if !event.mods.cmd && app.main().is_some_and(Main::just_moved) {
        return true;
    }
    crate::left::into_card(app, event, tx)
        || crate::pairing::escape(app, event, tx)
        || workflows_view::keys::key(app, event, tx)
        || ask::key(app, event, tx)
        || surfaces::key(app, event, tx)
        || git_actions::key(app, event)
        || dictation_view::key(app, event, tx)
        || tabs_view::key(app, event, tx)
        || pull_guide_view::key(app, event, tx)
        || crate::app::window_frame::key(app, event)
        || crate::tidy_view::key(app, event)
        || event.key == Key::Escape && event.mods == Mods::default() && close(app, event, tx)
        || approval(app, event, tx)
        || shortcuts::press(app, event, tx, false)
        || dictation_view::escape_away(app, event)
}

/// Escape closes what is open before it stops the turn: the message field's list, its put-away
/// messages, and in a narrow window the panel that lies over the conversation
/// (`RightPanelSheet.tsx`).
fn close(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if crate::choose::key(app, event, tx) {
        return true;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    if main.stash_menu().is_some() {
        main.close_stash_menu();
        return true;
    }
    if !main.panel_covers() || !main.toggle_side_tabs() {
        return false;
    }
    tabs_view::focus(main, tx);
    true
}
