//! The keys of the app: a key press goes through the server's bindings to a command
//! (`talia_native_client::shortcuts`), and the table here says what each command does. A key that
//! the user changes in the web app is therefore the app's at once.
//!
//! **Adding the function of a command** (tabs, files, side chats, find in the thread, …):
//! 1. take its name out of [`WAITING`];
//! 2. add one line to [`DONE`]: the name, where its keys work ([`Reach`]) and a function that does
//!    it. The function answers false when there is nothing to do now; the key then goes on to
//!    whoever else wants it.
//!
//! Do not read keys for a command anywhere else: what has no line here does nothing. A held key
//! does not repeat a command. A condition of a binding that [`Main::key_context`] does not fill in
//! is false.

use std::rc::Rc;

use rune::{Key, KeyEvent, Tx};
use serde_json::Value;
use talia_native_client::browser::Input;
use talia_native_client::preferences::Return;
use talia_native_client::shortcuts::{self, Context, Rule, Stroke};
use talia_native_client::tabs::Direction;
use talia_native_client::time::Millis;

use crate::app::browser::{ADDRESS, PAGE};
use crate::app::notices::Notice;
use crate::app::one_list::Go;
use crate::app::pages::Page;
use crate::app::right::Surface;
use crate::app::ways::Then;
use crate::app::{App, Main};
use crate::field::Menu;
use crate::{
    browse_view, composer, model_picker_view, navigate_view, palette_view, quotes_view,
    right_panel, tabs_view, terminal_view,
};

#[derive(Default)]
pub struct State {
    /// The rules in effect, with the server's list they were made from.
    rules: Option<(Value, Rc<[Rule]>)>,
}

/// Where the keys of a command work.
#[derive(Clone, Copy)]
enum Reach {
    /// On every screen, also the settings page.
    Everywhere,
    /// Wherever the list of threads is: not on the settings page, and not behind a dialog.
    List,
    /// On the open thread: also not while a page is in its place.
    Thread,
}

/// What a command does. False when there is nothing to do.
type Run = fn(&mut Main, &mut Tx) -> bool;

