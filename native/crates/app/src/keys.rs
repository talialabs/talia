//! Keys that no control takes: the shortcuts, the digits of a question, and, where that is switched
//! on, Return and Escape for an approval that waits.

use std::rc::Rc;

use rune::{El, ElementInfo, EscapeBand, Key, KeyEvent, Mods, Tx, el};
use talia_native_client::time::Millis;
use talia_native_parts::dialog::Act;

use crate::app::updater::versions::Stands;
use crate::app::{App, Main, shortcuts};
use crate::steady::SHOWN_FOR;
use crate::{
    ask, composer, corner_view, dictation_view, everything_view as updates, git_actions, pane_view,
    pull_guide_view, surfaces, tabs_view, workflows_view,
};

/// What stands open in the window and closes on Escape, the first of them first: after a menu, a
/// list or a dialog, and before the message field's own Escape and the window's, which stop the
/// turn. As in the web app: the buttons over a
/// selection listen to the document (`selectionActions.ts`) and find to the window
/// (`handleEscape` in `useChatShortcuts.ts`).
/// The settings, in the place of the thread, are before what is open in it.
pub(crate) const SETTINGS: EscapeBand = EscapeBand::new("settings", -40);
pub(crate) const SELECTION: EscapeBand = EscapeBand::new("selection", -60);
pub(crate) const FIND: EscapeBand = EscapeBand::new("find in thread", -70);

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
pub(crate) const BESIDE: [&str; 4] = [
    "found",
    "browser-sign-in",
    "browser-files",
    "browser-dialog",
];

/// The cards that come up under the pointer. A digit is still for the question, as in the web app;
/// any other key keeps to what one can see, and a card may hide it.
pub(crate) const HOVERS: [&str; 5] = [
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
    there().any(|one| LAYERS.contains(&one.role) && covers(one, held, beside))
}

/// Whether `one` lies over the window. `held` has the keyboard.
fn covers(one: &ElementInfo, held: Option<&ElementInfo>, beside: &[&[&str]]) -> bool {
    let beside =
        { one.key.as_deref() }.is_some_and(|key| beside.iter().any(|keys| keys.contains(&key)));
    !beside || held.is_some_and(|held| held.path.starts_with(&format!("{}/", one.path)))
}

/// Does what a bare key answers, sends or writes, unless the key is for something else: a menu, a
/// list or a dialog lies over the window, or the keyboard is in a field, in what floats over the
/// window, or in another pane.
pub(crate) fn uncovered(tx: &mut Tx, act: impl FnOnce(&mut App, &mut Tx) + 'static) {
    unless_covered(tx, &[&BESIDE], |app, _, tx| act(app, tx));
}

/// The same for the digits of a question, which answer under a card that came up under the pointer
/// too.
pub(crate) fn uncovered_digit(tx: &mut Tx, act: impl FnOnce(&mut App, &mut Tx) + 'static) {
    unless_covered(tx, &[&BESIDE, &HOVERS], |app, _, tx| act(app, tx));
}

/// What takes the keyboard from a press in the web app, whose browser gives it to the control that
/// was pressed (`TYPE_TO_FOCUS_INTERACTIVE_SELECTOR`). Here the press leaves the keyboard nowhere.
const CONTROLS: [&str; 11] = [
    "application",
    "button",
    "checkbox",
    "link",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "radio",
    "switch",
    "tab",
];

/// Notes the control under a press at `place`.
pub(crate) fn notes_control(place: [f32; 2], tx: &mut Tx) {
    tx.read_elements(move |app: &mut App, shown, tx| {
        let hit = |one: &&ElementInfo| {
            let [x, y, width, height] = one.visible;
            !one.exiting
                && CONTROLS.contains(&one.role)
                && (x..x + width).contains(&place[0])
                && (y..y + height).contains(&place[1])
        };
        app.pressed_control = shown.iter().rfind(hit).map(|one| one.path.clone());
        // A press on a menu over the window is on what it was opened from.
        if layered(shown, &[&BESIDE, &HOVERS]) || !app.pressed_beside_pill(shown, place) {
            tx.live_only();
        }
    });
}

