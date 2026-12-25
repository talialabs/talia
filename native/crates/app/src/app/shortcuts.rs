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

mod commands;
pub mod settings;

use std::rc::Rc;

use rune::{Key, KeyEvent, Mods, Tx, WakeKey};
use serde_json::Value;
use talia_native_client::browser::Input;
use talia_native_client::preferences::Return;
use talia_native_client::settings::Appearance;
use talia_native_client::shortcuts::{self, Context, Held, Rule, Stroke};
use talia_native_client::tabs::Direction;
use talia_native_client::time::Millis;

use crate::app::browser::{ADDRESS, PAGE};
use crate::app::comment_help::Field;
use crate::app::notices::Notice;
use crate::app::one_list::Go;
use crate::app::pages::Page;
use crate::app::pins;
use crate::app::right::Surface;
use crate::app::settings::Page as SettingsPage;
use crate::app::usage::Metric;
use crate::app::ways::Then;
use crate::app::{App, Main, Screen};
use crate::field::Menu;
use crate::front::Front;
use crate::{
    browse_view, browser_mark_view, composer, model_picker_view, navigate_view, palette_view,
    pane_view, quotes_view, sign_in_terminal_view, spread_view, surfaces, tabs_view, terminal_view,
};

#[derive(Default)]
pub struct State {
    /// The rules in effect, with the server's list they were made from.
    rules: Option<(Value, Rc<[Rule]>)>,
    /// When the key that runs now went down.
    now: Millis,
    /// The sheet of every shortcut is over the window.
    sheet: bool,
    /// The Keybindings page of the settings.
    settings: settings::State,
    /// The rules whose keys the menu bar shows.
    in_menu: Option<Rc<[Rule]>>,
    /// The bindings of this computer's server, where this one is another: keys are the same
    /// whatever is open, as in the web app, whose are its primary environment's.
    followed: Option<Rc<Value>>,
}

/// The end of the wait before the rows show the keys that open them.
const HINTS: WakeKey = WakeKey::new(130);
/// `THREAD_JUMP_HINT_SHOW_DELAY_MS`: a shortcut that is typed quickly shows nothing.
const HINTS_AFTER: Millis = 200;

struct Hints {
    /// Of `thread.jump.1` to `9`.
    keys: Vec<Option<String>>,
    due: Millis,
    shown: bool,
}

/// The keys that open the rows, while the modifiers of `thread.jump` are held. They are the
/// app's and not a screen's: a jump can show another server.
#[derive(Default)]
pub struct JumpKeys(Option<Hints>);

impl App {
    /// The sheet of every shortcut, for a picture.
    pub(crate) fn sheet_for_picture(&mut self) {
        if let Some(main) = self.main_mut() {
            main.shortcuts.sheet = true;
        }
    }

    /// The modifiers held changed. Those of a `thread.jump` command, held unchanged for a
    /// moment, show on each row the keys that open it (`useThreadJumpHintsVisible`).
    pub fn hold_modifiers(&mut self, mods: Mods, tx: &mut Tx) {
        let now = self.time();
        let mac = cfg!(target_os = "macos");
        // Off macOS Rune reports Control as `cmd` too.
        let held = Held {
            meta: mods.logo || mac && mods.cmd,
            ctrl: mods.ctrl || !mac && mods.cmd,
            shift: mods.shift,
            alt: mods.alt,
        };
        let keys = self.main_mut().and_then(|main| {
            let context = main.key_context(tx, mac);
            shortcuts::jump_hints(&main.rules(), context, held)
        });
        self.jump_keys.0 = keys.map(|keys| {
            let due = now + HINTS_AFTER;
            tx.wake_at_unix_key(HINTS, due);
            Hints {
                keys,
                due,
                shown: false,
            }
        });
    }

    /// Shows the keys once their modifiers were held long enough. True when that is now.
    pub fn hints_due(&mut self, now: Millis) -> bool {
        match &mut self.jump_keys.0 {
            Some(hints) if !hints.shown && hints.due <= now => {
                hints.shown = true;
                true
            }
            _ => false,
        }
    }

    /// The window is left: a key let go elsewhere is not heard of here.
    pub(crate) fn drop_hints(&mut self) {
        self.jump_keys.0 = None;
    }

    /// The keys as they are shown once ⌘ or Control was held, for a picture.
    pub(crate) fn show_jump_hints(&mut self) {
        let mac = cfg!(target_os = "macos");
        let held = Held {
            meta: mac,
            ctrl: !mac,
            ..Held::default()
        };
        let context = Context {
            mac,
            ..Context::default()
        };
        let keys = self
            .main_mut()
            .and_then(|main| shortcuts::jump_hints(&main.rules(), context, held));
        self.jump_keys.0 = keys.map(|keys| Hints {
            keys,
            due: 0,
            shown: true,
        });
    }