/// The commands this app has. `thread.jump.1` to `9` stand together as `thread.jump`.
const DONE: &[(&str, Reach, Run)] = &[
    // In the file that has the panel, or in the thread.
    ("chat.find", Reach::Thread, |main, tx| {
        browse_view::find_in_file(main, tx) || navigate_view::find_in_thread(main, tx)
    }),
    ("thread.copyReference", Reach::Thread, |main, tx| {
        let target = main.reference();
        if let Some(target) = &target {
            tx.copy(target.value.clone());
            main.copied_reference(target.done, &target.value);
        }
        target.is_some()
    }),
    // Bound while a part of an answer is selected.
    ("chat.citeSelection", Reach::Thread, |main, tx| {
        quotes_view::cite(main, tx);
        true
    }),
    ("chat.newLocal", Reach::List, |main, tx| {
        main.new_thread_here();
        composer::focus(main, tx);
        true
    }),
    ("chat.newWithoutProject", Reach::List, |main, tx| {
        let started = main.new_without_project();
        if started {
            composer::focus(main, tx);
        }
        started
    }),
    ("chat.new", Reach::List, |main, tx| {
        main.new_thread();
        composer::focus(main, tx);
        true
    }),
    ("composer.sendAndNewThread", Reach::Thread, |main, tx| {
        send_on(main, tx, Then::New)
    }),
    ("composer.sendAndNextThread", Reach::Thread, |main, tx| {
        send_on(main, tx, Then::Next)
    }),
    // Of a new thread: it starts, and the window goes on to another new one.
    ("composer.sendBackground", Reach::Thread, |main, tx| {
        send_on(main, tx, Then::New)
    }),
    ("composer.stash", Reach::Thread, |main, _| main.stash_key()),
    ("commandPalette.toggle", Reach::Everywhere, |_, _| false),
    ("diff.toggle", Reach::Thread, |main, _| {
        right_panel::toggle_diff(main);
        true
    }),
    ("editor.openFavorite", Reach::Thread, |main, _| {
        let there = main.preferred_editor().is_some();
        if there {
            main.open_folder(None);
        }
        there
    }),
    // A number's own line: [`Main::run_command`] takes it.
    ("modelPicker.jump", Reach::Thread, |_, _| false),
    ("modelPicker.nextProvider", Reach::Thread, |main, _| {
        step_models(main, true)
    }),
    ("modelPicker.previousProvider", Reach::Thread, |main, _| {
        step_models(main, false)
    }),
    ("modelPicker.toggle", Reach::Thread, |main, tx| {
        main.open_menu(Menu::Model);
        if main.menu() == Some(Menu::Model) {
            tx.focus_when_shown(model_picker_view::SEARCH, false);
        } else {
            composer::focus(main, tx);
        }
        true
    }),
    ("navigation.back", Reach::Everywhere, |main, _| {
        if main.settings_page().is_some() {
            main.close_settings();
            return true;
        }
        let there = main.can_go(true);
        if there {
            main.go(true);
        }
        there
    }),
    ("navigation.forward", Reach::Everywhere, |main, _| {
        let there = main.settings_page().is_none() && main.can_go(false);
        if there {
            main.go(false);
        }
        there
    }),
    ("filePicker.toggle", Reach::Thread, |main, tx| {
        browse_view::toggle_picker(main, tx);
        true
    }),
    // The preview's, while the page or its address has the keyboard. The web app has no find bar
    // for a page the server draws.
    ("preview.find", Reach::Thread, |main, _| {
        let there = main.shown_browser_tab().is_some();
        if there {
            main.notify(Notice::info("Find on page isn't available for this page"));
        }
        there
    }),
    ("preview.focusUrl", Reach::Thread, |main, tx| {
        let there = main.shown_browser_tab().is_some();
        if there {
            tx.focus(ADDRESS, true);
        }
        there
    }),
    ("preview.refresh", Reach::Thread, |main, _| {
        let there = main.shown_browser_tab().is_some();
        if there {
            main.tell_browser(&Input::Reload);
        }
        there
    }),
    ("preview.resetZoom", Reach::Thread, |main, _| {
        zoom(main, None)
    }),
    ("preview.zoomIn", Reach::Thread, |main, _| {
        zoom(main, Some(true))
    }),
    ("preview.zoomOut", Reach::Thread, |main, _| {
        zoom(main, Some(false))
    }),
    ("projectSearch.toggle", Reach::Thread, |main, tx| {
        browse_view::toggle_search(main, tx);
        true
    }),
    ("rightPanel.toggle", Reach::Thread, |main, tx| {
        right_panel::toggle(main, tx);
        true
    }),
    ("sidebar.toggle", Reach::Everywhere, |main, _| {
        main.sidebar_hidden = !main.sidebar_hidden;
        true
    }),
    ("layout.focusDown", Reach::List, |main, tx| {
        tabs_view::go(main, tx, Direction::Down)
    }),
    ("layout.focusLeft", Reach::List, |main, tx| {
        tabs_view::go(main, tx, Direction::Left)
    }),
    ("layout.focusRight", Reach::List, |main, tx| {
        tabs_view::go(main, tx, Direction::Right)
    }),
    ("layout.focusUp", Reach::List, |main, tx| {
        tabs_view::go(main, tx, Direction::Up)
    }),
    ("layout.splitDown", Reach::List, |main, tx| {
        tabs_view::split(main, tx, Direction::Down)
    }),
    ("layout.splitRight", Reach::List, |main, tx| {
        tabs_view::split(main, tx, Direction::Right)
    }),
    ("tab.close", Reach::List, tabs_view::close),
    ("tab.new", Reach::List, tabs_view::new),
    ("tab.next", Reach::List, |main, tx| {
        tabs_view::step(main, tx, false)
    }),
    ("tab.previous", Reach::List, |main, tx| {
        tabs_view::step(main, tx, true)
    }),
    // Closing asks first: it ends the shell.
    ("terminal.close", Reach::Thread, |main, _| {
        let terminal = matches!(main.surface(), Some(Surface::Terminal(_)));
        let open = main.surface().filter(|_| terminal).map(Surface::id);
        if let Some(id) = &open {
            main.close_surface(id);
        }
        open.is_some()
    }),
    ("terminal.new", Reach::Thread, |main, tx| {
        main.new_terminal();
        if let Some(Surface::Terminal(id)) = main.surface() {
            tx.focus(terminal_view::key(id), false);
        }
        true
    }),
    ("terminal.toggle", Reach::Thread, |main, tx| {
        if let Some(terminal) = main.toggle_terminal() {
            tx.focus(terminal_view::key(&terminal), false);
        }
        true
    }),
    ("thread.jump", Reach::List, |_, _| false),
    ("thread.next", Reach::List, |main, tx| step(main, tx, false)),
    ("thread.nextTurn", Reach::Thread, |main, tx| {
        navigate_view::turn(main, tx, true)
    }),
    ("thread.pin", Reach::Thread, |main, _| main.thread_key("p")),
    ("thread.previous", Reach::List, |main, tx| {
        step(main, tx, true)
    }),
    ("thread.previousTurn", Reach::Thread, |main, tx| {
        navigate_view::turn(main, tx, false)
    }),
    ("thread.settle", Reach::Thread, |main, _| {
        main.thread_key("s")
    }),
    ("usage.open", Reach::List, |_, _| false),
    ("view.reopenClosed", Reach::List, tabs_view::reopen),
];