/// The same as [`uncovered`] for what is typed beside the message field: nothing after a press on a
/// control that is still there.
pub(crate) fn uncovered_beside(tx: &mut Tx, act: impl FnOnce(&mut App, &mut Tx) + 'static) {
    unless_covered(tx, &[&BESIDE], |app, shown, tx| {
        let held = app.pressed_control.as_ref();
        if !held.is_some_and(|held| shown.iter().any(|one| !one.exiting && one.path == *held)) {
            act(app, tx);
        }
    });
}

fn unless_covered(
    tx: &mut Tx,
    beside: &'static [&'static [&'static str]],
    act: impl FnOnce(&mut App, &[ElementInfo], &mut Tx) + 'static,
) {
    tx.read_elements(move |app: &mut App, shown, tx| {
        let Some(pane) = app.main().map(Main::keyboard_key) else {
            return;
        };
        if !is_covered(shown, &pane, beside) {
            act(app, shown, tx);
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
        Some("main-column" | "sidebar" | "details-column" | corner_view::KEY)
    );
    let elsewhere = parts.any(|part| part.starts_with("pane:") && part != pane);
    field || floats || elsewhere
}

/// What in the window a restart by itself would take away: a dialog, or what is typed into a field
/// other than a message's, whose words are kept. Menus, searches and the window of the updates hold
/// nothing.
pub(crate) fn in_use(shown: &[ElementInfo]) -> Option<Stands> {
    let updates = |one: &ElementInfo| one.path.split('/').any(|part| part == updates::WINDOW);
    let there = || { shown.iter() }.filter(|one| !one.exiting && !updates(one));
    let held = there().find(|one| one.focused);
    if there().any(|one| {
        matches!(one.role, "dialog" | "alertdialog") && covers(one, held, &[&BESIDE, &HOVERS])
    }) {
        return Some(Stands::Open);
    }
    let held = held.filter(|one| matches!(one.role, "textbox" | "searchbox"))?;
    // The keyboard is in a part of the message's field.
    let kept = [composer::FIELD, ask::ANSWER];
    let message = held.path.split('/').any(|part| kept.contains(&part));
    let searches = |label: &str| SEARCHES.iter().any(|word| label.starts_with(word));
    let search = held.label.as_deref().is_some_and(searches);
    (!message && !search).then_some(Stands::Field)
}

/// How the labels of the fields begin that only look for something.
const SEARCHES: [&str; 3] = ["Search", "Find", "Filter"];

/// A press that answers. From the keyboard it does nothing while a menu, a list, a dialog or the
/// details card lies over the window: Tab leaves those open, and what it reaches is not seen. From
/// the pointer it does nothing in a row of quick presses at one place but for the first, as the next
/// request comes up to where the answered one was, nor on a button that has just come to where the
/// pointer rests ([`comes`]).
pub(crate) fn answers(act: impl Fn(&mut App) + 'static) -> impl Fn(&mut App, &mut Tx) + 'static {
    answers_with(move |app, _| act(app))
}

fn answers_with(act: impl Fn(&mut App, &mut Tx) + 'static) -> impl Fn(&mut App, &mut Tx) + 'static {
    let act = Rc::new(act);
    move |app, tx| {
        let Some(pane) = app.main().map(Main::pane).filter(|_| tx.by_keys()) else {
            let presses = &app.presses;
            if tx.press_point().is_none() || !(presses.follows() || presses.early()) {
                act(app, tx);
            }
            return;
        };
        let act = Rc::clone(&act);
        tx.read_elements(move |app: &mut App, shown, tx| {
            let card =
                |one: &ElementInfo| !one.exiting && one.key.as_deref() == Some("details-behind");
            // A button that has the keyboard is seen under a card that came up under the pointer.
            if !layered(shown, &[&BESIDE, &HOVERS]) && !shown.iter().any(card) {
                pane_view::act_in(app, pane, |app| act(app, tx));
            }
        });
    }
}

/// Notes where a button that [`answers`] lies. `name` tells it from every other one, also from what
/// stands in the same place for the next request.
pub(crate) fn comes(button: El, name: String) -> El {
    let gone = name.clone();
    let mark = el().key(format!("comes:{name}"));
    button.child(
        mark.absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .on_layout_tx(move |app: &mut App, rect, tx: &mut Tx| {
                app.presses.lies(&name, rect, tx.clock());
                tx.live_only();
            })
            .on_unmount(move |app: &mut App, tx: &mut Tx| {
                app.presses.gone(&gone);
                tx.live_only();
            }),
    )
}

/// A press that answers the question of `side`, or of the thread. A key does so only once the
/// question has stood for a moment: the second of two presses was meant for the one before. `act`
/// is told whether it was a key.
pub(crate) fn answers_question(
    side: Option<String>,
    act: impl Fn(&mut App, bool) + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    answers_question_with(side, move |app, by_key, _| act(app, by_key))
}

/// [`answers_question`], for what also moves something in the window.
pub(crate) fn answers_question_with(
    side: Option<String>,
    act: impl Fn(&mut App, bool, &mut Tx) + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    let act = Rc::new(act);
    move |app, tx| {
        // Asked now: what answers may run after this press is over.
        let by_key = tx
            .by_keys()
            .then(|| (tx.clock(), tx.double_click_interval()));
        let (act, side) = (Rc::clone(&act), side.clone());
        answers_with(move |app, tx| {
            let settled = |(clock, wait): (f64, f64)| {
                let main = app.main_mut();
                main.is_some_and(|main| main.question_settled(side.as_deref(), clock, wait))
            };
            if by_key.is_none_or(settled) {
                act(app, by_key.is_some(), tx);
            }
        })(app, tx);
    }
}

/// A card that is answered hands the keyboard to nothing when its button is switched off or gone:
/// Rune would give it to the button beside it, or to the message field, and the next Return would
/// press that. `name` tells the cards apart.
pub(crate) fn hands_on_nothing(card: El, name: String) -> El {
    card.on_focus_within_change(move |app: &mut App, within: bool, _: &mut Tx| {
        if within {
            app.answering = Some(name.clone());
        } else if app.answering.as_ref() == Some(&name) {
            app.answering = None;
        }
    })
}

/// A question that stands in its page, under what it is about, and has the key `scope`. Tab goes
/// round its buttons `stops`, which are in the order they are drawn: the keyboard leaves it with an
/// answer or Escape. It is not modal, as the pointer stays free beside it.
pub(crate) fn holds_tab(question: El, scope: &'static str, stops: Vec<&'static str>) -> El {
    question.on_key(move |_: &mut App, event: &KeyEvent, tx: &mut Tx| {
        let mods = event.mods;
        if event.key != Key::Tab || mods.cmd || mods.ctrl || mods.alt || mods.logo {
            return false;
        }
        let step = if mods.shift { stops.len() - 1 } else { 1 };
        let here = { stops.iter() }.position(|key| tx.focused() == Some(*key));
        let to = here.map_or(0, |here| (here + step) % stops.len());
        tx.focus_in(scope, stops[to], true);
        true
    })
}

/// Whether a press is one of its own, not the second of two quick ones at one place: that one was
/// for what was there before ([`crate::steady`]). A key, or what reads the screen aloud, presses at
/// no place.
fn is_meant(app: &App, tx: &Tx) -> bool {
    tx.press_point().is_none() || !app.presses.again()
}

/// A press that sends, stops or takes away.
pub(crate) fn meant(
    act: impl Fn(&mut App, &mut Tx) + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app, tx| {
        if is_meant(app, tx) {
            act(app, tx);
        }
    }
}

/// What a question over the window does when it is agreed to. Beside what every [`Act`] has, the
/// second of two quick presses at one place does not press it, as with [`meant`].
pub(crate) fn act(key: &str, words: &str, press: impl Fn(&mut App, &mut Tx) + 'static) -> Act {
    act_once(key, words, |_| true, press)
}

/// [`act`], for one that also waits for `may`, as until its question has been read. A press before
/// that is answered as any that comes too early, and counts for nothing.
pub(crate) fn act_once(
    key: &str,
    words: &str,
    may: impl Fn(&App) -> bool + 'static,
    press: impl Fn(&mut App, &mut Tx) + 'static,
) -> Act {
    Act::when(
        key,
        words,
        move |app: &App, tx: &Tx| is_meant(app, tx) && may(app),
        press,
    )
}

/// [`act`], for one that waits for `may` whatever pressed it, a key and what reads the screen aloud
/// too: its question may come up by itself, or what it lets in is not taken back.
pub(crate) fn act_after(
    key: &str,
    words: &str,
    may: impl Fn(&App, &Tx) -> bool + 'static,
    press: impl Fn(&mut App, &mut Tx) + 'static,
) -> Act {
    let may = Rc::new(may);
    let held = Rc::clone(&may);
    Act::when(
        key,
        words,
        move |app: &App, tx: &Tx| is_meant(app, tx) && may(app, tx),
        move |app: &mut App, tx: &mut Tx| {
            if held(app, tx) {
                press(app, tx);
            }
        },
    )
}

/// A press of a button that asks first and does it on the second. From the pointer neither is
/// heard in a row of quick presses at one place, as with [`answers`]: [`meant`] waits out the
/// system's whole double click, which, set slow, outlasts a question that ends by itself. Nor does
/// a press, of a key either, answer what was asked a moment ago: `asked` says since when it asks.
pub(crate) fn confirms(
    asked: impl Fn(&Main) -> Option<Millis> + 'static,
    act: impl Fn(&mut App, &mut Tx) + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app, tx| {
        let followed = tx.press_point().is_some() && app.presses.follows();
        let now = app.time();
        let since = app.main().and_then(&asked);
        if !followed && !since.is_some_and(|since| (0..SHOWN_FOR).contains(&(now - since))) {
            act(app, tx);
        }
    }
}

/// [`meant`], for a button that takes the place of another by itself, marked with [`comes`]: a press
/// from the pointer does nothing either on one that has just come to where the pointer rests. It was
/// for what stood there before.
pub(crate) fn meant_here(
    act: impl Fn(&mut App, &mut Tx) + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    meant(move |app, tx| {
        if tx.press_point().is_none() || !app.presses.early() {
            act(app, tx);
        }
    })
}

/// [`meant`], for a press that needs the server's screen alone.
pub(crate) fn meant_for(act: impl Fn(&mut Main) + 'static) -> impl Fn(&mut App, &mut Tx) + 'static {
    meant(move |app, _| {
        if let Some(main) = app.main_mut() {
            act(main);
        }
    })
}

/// Whether what came up at `since` has stood for longer than the presses of a double click are
/// apart, and at most a second, however slow a double click may be. A press that was under way is
/// not one on it.
pub(crate) fn settled(since: f64, clock: f64, wait: f64) -> bool {
    clock - since >= wait.clamp(0.5, 1.0)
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
            // The key may have been meant to send a secret whose card has just gone.
            && !main.secrets.gone_under_hand()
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
    taken(app, event, tx) || keeps_window(app, event)
}

/// ⌘W closes a tab and never the window (`DesktopApplicationMenu.ts`), also where no tab may be
/// closed, as behind a dialog. Rune asks the window to close for one that nobody took, and
/// except on a Mac the app ends with it.
fn keeps_window(app: &App, event: &KeyEvent) -> bool {
    let Mods {
        cmd, shift, alt, ..
    } = event.mods;
    letter(event) == Some('w') && cmd && !shift && !alt && app.main().is_some()
}

fn taken(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    // A question has the keyboard to itself; the window keeps its zoom.
    if app.main().is_some_and(Main::is_questioned) {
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
        || crate::settings_page::key(app, event, tx)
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
        || composer::typed_beside(app, event, tx)
        || shortcuts::press(app, event, tx, false)
        || dictation_view::escape_away(app, event)
}

/// Escape closes what is open before it stops the turn: the message field's list, its put-away
/// messages, and in a narrow window the panel beside or over the conversation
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

#[cfg(test)]
mod tests {
    use super::settled;

    #[test]
    fn a_key_answers_after_a_double_click_and_after_a_second_at_most() {
        assert!(!settled(1.0, 1.4, 0.2));
        assert!(settled(1.0, 1.5, 0.2));
        assert!(!settled(1.0, 1.8, 0.9));
        // The slowest double click a system can be set to.
        assert!(settled(1.0, 2.0, 5.0));
    }
}