    /// The keys of `thread.jump.1` to `9`, while they are shown.
    pub(super) fn shown_jump_keys(&self) -> Option<&[Option<String>]> {
        let hints = self.jump_keys.0.as_ref().filter(|hints| hints.shown)?;
        Some(&hints.keys)
    }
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

/// The commands this app has. `thread.jump.1` to `9` stand together as `thread.jump`, and so do
/// those of `modelPicker.jump`.
const DONE: &[(&str, Reach, Run)] = &[
    // Done in [`press`]: the appearance is the whole app's.
    ("appearance.cycle", Reach::Everywhere, |_, _| false),
    // In the file that has the panel, or in the thread.
    ("chat.find", Reach::Thread, |main, tx| {
        browse_view::find_in_file(main, tx) || navigate_view::find_in_thread(main, tx)
    }),
    ("thread.copyReference", Reach::Thread, |main, tx| {
        // The page of pull requests copies the one that stands beside its list.
        let target = main.pull_beside_reference().or_else(|| main.reference());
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
    ("chat.new", Reach::List, new_thread),
    ("chat.newLocal", Reach::List, |main, tx| {
        main.new_thread_here();
        composer::focus(main, tx);
        true
    }),
    (
        "chat.newWithoutProject",
        Reach::List,
        commands::new_without_project,
    ),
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
    // In another field, such as a file's editor, ⌘S is that field's, and the message stays.
    ("composer.stash", Reach::Thread, |main, tx| {
        let elsewhere = tx.text_focused() && !tx.focus_within(composer::FIELD);
        !elsewhere && main.stash_key()
    }),
    ("commandPalette.toggle", Reach::Everywhere, |_, _| false),
    // Done in [`press`]: which machines have the project is the whole app's.
    ("composer.cycleHost", Reach::Thread, |_, _| false),
    ("composer.host", Reach::Thread, |_, _| false),
    ("composer.dictation", Reach::Thread, |main, _| {
        main.dictation_by_key()
    }),
    // Its own keys close it: [`press`].
    ("layout.shortcutSheet", Reach::List, |main, _| {
        main.shortcuts.sheet = true;
        true
    }),
    ("theme.select", Reach::Everywhere, |main, tx| {
        palette_view::open_themes(main, main.shortcuts.now, tx);
        true
    }),
    // Done in [`press`]: the editor is the whole app's.
    ("themeEditor.toggle", Reach::Everywhere, |_, _| false),
    ("layout.moveLeft", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.moveLeft")
    }),
    ("layout.moveRight", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.moveRight")
    }),
    ("layout.moveUp", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.moveUp")
    }),
    ("layout.moveDown", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.moveDown")
    }),
    ("layout.focusFirstColumn", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.focusFirstColumn")
    }),
    ("layout.focusLastColumn", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.focusLastColumn")
    }),
    ("layout.cycleColumnWidth", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.cycleColumnWidth")
    }),
    ("layout.pullLeft", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.pullLeft")
    }),
    ("layout.pullRight", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.pullRight")
    }),
    ("workspace.focusNext", Reach::List, |main, tx| {
        main.focus_area(false, tx)
    }),
    ("workspace.focusPrevious", Reach::List, |main, tx| {
        main.focus_area(true, tx)
    }),
    ("composer.branch", Reach::Thread, |main, tx| {
        commands::keyboard_in(commands::branch_menu(main), main, tx)
    }),
    ("composer.decreaseEffort", Reach::Thread, |main, _| {
        commands::step_effort(main, true)
    }),
    ("composer.effort", Reach::Thread, |main, tx| {
        commands::keyboard_in(commands::effort_menu(main), main, tx)
    }),
    ("composer.increaseEffort", Reach::Thread, |main, _| {
        commands::step_effort(main, false)
    }),
    ("composer.mode", Reach::Thread, |main, tx| {
        commands::keyboard_in(commands::access_menu(main), main, tx)
    }),
    ("composer.previousWorktree", Reach::Thread, |main, _| {
        commands::previous_worktree(main)
    }),
    (
        "composer.sendAlternate",
        Reach::Thread,
        commands::send_alternate,
    ),
    ("composer.workspace", Reach::Thread, |main, tx| {
        commands::keyboard_in(commands::workspace_menu(main), main, tx)
    }),
    ("diff.toggle", Reach::Thread, |main, tx| {
        surfaces::toggle_diff(main, tx);
        true
    }),
    ("git.commitPush", Reach::Thread, |main, _| {
        main.commit_push_by_key()
    }),
    ("editor.openFavorite", Reach::Thread, |main, _| {
        let there = main.folder_preferred().is_some();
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
        if !commands::model_menu(main) {
            return false;
        }
        if main.menu() == Some(Menu::Model) {
            pane_view::focus(main, tx, model_picker_view::SEARCH);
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
    ("preview.toggle", Reach::Thread, surfaces::toggle_preview),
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
        let there = matches!(main.surface(), Some(Surface::Browser(_)));
        if there {
            pane_view::focus(main, tx, ADDRESS);
        }
        there
    }),
    ("preview.refresh", Reach::Thread, |main, _| {
        let there = main.shown_browser_tab().is_some();
        if there && matches!(main.surface(), Some(Surface::File(_))) {
            // Its address may be at its end: a new one, not the old one again.
            main.draw_file_page_again();
        } else if there {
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
    // Also on the pull requests' page.
    (
        "pullRequest.copyNumber",
        Reach::List,
        commands::copy_pull_number,
    ),
    (
        "pullRequests.toggle",
        Reach::Thread,
        surfaces::toggle_linked,
    ),
    ("rightPanel.toggle", Reach::Thread, |main, tx| {
        surfaces::toggle(main, tx);
        true
    }),
    (
        "rightPanel.toggleMaximized",
        Reach::Thread,
        surfaces::toggle_fill,
    ),
    ("sidebar.toggle", Reach::Everywhere, |main, tx| {
        main.sidebar_hidden = !main.sidebar_hidden;
        main.move_panels(tx);
        true
    }),
    ("layout.fill", Reach::List, tabs_view::fill),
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
    ("terminal.close", Reach::Thread, |main, tx| {
        let terminal = main.shown_terminal();
        if let Some(terminal) = &terminal {
            main.close_terminal(terminal);
            composer::focus(main, tx);
        }
        terminal.is_some()
    }),
    ("terminal.new", Reach::Thread, |main, tx| {
        main.new_terminal();
        composer::focus(main, tx);
        true
    }),
    ("terminal.next", Reach::Thread, |main, tx| {
        commands::step_terminal(main, tx, false)
    }),
    ("terminal.previous", Reach::Thread, |main, tx| {
        commands::step_terminal(main, tx, true)
    }),
    ("terminal.split", Reach::Thread, |main, tx| {
        split(main, tx, false)
    }),
    ("terminal.splitVertical", Reach::Thread, |main, tx| {
        split(main, tx, true)
    }),
    ("terminal.toggle", Reach::Thread, |main, tx| {
        if main.toggle_terminal() {
            composer::focus(main, tx);
        }
        true
    }),
    ("thread.editQueuedMessage", Reach::Thread, |main, _| {
        commands::edit_queued(main)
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
    ("thread.steerQueuedMessage", Reach::Thread, |main, _| {
        commands::steer_queued(main)
    }),
    ("thread.stop", Reach::Thread, |main, _| commands::stop(main)),
    ("threadPanel.toggle", Reach::Thread, |main, tx| {
        main.move_panels(tx);
        commands::toggle_details(main)
    }),
    ("usage.cost", Reach::List, |main, tx| {
        commands::usage_metric(main, tx, Metric::Cost)
    }),
    ("usage.limits", Reach::List, |main, tx| {
        commands::usage_metric(main, tx, Metric::Limits)
    }),
    ("usage.open", Reach::List, |main, _| {
        main.open_usage(main.shortcuts.now);
        true
    }),
    ("usage.period.day", Reach::List, |main, _| {
        commands::usage_days(main, 1)
    }),
    ("usage.period.month", Reach::List, |main, _| {
        commands::usage_days(main, 30)
    }),
    ("usage.period.quarter", Reach::List, |main, _| {
        commands::usage_days(main, 90)
    }),
    ("rightPanel.close", Reach::Thread, |main, _| {
        commands::close_panel_tab(main)
    }),
    ("thread.regenerateTitle", Reach::Thread, |main, _| {
        commands::regenerate_title(main)
    }),
    ("thread.toggleRead", Reach::Thread, |main, _| {
        commands::toggle_read(main)
    }),
    // Done in [`press`]: the list is of every server's threads.
    ("thread.recent.next", Reach::Everywhere, |_, _| false),
    ("thread.recent.previous", Reach::Everywhere, |_, _| false),
    ("thread.undo", Reach::List, |main, _| {
        main.undo_last_thread_action()
    }),
    ("usage.period.week", Reach::List, |main, _| {
        commands::usage_days(main, 7)
    }),
    ("usage.tokens", Reach::List, |main, tx| {
        commands::usage_metric(main, tx, Metric::Tokens)
    }),
    ("view.reopenClosed", Reach::List, tabs_view::reopen),
];

/// The default commands whose function the app does not have. Their keys do nothing here.
pub const WAITING: &[&str] = &[
    // A thread's own window is a Labs feature of the web app, off unless asked for.
    "thread.popout",
    // The web app's scrolling workspaces are a Labs feature that this app does not have: the
    // Keybindings page leaves their commands out, as the web app does with it off.
    "layout.centerColumn",
    "layout.focusWorkspaceDown",
    "layout.focusWorkspaceUp",
    "layout.moveToWorkspaceDown",
    "layout.moveToWorkspaceUp",
    "layout.moveWorkspaceDown",
    "layout.moveWorkspaceUp",
    "layout.overview",
];

/// Runs a layout command, and the keyboard goes where the pane went.
fn laid_out(main: &mut Main, tx: &mut Tx, command: &str) -> bool {
    let done = main.lay_out(command);
    if done {
        tabs_view::focus(main, tx);
    }
    done
}

/// A key came up: what a command does while its keys are held ends.
pub(crate) fn release(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.dictation_key_up(name(&event.key).as_deref(), now);
    }
    false
}

/// What the web app does not do while a menu or a list is open (`useThreadLifecycle.tsx`, and
/// `isBlockedByOpenLayer` in `useChatShortcuts.ts`). Every other command acts beside one.
pub const WAITS_FOR_LISTS: [&str; 10] = [
    "thread.settle",
    "thread.pin",
    "thread.toggleRead",
    "thread.regenerateTitle",
    "tab.close",
    "tab.new",
    "rightPanel.close",
    "rightPanel.toggle",
    "rightPanel.toggleMaximized",
    "terminal.toggle",
];

/// The commands of what a pane shows instead of a conversation.
fn of_surface(name: &str) -> bool {
    name.starts_with("terminal.")
        || name == "chat.find"
        || name == "rightPanel.close"
        || name.starts_with("preview.") && name != "preview.toggle"
}

fn split(main: &mut Main, tx: &mut Tx, vertical: bool) -> bool {
    if main.split_terminal(vertical).is_some() {
        composer::focus(main, tx);
    }
    // Also at the limit the keys are the app's, as in the web app.
    main.held_terminal().is_some()
}

fn new_thread(main: &mut Main, tx: &mut Tx) -> bool {
    main.new_thread();
    composer::focus(main, tx);
    true
}

/// `appearance.cycle`, in the web app's order.
fn cycle_appearance(app: &mut App) -> bool {
    let (next, name) = match app.appearance() {
        Appearance::System => (Appearance::Light, "Light"),
        Appearance::Light if !app.black_chrome() => (Appearance::Light, "Black chrome"),
        Appearance::Light => (Appearance::Dark, "Dark"),
        Appearance::Dark => (Appearance::System, "System"),
    };
    if name == "Black chrome" {
        app.set_black_chrome();
    } else {
        app.set_appearance(next);
    }
    if let Some(main) = app.main_mut() {
        main.notify(Notice::success(format!("Appearance: {name}")).lasting(1500));
    }
    true
}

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
    if main.holds_linked() {
        return true;
    }
    let queue = main.follow_up_queues(false);
    let taken = main.send_then(tx, queue, Some(then));
    if taken {
        composer::focus(main, tx);
    }
    taken
}

/// The commands that act on the thread or on the list, which nothing runs behind a dialog.
pub fn behind_a_dialog() -> impl Iterator<Item = &'static str> {
    let reached = DONE
        .iter()
        .filter(|(_, reach, _)| !matches!(reach, Reach::Everywhere));
    reached.map(|(name, ..)| *name)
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
    // Under a question no command runs, whichever server it is about.
    if app.main().is_some_and(Main::is_questioned) {
        return false;
    }
    // While the list of recent threads is open, every key is its own.
    if app.switcher_open() {
        app.recent_key(event, tx);
        return true;
    }
    let several = app.several_servers();
    let records = first && app.recording(tx).is_some();
    // A new "Undo" has `mod+z` also in a text field. A hidden list does not show it.
    let claimed = app.main().is_some_and(|main| !main.welcome_shown())
        && (app
            .main()
            .is_some_and(|main| !main.sidebar_hidden && main.undo_claims_key())
            || app.machines.parked_screens().any(Main::undo_claims_key));
    if first && claimed && !matches!(event.key, Key::Modifier { .. }) {
        let Some(main) = app.main_mut() else {
            return false;
        };
        if records {
        } else if main.shortcut_of(event, tx, true).as_deref() == Some("thread.undo") {
            let free = main.reaches("thread.undo", Reach::List) && main.menu() != Some(Menu::Model);
            if free && (tx.key_repeat() || app.undo_newest()) {
                return true;
            }
        } else {
            app.release_undo_keys();
        }
    }
    let by_list = several || app.lists_groups() || app.lists_folders();
    // Behind the welcome no command runs: nothing of what it would change is seen.
    if app.main().is_none_or(Main::welcome_shown) {
        return false;
    }
    // A key that is being recorded is nothing else.
    if records {
        if tx.key_repeat() {
            return true;
        }
        if let Some(name) = name(&event.key) {
            let code = tx.physical_key().map(|code| format!("{code:?}"));
            let stroke = stroke(&name, code.as_deref(), event, tx);
            if let Some(main) = app.recording(tx) {
                main.record_key(stroke);
            }
        }
        return true;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    let command = main.shortcut(event, tx);
    // The sheet of shortcuts is a dialog: its own keys close it, and no other command runs.
    if main.shortcuts.sheet {
        // Escape is the sheet's also where a binding has it, as `thread.stop` does.
        let escape = event.key == Key::Escape;
        let chord = command.as_deref() == Some("layout.shortcutSheet");
        if (escape || chord) && !tx.key_repeat() {
            main.close_shortcut_sheet();
        }
        return escape || command.is_some();
    }
    let Some(command) = command else {
        return false;
    };
    // "Leave Escape to dictation while it runs": the recording that is off the screen is dropped
    // by the key, and no turn is stopped by it.
    if command == "thread.stop" && event.key == Key::Escape && main.escape_drops_dictation() {
        return false;
    }
    // Nor the turn of the thread that came in the place of the one the key was meant for, and
    // nothing that waits there is sent by it.
    let acts = matches!(&*command, "thread.stop" | "thread.steerQueuedMessage");
    if acts && main.meant_for_gone() {
        return false;
    }
    // While a terminal or a web page has the keyboard its keys are the program's, but for those
    // the web app takes there; what the program leaves comes back here. Escape is first for
    // whatever is open.
    let kept = tx.focused().is_some_and(|key| {
        let terminal = key.starts_with(&terminal_view::key(""));
        let program = terminal || key == PAGE || key == sign_in_terminal_view::KEY;
        // While an annotation is up the dictation keys are its own, not the page's.
        let annotation =
            key == PAGE && command == "composer.dictation" && main.mark_field_at().is_some();
        program && !annotation && !taken_from_program(&command, terminal)
    });
    if first && (kept || command == "thread.stop") {
        return false;
    }
    if command == "appearance.cycle" {
        return tx.key_repeat() || cycle_appearance(app);
    }
    if command == "chat.new" && main.reaches(&command, Reach::List) {
        if !tx.key_repeat() {
            app.new_thread_asked(tx);
        }
        return true;
    }
    if command == "themeEditor.toggle" {
        if !tx.key_repeat() {
            app.toggle_theme_editor();
        }
        return true;
    }
    let (name, number) = numbered(&command);
    if matches!(name, "thread.recent.next" | "thread.recent.previous") {
        // Not over the palette or a dialog.
        let asked = main.palette().is_some() || main.front.get() != Front::Nothing;
        if !asked && !tx.key_repeat() {
            app.recent_threads(name == "thread.recent.previous", event, tx);
        }
        return !asked;
    }
    if name == "thread.pin" && app.pin_highlighted_machine(tx) {
        return true;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    if matches!(name, "composer.host" | "composer.cycleHost") {
        return host_key(app, name, tx);
    }
    if name == "composer.dictation" {
        // What the keys begin ends when they are let go, if they were held.
        let before = main.recordings_begun();
        let taken = main.dictate_into_annotation(tx) || main.run_command(&command, now, tx);
        if main.recordings_begun() != before {
            main.hold_dictation_keys(self::name(&event.key), event.mods, now);
        }
        return taken;
    }
    if name == "thread.undo" && several {
        return main.reaches(name, Reach::List) && (tx.key_repeat() || app.undo_newest());
    }
    let to = match (name, number) {
        ("thread.next", None) => Some(Go::Next { back: false }),
        ("thread.previous", None) => Some(Go::Next { back: true }),
        ("thread.jump", Some(number)) => Some(Go::Number(number)),
        _ => None,
    };
    // With more than one server, or with groups, the list these go by is not the screen's rows as
    // they come.
    let Some(to) = to.filter(|_| by_list) else {
        let ran = main.run_command(&command, now, tx);
        // A send by a command of the field is looked at in the same press, as Return is.
        if name.starts_with("composer.") {
            app.spread_tick(tx);
        }
        app.window_asks(tx);
        return ran;
    };
    if !main.reaches(name, Reach::List) {
        return false;
    }
    // A held key runs a command once.
    tx.key_repeat() || app.go_in_list(to, tx)
}

/// `composer.host` opens the list of machines of a new thread, `composer.cycleHost` takes the next
/// of them. Nothing where the project is on one machine only.
fn host_key(app: &mut App, name: &str, tx: &mut Tx) -> bool {
    let main = app.main();
    if !main.is_some_and(|main| main.reaches(name, Reach::Thread)) {
        return false;
    }
    let facts = app.spread_facts();
    let Some(facts) = facts.filter(|facts| facts.machines.len() > 1) else {
        return false;
    };
    if tx.key_repeat() {
        return true;
    }
    if name == "composer.host" {
        if let Some(main) = app.main_mut() {
            main.open_machine_menu();
        }
        spread_view::focus(app, tx, true);
        app.spread_tick(tx);
        return true;
    }
    let pinned = app.main().map(Main::pinned_machines).unwrap_or_default();
    let ids = { facts.machines.iter() }.map(|one| one.environment.as_str());
    let current = { facts.machines.iter() }.find(|one| one.current);
    let current = current.map(|one| one.environment.as_str());
    if let Some(next) = pins::next_shown(ids.collect(), &pinned, current) {
        app.choose_machine(next, tx);
    }
    true
}

/// The commands that work while a program has the keyboard: a web page, or a `terminal`, which
/// gives up those of `handleBeforeKey` (`ThreadTerminalDrawer.tsx`).
fn taken_from_program(command: &str, terminal: bool) -> bool {
    matches!(
        command,
        "thread.previous" | "thread.next" | "rightPanel.toggleMaximized"
    ) || command.starts_with("preview.")
        || terminal
            && (command == "diff.toggle"
                || command.starts_with("terminal.")
                || command.starts_with("thread.jump."))
}

impl App {
    /// The server whose page of the settings is waiting for the keys of a binding.
    pub(crate) fn recording(&mut self, tx: &Tx) -> Option<&mut Main> {
        let main = self.main()?;
        if main.settings_page() != Some(SettingsPage::Keybindings)
            || tx.focused() != Some(settings::CAPTURE)
        {
            return None;
        }
        let subject = match main.settings_about().map(str::to_owned) {
            Some(machine) => self.server_mut(&machine),
            None => self.main_mut(),
        };
        subject.filter(|main| main.binding_edit().is_some_and(|edit| edit.recording))
    }
}

impl Main {
    /// On the page or in the annotation's panel over it, the dictation keys are the annotation's,
    /// as in the web app, and the keyboard goes to the comment. Asked of the pane that has the
    /// keyboard: a command of a thread goes to the conversation's pane, which has no page.
    fn dictate_into_annotation(&mut self, tx: &mut Tx) -> bool {
        if !tx.focus_within(PAGE) || self.mark_field_at().is_none() {
            return false;
        }
        tx.focus_in(self.pane_key(), browser_mark_view::FIELD, false);
        self.press_field_dictation(Field::Mark);
        true
    }

    /// The sheet of every shortcut is over the window.
    sheet: bool,
    /// The Keybindings page of the settings.
    settings: settings::State,
    /// The rules whose keys the menu bar shows.
    in_menu: Option<Rc<[Rule]>>,
    /// The bindings of this computer's server, where this one is another: keys are the same
    /// whatever is open, as in the web app, whose are its primary environment's.
    followed: Option<Rc<Value>>,
}

/// The end of the wait before the rows show the keys that open them.
const HINTS: WakeKey = WakeKey::new(130);
/// `THREAD_JUMP_HINT_SHOW_DELAY_MS`: a shortcut that is typed quickly shows nothing.
const HINTS_AFTER: Millis = 200;

struct Hints {
    /// Of `thread.jump.1` to `9`.
    keys: Vec<Option<String>>,
    due: Millis,
    shown: bool,
}

/// The keys that open the rows, while the modifiers of `thread.jump` are held. They are the
/// app's and not a screen's: a jump can show another server.
#[derive(Default)]
pub struct JumpKeys(Option<Hints>);

impl App {
    /// The sheet of every shortcut, for a picture.
    pub(crate) fn sheet_for_picture(&mut self) {
        if let Some(main) = self.main_mut() {
            main.shortcuts.sheet = true;
        }
    }

    /// The modifiers held changed. Those of a `thread.jump` command, held unchanged for a
    /// moment, show on each row the keys that open it (`useThreadJumpHintsVisible`).
    pub fn hold_modifiers(&mut self, mods: Mods, tx: &mut Tx) {
        let now = self.time();
        let mac = cfg!(target_os = "macos");
        // Off macOS Rune reports Control as `cmd` too.
        let held = Held {
            meta: mods.logo || mac && mods.cmd,
            ctrl: mods.ctrl || !mac && mods.cmd,
            shift: mods.shift,
            alt: mods.alt,
        };
        let keys = self.main_mut().and_then(|main| {
            let context = main.key_context(tx, mac);
            shortcuts::jump_hints(&main.rules(), context, held)
        });
        self.jump_keys.0 = keys.map(|keys| {
            let due = now + HINTS_AFTER;
            tx.wake_at_unix_key(HINTS, due);
            Hints {
                keys,
                due,
                shown: false,
            }
        });
    }

    /// Shows the keys once their modifiers were held long enough. True when that is now.
    pub fn hints_due(&mut self, now: Millis) -> bool {
        match &mut self.jump_keys.0 {
            Some(hints) if !hints.shown && hints.due <= now => {
                hints.shown = true;
                true
            }
            _ => false,
        }
    }

    /// The window is left: a key let go elsewhere is not heard of here.
    pub(crate) fn drop_hints(&mut self) {
        self.jump_keys.0 = None;
    }

    /// The keys as they are shown once ⌘ or Control was held, for a picture.
    pub(crate) fn show_jump_hints(&mut self) {
        let mac = cfg!(target_os = "macos");
        let held = Held {
            meta: mac,
            ctrl: !mac,
            ..Held::default()
        };
        let context = Context {
            mac,
            ..Context::default()
        };
        let keys = self
            .main_mut()
            .and_then(|main| shortcuts::jump_hints(&main.rules(), context, held));
        self.jump_keys.0 = keys.map(|keys| Hints {
            keys,
            due: 0,
            shown: true,
        });
    }

    /// The keys of `thread.jump.1` to `9`, while they are shown.
    pub(super) fn shown_jump_keys(&self) -> Option<&[Option<String>]> {
        let hints = self.jump_keys.0.as_ref().filter(|hints| hints.shown)?;
        Some(&hints.keys)
    }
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

/// The commands this app has. `thread.jump.1` to `9` stand together as `thread.jump`, and so do
/// those of `modelPicker.jump`.
const DONE: &[(&str, Reach, Run)] = &[
    // Done in [`press`]: the appearance is the whole app's.
    ("appearance.cycle", Reach::Everywhere, |_, _| false),
    // In the file that has the panel, or in the thread.
    ("chat.find", Reach::Thread, |main, tx| {
        browse_view::find_in_file(main, tx) || navigate_view::find_in_thread(main, tx)
    }),
    ("thread.copyReference", Reach::Thread, |main, tx| {
        // The page of pull requests copies the one that stands beside its list.
        let target = main.pull_beside_reference().or_else(|| main.reference());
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
    ("chat.new", Reach::List, new_thread),
    ("chat.newLocal", Reach::List, |main, tx| {
        main.new_thread_here();
        composer::focus(main, tx);
        true
    }),
    (
        "chat.newWithoutProject",
        Reach::List,
        commands::new_without_project,
    ),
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
    // In another field, such as a file's editor, ⌘S is that field's, and the message stays.
    ("composer.stash", Reach::Thread, |main, tx| {
        let elsewhere = tx.text_focused() && !tx.focus_within(composer::FIELD);
        !elsewhere && main.stash_key()
    }),
    ("commandPalette.toggle", Reach::Everywhere, |_, _| false),
    // Done in [`press`]: which machines have the project is the whole app's.
    ("composer.cycleHost", Reach::Thread, |_, _| false),
    ("composer.host", Reach::Thread, |_, _| false),
    ("composer.dictation", Reach::Thread, |main, _| {
        main.dictation_by_key()
    }),
    // Its own keys close it: [`press`].
    ("layout.shortcutSheet", Reach::List, |main, _| {
        main.shortcuts.sheet = true;
        true
    }),
    ("theme.select", Reach::Everywhere, |main, tx| {
        palette_view::open_themes(main, main.shortcuts.now, tx);
        true
    }),
    // Done in [`press`]: the editor is the whole app's.
    ("themeEditor.toggle", Reach::Everywhere, |_, _| false),
    ("layout.moveLeft", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.moveLeft")
    }),
    ("layout.moveRight", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.moveRight")
    }),
    ("layout.moveUp", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.moveUp")
    }),
    ("layout.moveDown", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.moveDown")
    }),
    ("layout.focusFirstColumn", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.focusFirstColumn")
    }),
    ("layout.focusLastColumn", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.focusLastColumn")
    }),
    ("layout.cycleColumnWidth", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.cycleColumnWidth")
    }),
    ("layout.pullLeft", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.pullLeft")
    }),
    ("layout.pullRight", Reach::List, |main, tx| {
        laid_out(main, tx, "layout.pullRight")
    }),
    ("workspace.focusNext", Reach::List, |main, tx| {
        main.focus_area(false, tx)
    }),
    ("workspace.focusPrevious", Reach::List, |main, tx| {
        main.focus_area(true, tx)
    }),
    ("composer.branch", Reach::Thread, |main, tx| {
        commands::keyboard_in(commands::branch_menu(main), main, tx)
    }),
    ("composer.decreaseEffort", Reach::Thread, |main, _| {
        commands::step_effort(main, true)
    }),
    ("composer.effort", Reach::Thread, |main, tx| {
        commands::keyboard_in(commands::effort_menu(main), main, tx)
    }),
    ("composer.increaseEffort", Reach::Thread, |main, _| {
        commands::step_effort(main, false)
    }),
    ("composer.mode", Reach::Thread, |main, tx| {
        commands::keyboard_in(commands::access_menu(main), main, tx)
    }),
    ("composer.previousWorktree", Reach::Thread, |main, _| {
        commands::previous_worktree(main)
    }),
    (
        "composer.sendAlternate",
        Reach::Thread,
        commands::send_alternate,
    ),
    ("composer.workspace", Reach::Thread, |main, tx| {
        commands::keyboard_in(commands::workspace_menu(main), main, tx)
    }),
    ("diff.toggle", Reach::Thread, |main, tx| {
        surfaces::toggle_diff(main, tx);
        true
    }),
    ("git.commitPush", Reach::Thread, |main, _| {
        main.commit_push_by_key()
    }),
    ("editor.openFavorite", Reach::Thread, |main, _| {
        let there = main.folder_preferred().is_some();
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
        if !commands::model_menu(main) {
            return false;
        }
        if main.menu() == Some(Menu::Model) {
            pane_view::focus(main, tx, model_picker_view::SEARCH);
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
    ("preview.toggle", Reach::Thread, surfaces::toggle_preview),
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
        let there = matches!(main.surface(), Some(Surface::Browser(_)));
        if there {
            pane_view::focus(main, tx, ADDRESS);
        }
        there
    }),
    ("preview.refresh", Reach::Thread, |main, _| {
        let there = main.shown_browser_tab().is_some();
        if there && matches!(main.surface(), Some(Surface::File(_))) {
            // Its address may be at its end: a new one, not the old one again.
            main.draw_file_page_again();
        } else if there {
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
    // Also on the pull requests' page.
    (
        "pullRequest.copyNumber",
        Reach::List,
        commands::copy_pull_number,
    ),
    (
        "pullRequests.toggle",
        Reach::Thread,
        surfaces::toggle_linked,
    ),
    ("rightPanel.toggle", Reach::Thread, |main, tx| {
        surfaces::toggle(main, tx);
        true
    }),
    (
        "rightPanel.toggleMaximized",
        Reach::Thread,
        surfaces::toggle_fill,
    ),
    ("sidebar.toggle", Reach::Everywhere, |main, tx| {
        main.sidebar_hidden = !main.sidebar_hidden;
        main.move_panels(tx);
        true
    }),
    ("layout.fill", Reach::List, tabs_view::fill),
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
    ("terminal.close", Reach::Thread, |main, tx| {
        let terminal = main.shown_terminal();
        if let Some(terminal) = &terminal {
            main.close_terminal(terminal);
            composer::focus(main, tx);
        }
        terminal.is_some()
    }),
    ("terminal.new", Reach::Thread, |main, tx| {
        main.new_terminal();
        composer::focus(main, tx);
        true
    }),
    ("terminal.next", Reach::Thread, |main, tx| {
        commands::step_terminal(main, tx, false)
    }),
    ("terminal.previous", Reach::Thread, |main, tx| {
        commands::step_terminal(main, tx, true)
    }),
    ("terminal.split", Reach::Thread, |main, tx| {
        split(main, tx, false)
    }),
    ("terminal.splitVertical", Reach::Thread, |main, tx| {
        split(main, tx, true)
    }),
    ("terminal.toggle", Reach::Thread, |main, tx| {
        if main.toggle_terminal() {
            composer::focus(main, tx);
        }
        true
    }),
    ("thread.editQueuedMessage", Reach::Thread, |main, _| {
        commands::edit_queued(main)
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
    ("thread.steerQueuedMessage", Reach::Thread, |main, _| {
        commands::steer_queued(main)
    }),
    ("thread.stop", Reach::Thread, |main, _| commands::stop(main)),
    ("threadPanel.toggle", Reach::Thread, |main, tx| {
        main.move_panels(tx);
        commands::toggle_details(main)
    }),
    ("usage.cost", Reach::List, |main, tx| {
        commands::usage_metric(main, tx, Metric::Cost)
    }),
    ("usage.limits", Reach::List, |main, tx| {
        commands::usage_metric(main, tx, Metric::Limits)
    }),
    ("usage.open", Reach::List, |main, _| {
        main.open_usage(main.shortcuts.now);
        true
    }),
    ("usage.period.day", Reach::List, |main, _| {
        commands::usage_days(main, 1)
    }),
    ("usage.period.month", Reach::List, |main, _| {
        commands::usage_days(main, 30)
    }),
    ("usage.period.quarter", Reach::List, |main, _| {
        commands::usage_days(main, 90)
    }),
    ("rightPanel.close", Reach::Thread, |main, _| {
        commands::close_panel_tab(main)
    }),
    ("thread.regenerateTitle", Reach::Thread, |main, _| {
        commands::regenerate_title(main)
    }),
    ("thread.toggleRead", Reach::Thread, |main, _| {
        commands::toggle_read(main)
    }),
    // Done in [`press`]: the list is of every server's threads.
    ("thread.recent.next", Reach::Everywhere, |_, _| false),
    ("thread.recent.previous", Reach::Everywhere, |_, _| false),
    ("thread.undo", Reach::List, |main, _| {
        main.undo_last_thread_action()
    }),
    ("usage.period.week", Reach::List, |main, _| {
        commands::usage_days(main, 7)
    }),
    ("usage.tokens", Reach::List, |main, tx| {
        commands::usage_metric(main, tx, Metric::Tokens)
    }),
    ("view.reopenClosed", Reach::List, tabs_view::reopen),
];

/// The default commands whose function the app does not have. Their keys do nothing here.
pub const WAITING: &[&str] = &[
    // A thread's own window is a Labs feature of the web app, off unless asked for.
    "thread.popout",
    // The web app's scrolling workspaces are a Labs feature that this app does not have: the
    // Keybindings page leaves their commands out, as the web app does with it off.
    "layout.centerColumn",
    "layout.focusWorkspaceDown",
    "layout.focusWorkspaceUp",
    "layout.moveToWorkspaceDown",
    "layout.moveToWorkspaceUp",
    "layout.moveWorkspaceDown",
    "layout.moveWorkspaceUp",
    "layout.overview",
];

/// Runs a layout command, and the keyboard goes where the pane went.
fn laid_out(main: &mut Main, tx: &mut Tx, command: &str) -> bool {
    let done = main.lay_out(command);
    if done {
        tabs_view::focus(main, tx);
    }
    done
}

/// A key came up: what a command does while its keys are held ends.
pub(crate) fn release(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.dictation_key_up(name(&event.key).as_deref(), now);
    }
    false
}

/// What the web app does not do while a menu or a list is open (`useThreadLifecycle.tsx`, and
/// `isBlockedByOpenLayer` in `useChatShortcuts.ts`). Every other command acts beside one.
pub const WAITS_FOR_LISTS: [&str; 10] = [
    "thread.settle",
    "thread.pin",
    "thread.toggleRead",
    "thread.regenerateTitle",
    "tab.close",
    "tab.new",
    "rightPanel.close",
    "rightPanel.toggle",
    "rightPanel.toggleMaximized",
    "terminal.toggle",
];

/// The commands of what a pane shows instead of a conversation.
fn of_surface(name: &str) -> bool {
    name.starts_with("terminal.")
        || name == "chat.find"
        || name == "rightPanel.close"
        || name.starts_with("preview.") && name != "preview.toggle"
}

fn split(main: &mut Main, tx: &mut Tx, vertical: bool) -> bool {
    if main.split_terminal(vertical).is_some() {
        composer::focus(main, tx);
    }
    // Also at the limit the keys are the app's, as in the web app.
    main.held_terminal().is_some()
}

fn new_thread(main: &mut Main, tx: &mut Tx) -> bool {
    main.new_thread();
    composer::focus(main, tx);
    true
}

/// `appearance.cycle`, in the web app's order.
fn cycle_appearance(app: &mut App) -> bool {
    let (next, name) = match app.appearance() {
        Appearance::System => (Appearance::Light, "Light"),
        Appearance::Light if !app.black_chrome() => (Appearance::Light, "Black chrome"),
        Appearance::Light => (Appearance::Dark, "Dark"),
        Appearance::Dark => (Appearance::System, "System"),
    };
    if name == "Black chrome" {
        app.set_black_chrome();
    } else {
        app.set_appearance(next);
    }
    if let Some(main) = app.main_mut() {
        main.notify(Notice::success(format!("Appearance: {name}")).lasting(1500));
    }
    true
}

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
    if main.holds_linked() {
        return true;
    }
    let queue = main.follow_up_queues(false);
    let taken = main.send_then(tx, queue, Some(then));
    if taken {
        composer::focus(main, tx);
    }
    taken
}

/// The commands that act on the thread or on the list, which nothing runs behind a dialog.
pub fn behind_a_dialog() -> impl Iterator<Item = &'static str> {
    let reached = DONE
        .iter()
        .filter(|(_, reach, _)| !matches!(reach, Reach::Everywhere));
    reached.map(|(name, ..)| *name)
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
    // Under a question no command runs, whichever server it is about.
    if app.main().is_some_and(Main::is_questioned) {
        return false;
    }
    // While the list of recent threads is open, every key is its own.
    if app.switcher_open() {
        app.recent_key(event, tx);
        return true;
    }
    let several = app.several_servers();
    let records = first && app.recording(tx).is_some();
    // A new "Undo" has `mod+z` also in a text field. A hidden list does not show it.
    let claimed = app.main().is_some_and(|main| !main.welcome_shown())
        && (app
            .main()
            .is_some_and(|main| !main.sidebar_hidden && main.undo_claims_key())
            || app.machines.parked_screens().any(Main::undo_claims_key));
    if first && claimed && !matches!(event.key, Key::Modifier { .. }) {
        let Some(main) = app.main_mut() else {
            return false;
        };
        if records {
        } else if main.shortcut_of(event, tx, true).as_deref() == Some("thread.undo") {
            let free = main.reaches("thread.undo", Reach::List) && main.menu() != Some(Menu::Model);
            if free && (tx.key_repeat() || app.undo_newest()) {
                return true;
            }
        } else {
            app.release_undo_keys();
        }
    }
    let by_list = several || app.lists_groups() || app.lists_folders();
    // Behind the welcome no command runs: nothing of what it would change is seen.
    if app.main().is_none_or(Main::welcome_shown) {
        return false;
    }
    // A key that is being recorded is nothing else.
    if records {
        if tx.key_repeat() {
            return true;
        }
        if let Some(name) = name(&event.key) {
            let code = tx.physical_key().map(|code| format!("{code:?}"));
            let stroke = stroke(&name, code.as_deref(), event, tx);
            if let Some(main) = app.recording(tx) {
                main.record_key(stroke);
            }
        }
        return true;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    let command = main.shortcut(event, tx);
    // The sheet of shortcuts is a dialog: its own keys close it, and no other command runs.
    if main.shortcuts.sheet {
        // Escape is the sheet's also where a binding has it, as `thread.stop` does.
        let escape = event.key == Key::Escape;
        let chord = command.as_deref() == Some("layout.shortcutSheet");
        if (escape || chord) && !tx.key_repeat() {
            main.close_shortcut_sheet();
        }
        return escape || command.is_some();
    }
    let Some(command) = command else {
        return false;
    };
    // "Leave Escape to dictation while it runs": the recording that is off the screen is dropped
    // by the key, and no turn is stopped by it.
    if command == "thread.stop" && event.key == Key::Escape && main.escape_drops_dictation() {
        return false;
    }
    // Nor the turn of the thread that came in the place of the one the key was meant for, and
    // nothing that waits there is sent by it.
    let acts = matches!(&*command, "thread.stop" | "thread.steerQueuedMessage");
    if acts && main.meant_for_gone() {
        return false;
    }
    // While a terminal or a web page has the keyboard its keys are the program's, but for those
    // the web app takes there; what the program leaves comes back here. Escape is first for
    // whatever is open.
    let kept = tx.focused().is_some_and(|key| {
        let terminal = key.starts_with(&terminal_view::key(""));
        let program = terminal || key == PAGE || key == sign_in_terminal_view::KEY;
        // While an annotation is up the dictation keys are its own, not the page's.
        let annotation =
            key == PAGE && command == "composer.dictation" && main.mark_field_at().is_some();
        program && !annotation && !taken_from_program(&command, terminal)
    });
    if first && (kept || command == "thread.stop") {
        return false;
    }
    if command == "appearance.cycle" {
        return tx.key_repeat() || cycle_appearance(app);
    }
    if command == "chat.new" && main.reaches(&command, Reach::List) {
        if !tx.key_repeat() {
            app.new_thread_asked(tx);
        }
        return true;
    }
    if command == "themeEditor.toggle" {
        if !tx.key_repeat() {
            app.toggle_theme_editor();
        }
        return true;
    }
    let (name, number) = numbered(&command);
    if matches!(name, "thread.recent.next" | "thread.recent.previous") {
        // Not over the palette or a dialog.
        let asked = main.palette().is_some() || main.front.get() != Front::Nothing;
        if !asked && !tx.key_repeat() {
            app.recent_threads(name == "thread.recent.previous", event, tx);
        }
        return !asked;
    }
    if name == "thread.pin" && app.pin_highlighted_machine(tx) {
        return true;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    if matches!(name, "composer.host" | "composer.cycleHost") {
        return host_key(app, name, tx);
    }
    if name == "composer.dictation" {
        // What the keys begin ends when they are let go, if they were held.
        let before = main.recordings_begun();
        let taken = main.dictate_into_annotation(tx) || main.run_command(&command, now, tx);
        if main.recordings_begun() != before {
            main.hold_dictation_keys(self::name(&event.key), event.mods, now);
        }
        return taken;
    }
    if name == "thread.undo" && several {
        return main.reaches(name, Reach::List) && (tx.key_repeat() || app.undo_newest());
    }
    let to = match (name, number) {
        ("thread.next", None) => Some(Go::Next { back: false }),
        ("thread.previous", None) => Some(Go::Next { back: true }),
        ("thread.jump", Some(number)) => Some(Go::Number(number)),
        _ => None,
    };
    // With more than one server, or with groups, the list these go by is not the screen's rows as
    // they come.
    let Some(to) = to.filter(|_| by_list) else {
        let ran = main.run_command(&command, now, tx);
        // A send by a command of the field is looked at in the same press, as Return is.
        if name.starts_with("composer.") {
            app.spread_tick(tx);
        }
        app.window_asks(tx);
        return ran;
    };
    if !main.reaches(name, Reach::List) {
        return false;
    }
    // A held key runs a command once.
    tx.key_repeat() || app.go_in_list(to, tx)
}

/// `composer.host` opens the list of machines of a new thread, `composer.cycleHost` takes the next
/// of them. Nothing where the project is on one machine only.
fn host_key(app: &mut App, name: &str, tx: &mut Tx) -> bool {
    let main = app.main();
    if !main.is_some_and(|main| main.reaches(name, Reach::Thread)) {
        return false;
    }
    let facts = app.spread_facts();
    let Some(facts) = facts.filter(|facts| facts.machines.len() > 1) else {
        return false;
    };
    if tx.key_repeat() {
        return true;
    }
    if name == "composer.host" {
        if let Some(main) = app.main_mut() {
            main.open_machine_menu();
        }
        spread_view::focus(app, tx, true);
        app.spread_tick(tx);
        return true;
    }
    let pinned = app.main().map(Main::pinned_machines).unwrap_or_default();
    let ids = { facts.machines.iter() }.map(|one| one.environment.as_str());
    let current = { facts.machines.iter() }.find(|one| one.current);
    let current = current.map(|one| one.environment.as_str());
    if let Some(next) = pins::next_shown(ids.collect(), &pinned, current) {
        app.choose_machine(next, tx);
    }
    true
}

/// The commands that work while a program has the keyboard: a web page, or a `terminal`, which
/// gives up those of `handleBeforeKey` (`ThreadTerminalDrawer.tsx`).
fn taken_from_program(command: &str, terminal: bool) -> bool {
    matches!(
        command,
        "thread.previous" | "thread.next" | "rightPanel.toggleMaximized"
    ) || command.starts_with("preview.")
        || terminal
            && (command == "diff.toggle"
                || command.starts_with("terminal.")
                || command.starts_with("thread.jump."))
}

impl App {
    /// The server whose page of the settings is waiting for the keys of a binding.
    pub(crate) fn recording(&mut self, tx: &Tx) -> Option<&mut Main> {
        let main = self.main()?;
        if main.settings_page() != Some(SettingsPage::Keybindings)
            || tx.focused() != Some(settings::CAPTURE)
        {
            return None;
        }
        let subject = match main.settings_about().map(str::to_owned) {
            Some(machine) => self.server_mut(&machine),
            None => self.main_mut(),
        };
        subject.filter(|main| main.binding_edit().is_some_and(|edit| edit.recording))
    }
}

impl Main {
    /// On the page or in the annotation's panel over it, the dictation keys are the annotation's,
    /// as in the web app, and the keyboard goes to the comment. Asked of the pane that has the
    /// keyboard: a command of a thread goes to the conversation's pane, which has no page.
    fn dictate_into_annotation(&mut self, tx: &mut Tx) -> bool {
        if !tx.focus_within(PAGE) || self.mark_field_at().is_none() {
            return false;
        }
        tx.focus_in(self.pane_key(), browser_mark_view::FIELD, false);
        self.press_field_dictation(Field::Mark);
        true
    }

    /// Whether the settings are waiting for the keys of a binding.
    pub(crate) fn records(&self, tx: &Tx) -> bool {
        self.own_settings_page() == Some(SettingsPage::Keybindings)
            && self.binding_edit().is_some_and(|edit| edit.recording)
            && tx.focused() == Some(settings::CAPTURE)
    }

    /// The sheet of every shortcut is over the window.
    #[must_use]
    pub fn shows_shortcut_sheet(&self) -> bool {
        self.shortcuts.sheet
    }

    pub fn close_shortcut_sheet(&mut self) {
        self.shortcuts.sheet = false;
    }

    /// The command of a key press.
    pub(crate) fn shortcut(&mut self, event: &KeyEvent, tx: &Tx) -> Option<String> {
        self.shortcut_of(event, tx, false)
    }

    /// `as_outside_fields`: the command the keys would be where no text field has the keyboard.
    fn shortcut_of(
        &mut self,
        event: &KeyEvent,
        tx: &Tx,
        as_outside_fields: bool,
    ) -> Option<String> {
        let name = name(&event.key)?;
        let code = tx.physical_key().map(|code| format!("{code:?}"));
        let stroke = stroke(&name, code.as_deref(), event, tx);
        let mac = cfg!(target_os = "macos");
        let mut context = self.key_context(tx, mac);
        context.editable_focus &= !as_outside_fields;
        let rules = self.rules();
        shortcuts::command(&rules, stroke, context).map(str::to_owned)
    }

    /// The rules in effect now.
    pub(crate) fn rules(&mut self) -> Rc<[Rule]> {
        let sent = self.keybindings();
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

    /// The bindings that keys follow and that are shown beside what they do, as the server
    /// sent them. The Keybindings page shows the server's own instead: it changes those.
    pub(crate) fn keybindings(&self) -> &Value {
        let own = &self.server_config().value()["keybindings"];
        self.shortcuts.followed.as_deref().unwrap_or(own)
    }

    fn key_context(&self, tx: &Tx, mac: bool) -> Context {
        let focused = tx.focused();
        Context {
            mac,
            terminal_focus: focused.is_some_and(|key| key.starts_with(terminal_view::KEYS)),
            editable_focus: tx.text_focused(),
            // The key of the element with the focus is the one inside the field.
            composer_focus: tx.focus_within(composer::FIELD),
            // The "Send shortcut" then moves the other ways of sending to Shift and Return.
            composer_requires_modifier: matches!(self.return_does(false, false), Return::Line),
            composer_empty: self.is_message_empty(),
            turn_running: self.is_running(),
            draft_thread_route: self.new_draft().is_some(),
            model_picker_open: self.menu() == Some(Menu::Model),
            usage_page_open: self.page() == Some(Page::Usage),
            preview_focus: tx.focus_within(PAGE) || tx.focus_within(ADDRESS),
            assistant_selection: self.citable().is_some(),
        }
    }

    /// Nothing is in the message field, and nothing else has it (`composerShortcutEmpty`).
    fn is_message_empty(&self) -> bool {
        let coming = |thread| self.is_awaited(thread) || self.is_dictating_for(thread);
        self.draft.text.trim().is_empty()
            && self.pictures().is_empty()
            && self.files().is_empty()
            && self.editing_queued().is_none()
            && self.question().is_none()
            && !self.thread_id().is_some_and(coming)
    }

    /// Whether a menu or a list lies over the window, as last drawn.
    #[must_use]
    pub fn is_listed_over(&self) -> bool {
        self.listed_over.get()
    }

    /// The dialog in front of the window, as last drawn.
    #[must_use]
    pub fn in_front(&self) -> Front {
        self.front.get()
    }

    /// A question is in front, and has the keyboard to itself until it is answered. The app's
    /// shortcuts are heard above whatever is modal, so the app holds them back.
    pub(crate) fn is_questioned(&self) -> bool {
        self.front.get() == Front::Question
    }

    /// What a dialog in front leaves of the commands: those of the window, and those that are the
    /// dialog's own.
    fn passes_dialog(&self, name: &str, reach: Reach) -> bool {
        let front = self.front.get();
        match name {
            _ if front == Front::Nothing => true,
            _ if front == Front::Question => false,
            // They close these two again, wherever in them the keyboard is, and the palette comes
            // in their place.
            "filePicker.toggle" | "projectSearch.toggle" | "commandPalette.toggle"
                if self.picker().is_some() || self.content_search().is_some() =>
            {
                true
            }
            // What is being written is not left for the palette, nor does it open under a dialog.
            "commandPalette.toggle" | "theme.select" => {
                front == Front::Dialog
                    && self.places.adding.is_none()
                    && self.add_secret_dialog().is_none()
            }
            // Into the dialog's own field, and a recording can always be ended.
            "composer.dictation" => self.speaking_field().is_some() || self.is_recording(),
            // The dialog would stand over another thread.
            "navigation.back" | "navigation.forward" => false,
            _ => matches!(reach, Reach::Everywhere),
        }
    }

    /// Whether a command of this name and reach can be run where the app is.
    fn reaches(&self, name: &str, reach: Reach) -> bool {
        if self.listed_over.get() && WAITS_FOR_LISTS.contains(&name) {
            return false;
        }
        // The palette has the keyboard to itself.
        let palette = self.palette().is_some() && name != "commandPalette.toggle";
        if palette || !self.passes_dialog(name, reach) {
            return false;
        }
        let list = self.settings_page().is_none();
        match reach {
            Reach::Everywhere => true,
            Reach::List => list,
            Reach::Thread => {
                // A field of a pull request's page is dictated into on its page.
                let field = name == "composer.dictation" && self.speaking_field().is_some();
                let beside =
                    || name == "thread.copyReference" && self.pull_beside_reference().is_some();
                list && (field || self.page().is_none() || beside())
            }
        }
    }

    /// Whether a key can be for the open thread: no page, dialog or palette is in front of it.
    pub(crate) fn takes_thread_keys(&self) -> bool {
        self.reaches("", Reach::Thread)
    }

    /// Does what a command says. False when it has no function, or nothing to do here.
    pub fn run_command(&mut self, command: &str, now: Millis, tx: &mut Tx) -> bool {
        let script = command.strip_prefix("script.");
        if let Some(id) = script.and_then(|rest| rest.strip_suffix(".run")) {
            return self.run_script_key(id, tx);
        }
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
        self.shortcuts.now = now;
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
            // In the pane of a surface they are for its thread's conversation, but for its own,
            // and for dictating into the field of the page that has the caret.
            _ if matches!(reach, Reach::Thread)
                && !of_surface(name)
                && !(name == "composer.dictation" && self.speaking_field().is_some()) =>
            {
                let pane = self.talk_pane();
                self.in_pane(pane, |main| run(main, tx)) == Some(true)
            }
            _ => run(self, tx),
        }
    }
}

impl Main {
    /// `script.<id>.run`: the project's action with that id, in the thread's folder.
    fn run_script_key(&mut self, id: &str, tx: &mut Tx) -> bool {
        if !self.reaches("script", Reach::Thread) {
            return false;
        }
        let pane = self.talk_pane();
        let ran = self.in_pane(pane, |main| {
            let listed = main.project_actions();
            let action = listed.into_iter().find(|action| action.id() == id);
            let found = action.filter(|_| main.thread_row().is_some());
            if let Some(action) = &found
                && !tx.key_repeat()
            {
                main.run_action(id, &action.command, action.opens());
            }
            found.is_some()
        });
        ran == Some(true)
    }
}

/// Puts the menu bar up anew: whether there is a server, and the bindings that are in effect.
pub type MenuBar = Box<dyn Fn(bool, &[Rule])>;

impl App {
    pub(crate) fn tell_menu_bar(&mut self) {
        if self.menu_bar.is_none() {
            return;
        }
        let rules = self.main_mut().map(|main| {
            let rules = main.rules();
            main.shortcuts.in_menu = Some(rules.clone());
            rules
        });
        // The welcome is in front of what the entries are for.
        let welcome = self
            .main()
            .is_some_and(|main| main.first_run.welcome.is_some());
        if let Some(menu_bar) = &self.menu_bar {
            match rules {
                Some(rules) => menu_bar(!welcome, &rules),
                None => menu_bar(false, shortcuts::defaults()),
            }
        }
    }

    /// Gives every server's screen this computer's bindings. Where this computer has no server,
    /// or it has not said yet, each keeps its own. For every `poll`, so they are compared where
    /// they lie and copied only when they changed.
    pub(crate) fn follow_bindings(&mut self) {
        let theirs = (self.this_computer())
            .and_then(|id| self.server_screen(id))
            .filter(|main| main.server_config().loaded())
            .map(|main| &main.server_config().value()["keybindings"]);
        if theirs != self.bindings_here.as_deref() {
            self.bindings_here = theirs.map(|sent| Rc::new(sent.clone()));
        }
        let follow = |main: &mut Main| {
            main.shortcuts.followed.clone_from(&self.bindings_here);
        };
        if let Screen::Main(main) = &mut self.screen {
            follow(main);
        }
        self.machines.every_parked().for_each(follow);
    }

    /// The menu bar is put up anew when the server's bindings changed.
    pub(crate) fn follow_menu_keys(&mut self) {
        if self.menu_bar.is_none() {
            return;
        }
        let changed = self.main_mut().is_some_and(|main| {
            let rules = main.rules();
            let shown = main.shortcuts.in_menu.as_ref();
            shown.is_none_or(|shown| !Rc::ptr_eq(shown, &rules))
        });
        if changed {
            self.tell_menu_bar();
        }
    }
}

/// A press in the words of a browser's event.
fn stroke<'a>(name: &'a str, code: Option<&'a str>, event: &KeyEvent, tx: &Tx) -> Stroke<'a> {
    let mods = event.mods;
    let mac = cfg!(target_os = "macos");
    Stroke {
        key: name,
        code,
        base: tx.key_base(),
        // Off macOS Rune reports Control as `cmd` too.
        meta: mods.logo || mac && mods.cmd,
        ctrl: mods.ctrl || !mac && mods.cmd,
        shift: mods.shift,
        alt: mods.alt,
        alt_graph: tx.key_modifier_state().alt_graph(),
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
        // The whole table of the web app, also what has no key until one is given to it.
        let commands: BTreeSet<&str> = shortcuts::defaults()
            .iter()
            .map(|rule| rule.command.as_str())
            .chain(shortcuts::page::all_commands())
            .map(|command| numbered(command).0)
            .collect();
        let done: BTreeSet<&str> = DONE.iter().map(|(name, ..)| *name).collect();
        let waiting: BTreeSet<&str> = WAITING.iter().copied().collect();
        assert_eq!(
            done.intersection(&waiting).collect::<Vec<_>>(),
            [] as [&&str; 0]
        );
        let both: BTreeSet<&str> = done.union(&waiting).copied().collect();
        assert_eq!(both, commands);
        assert_eq!((done.len(), waiting.len()), (DONE.len(), WAITING.len()));
    }
}