/// The default commands whose function the app does not have. Their keys do nothing here.
pub const WAITING: &[&str] = &[
    "appearance.cycle",
    "composer.branch",
    "composer.decreaseEffort",
    "composer.dictation",
    "composer.effort",
    "composer.host",
    "composer.increaseEffort",
    "composer.mode",
    "composer.previousWorktree",
    "composer.sendAlternate",
    "composer.workspace",
    "layout.centerColumn",
    "layout.cycleColumnWidth",
    "layout.fill",
    "layout.focusFirstColumn",
    "layout.focusLastColumn",
    "layout.focusWorkspaceDown",
    "layout.focusWorkspaceUp",
    "layout.moveDown",
    "layout.moveLeft",
    "layout.moveRight",
    "layout.moveToWorkspaceDown",
    "layout.moveToWorkspaceUp",
    "layout.moveUp",
    "layout.moveWorkspaceDown",
    "layout.moveWorkspaceUp",
    "layout.overview",
    "layout.pullLeft",
    "layout.pullRight",
    "layout.shortcutSheet",
    "preview.toggle",
    "pullRequest.copyNumber",
    "pullRequests.toggle",
    "rightPanel.toggleMaximized",
    "terminal.next",
    "terminal.previous",
    "terminal.split",
    "terminal.splitVertical",
    "theme.select",
    "themeEditor.toggle",
    "thread.editQueuedMessage",
    "thread.steerQueuedMessage",
    "thread.stop",
    "thread.undo",
    "threadPanel.toggle",
    "usage.cost",
    "usage.limits",
    "usage.period.day",
    "usage.period.month",
    "usage.period.quarter",
    "usage.period.week",
    "usage.tokens",
    "workspace.focusNext",
    "workspace.focusPrevious",
];

fn zoom(main: &mut Main, inwards: Option<bool>) -> bool {
    let Some(tab) = main.shown_browser_tab().map(str::to_owned) else {
        return false;
    };
    main.browser_zoom(&tab, inwards);
    true
}

fn step(main: &mut Main, tx: &mut Tx, back: bool) -> bool {
    let went = main.step_thread(back);
    if went {
        composer::focus(main, tx);
    }
    went
}

fn step_models(main: &mut Main, next: bool) -> bool {
    let open = main.menu() == Some(Menu::Model);
    if open {
        main.step_model_tab(next);
    }
    open
}

/// Sends the message and goes where `then` says.
fn send_on(main: &mut Main, tx: &mut Tx, then: Then) -> bool {
    let queue = main.follow_up_queues(false);
    let taken = main.send_then(tx, queue, Some(then));
    if taken {
        composer::focus(main, tx);
    }
    taken
}

/// The name a command has in [`DONE`] and [`WAITING`], and its number: `thread.jump.3` is
/// `thread.jump` and 3.
fn numbered(command: &str) -> (&str, Option<usize>) {
    match command.rsplit_once('.') {
        Some((name, number)) => match number.parse() {
            Ok(number) => (name, Some(number)),
            Err(_) => (command, None),
        },
        None => (command, None),
    }
}

/// A key that went down. With `first` this is before whatever has the keyboard sees it, as the web
/// app's listeners are; without, it is what that has left. True when a command took it.
pub(crate) fn press(app: &mut App, event: &KeyEvent, tx: &mut Tx, first: bool) -> bool {
    let now = app.time();
    // Under a question about a thread of a server that is not shown, as under one of its own.
    if app
        .machines
        .parked_screens()
        .any(|main| main.asking_delete().is_some() || main.snooze_form().is_some())
    {
        return false;
    }
    let several = app.several_servers();
    let Some(main) = app.main_mut() else {
        return false;
    };
    let Some(command) = main.shortcut(event, tx) else {
        return false;
    };
    // While a terminal or a web page has the keyboard its keys are the program's, but for the
    // thread before and after and, as in the web app, the preview's own; what it leaves comes back
    // here. Escape is first for whatever is open.
    let in_program = tx
        .focused()
        .is_some_and(|key| key == PAGE || key.starts_with(&terminal_view::key("")));
    let kept = in_program
        && !matches!(command.as_str(), "thread.previous" | "thread.next")
        && !command.starts_with("preview.");
    if first && (kept || command == "thread.stop") {
        return false;
    }
    let (name, number) = numbered(&command);
    let to = match (name, number) {
        ("thread.next", None) => Some(Go::Next { back: false }),
        ("thread.previous", None) => Some(Go::Next { back: true }),
        ("thread.jump", Some(number)) => Some(Go::Number(number)),
        _ => None,
    };
    // With more than one server the list these go by is not one screen's.
    let Some(to) = to.filter(|_| several) else {
        return main.run_command(&command, now, tx);
    };
    if !main.reaches(name, Reach::List) {
        return false;
    }
    // A held key runs a command once.
    tx.key_repeat() || app.go_in_list(to, tx)
}

impl Main {
    /// The command of a key press.
    pub(crate) fn shortcut(&mut self, event: &KeyEvent, tx: &Tx) -> Option<String> {
        let name = name(&event.key)?;
        let code = tx.physical_key().map(|code| format!("{code:?}"));
        let mods = event.mods;
        let mac = cfg!(target_os = "macos");
        let stroke = Stroke {
            key: &name,
            code: code.as_deref(),
            base: tx.key_base(),
            // Off macOS Rune reports Control as `cmd` too.
            meta: mods.logo || mac && mods.cmd,
            ctrl: mods.ctrl || !mac && mods.cmd,
            shift: mods.shift,
            alt: mods.alt,
            alt_graph: tx.key_modifier_state().alt_graph(),
        };
        let context = self.key_context(tx, mac);
        let rules = self.rules();
        shortcuts::command(&rules, stroke, context).map(str::to_owned)
    }

    /// The rules in effect now.
    fn rules(&mut self) -> Rc<[Rule]> {
        let sent = &self.server_config().value()["keybindings"];
        if let Some((of, rules)) = &self.shortcuts.rules
            && of == sent
        {
            return rules.clone();
        }
        let sent = sent.clone();
        let rules: Rc<[Rule]> = shortcuts::rules(&sent).into();
        self.shortcuts.rules = Some((sent, rules.clone()));
        rules
    }

    fn key_context(&self, tx: &Tx, mac: bool) -> Context {
        let focused = tx.focused();
        let terminal = terminal_view::key("");
        Context {
            mac,
            terminal_focus: focused.is_some_and(|key| key.starts_with(&terminal)),
            editable_focus: tx.text_focused(),
            // The key of the element with the focus is the one inside the field.
            composer_focus: tx.focus_within(composer::FIELD),
            // The "Send shortcut" then moves the other ways of sending to Shift and Return.
            composer_requires_modifier: matches!(self.return_does(false, false), Return::Line),
            composer_empty: self.draft.text.is_empty()
                && self.pictures().is_empty()
                && self.files().is_empty(),
            turn_running: self.is_running(),
            draft_thread_route: self.new_draft().is_some(),
            model_picker_open: self.menu() == Some(Menu::Model),
            usage_page_open: self.page() == Some(Page::Usage),
            preview_focus: focused.is_some_and(|key| key == PAGE || key == ADDRESS),
            assistant_selection: self.citable().is_some(),
        }
    }

    /// Whether a command of this name and reach can be run where the app is.
    fn reaches(&self, name: &str, reach: Reach) -> bool {
        let palette = name == "commandPalette.toggle";
        // The palette has the keyboard to itself, and so have the dialogs.
        let asked = self.places.adding.is_some() || self.asking_delete().is_some();
        if self.palette().is_some() && !palette || palette && asked {
            return false;
        }
        let list = self.settings_page().is_none() && !asked;
        match reach {
            Reach::Everywhere => true,
            Reach::List => list,
            Reach::Thread => list && self.page().is_none(),
        }
    }

    /// Does what a command says. False when it has no function, or nothing to do here.
    pub fn run_command(&mut self, command: &str, now: Millis, tx: &mut Tx) -> bool {
        let (name, number) = numbered(command);
        let Some(&(_, reach, run)) = DONE.iter().find(|(of, ..)| *of == name) else {
            return false;
        };
        let palette = name == "commandPalette.toggle";
        if !self.reaches(name, reach) {
            return false;
        }
        // A held key runs a command once.
        if tx.key_repeat() {
            return true;
        }
        if palette {
            // One of these windows at a time.
            if self.picker().is_some() {
                self.close_picker();
            }
            if self.content_search().is_some() {
                self.close_content_search();
            }
            palette_view::toggle(self, now, tx);
            return true;
        }
        // It has to be told what time it is.
        if name == "usage.open" {
            self.open_usage(now);
            return true;
        }
        match number {
            Some(number) if name == "thread.jump" => {
                let went = self.jump_thread(number);
                if went {
                    composer::focus(self, tx);
                }
                went
            }
            Some(number) if name == "modelPicker.jump" => {
                let open = self.menu() == Some(Menu::Model);
                if open {
                    self.jump_model(number);
                    composer::focus(self, tx);
                }
                open
            }
            _ => run(self, tx),
        }
    }
}

/// A key as a browser names it.
fn name(key: &Key) -> Option<String> {
    Some(match key {
        Key::Text(typed) => typed.clone(),
        Key::Command(typed) => typed.to_string(),
        Key::Function(number) => format!("F{number}"),
        Key::Tab => "Tab".into(),
        Key::Enter => "Enter".into(),
        Key::Escape => "Escape".into(),
        Key::Backspace => "Backspace".into(),
        Key::Delete => "Delete".into(),
        Key::Left => "ArrowLeft".into(),
        Key::Right => "ArrowRight".into(),
        Key::Up => "ArrowUp".into(),
        Key::Down => "ArrowDown".into(),
        Key::Home => "Home".into(),
        Key::End => "End".into(),
        Key::PageUp => "PageUp".into(),
        Key::PageDown => "PageDown".into(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn every_default_command_is_done_or_waits_and_none_both() {
        let commands: BTreeSet<&str> = shortcuts::defaults()
            .iter()
            .map(|rule| numbered(&rule.command).0)
            .collect();
        let done: BTreeSet<&str> = DONE.iter().map(|(name, ..)| *name).collect();
        let waiting: BTreeSet<&str> = WAITING.iter().copied().collect();
        assert_eq!(
            done.intersection(&waiting).collect::<Vec<_>>(),
            [] as [&&str; 0]
        );
        let both: BTreeSet<&str> = done.union(&waiting).copied().collect();
        // The two turn commands have no key of their own; the user may give them one.
        let mut commands = commands;
        commands.extend(["thread.nextTurn", "thread.previousTurn"]);
        assert_eq!(both, commands);
        assert_eq!((done.len(), waiting.len()), (DONE.len(), WAITING.len()));
    }
}
