//! With a dialog in front no key acts on the thread or the list behind it (layers-6): it does not
//! send, stop, settle, pin, commit, run a script, close a tab or go to another thread.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::shortcuts::{WAITS_FOR_LISTS, behind_a_dialog};
use talia_native::app::{App, Main};
use talia_native::front::Front;
use talia_native::{keys, menu, scenes};
use talia_native_client::shortcuts;

use crate::escape::run_a_turn;
use crate::walk::{STACK, controls, name};
use crate::window::{actions, main_of};
use crate::{is_long, scene, scene_in, settle, still};

/// ⌘ on a Mac and Ctrl elsewhere.
pub(crate) fn with(key: Key, shift: bool, alt: bool, primary: bool) -> KeyEvent {
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: primary,
        ctrl: primary && !mac,
        logo: primary && mac,
        shift,
        alt,
    };
    KeyEvent { key, mods }
}

fn press(runtime: &mut Runtime<App>, event: KeyEvent) {
    runtime.key(event);
    settle(runtime);
}

/// These bindings take the place of all others; the rest of the configuration stays.
fn bound(runtime: &mut Runtime<App>, rules: &Value) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        let mut config = main.server_config().value().clone();
        config["keybindings"] = rules.clone();
        main.set_config(&config);
    });
    settle(runtime);
}

fn rule(command: &str, key: &str, shift: bool, alt: bool, primary: bool) -> Value {
    json!({"command": command, "shortcut": {"key": key, "metaKey": false, "ctrlKey": false,
        "shiftKey": shift, "altKey": alt, "modKey": primary}})
}

/// A turn runs, a message waits behind it, and "Search project contents" is open.
fn searching() -> Runtime<App> {
    let mut runtime = scene("queue");
    assert!(run_a_turn(&mut runtime));
    press(&mut runtime, with(Key::Command('f'), true, false, true));
    assert!(runtime.find("content-search").is_some());
    runtime
}

#[test]
fn behind_a_dialog_the_waiting_message_is_not_sent() {
    let mut runtime = searching();
    let before = actions(&runtime).len();
    press(&mut runtime, with(Key::Enter, true, false, true));
    assert_eq!(
        actions(&runtime).len(),
        before,
        "{:?}",
        actions(&runtime).last()
    );
    // Closed, the same key sends it.
    press(&mut runtime, KeyEvent::from(Key::Escape));
    assert!(runtime.find("content-search").is_none());
    press(&mut runtime, with(Key::Enter, true, false, true));
    assert!(actions(&runtime).len() > before);
}

#[test]
fn behind_a_dialog_no_key_stops_the_turn_settles_pins_or_leaves_the_thread() {
    let commands = ["thread.stop", "thread.settle", "thread.pin", "thread.next"];
    for command in commands {
        let mut runtime = searching();
        bound(
            &mut runtime,
            &json!([rule(command, "f8", false, false, false)]),
        );
        let seen = |runtime: &Runtime<App>| {
            let thread = main_of(runtime).thread_id().map(str::to_owned);
            (actions(runtime).len(), thread)
        };
        let before = seen(&runtime);
        press(&mut runtime, KeyEvent::from(Key::Function(8)));
        assert_eq!(seen(&runtime), before, "{command}");
        press(&mut runtime, KeyEvent::from(Key::Escape));
        press(&mut runtime, KeyEvent::from(Key::Function(8)));
        assert_ne!(seen(&runtime), before, "{command} with nothing in front");
    }
}

/// So many projects that their list has a search field.
fn many_projects(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        let shell = Arc::make_mut(&mut main.view.shell);
        for at in 0..8 {
            let mut more = (*shell.projects[0]).clone();
            more.id = format!("more-{at}");
            more.title = format!("Pier {at}");
            more.workspace_root = format!("/home/keeper/code/pier-{at}");
            shell.projects.push(Arc::new(more));
        }
    });
    settle(runtime);
}

/// The keyboard is on the button of the list `name`, in which Tab was pressed: it goes to where it
/// goes from there while the list is closed, and back to the button with Shift.
#[track_caller]
pub(crate) fn tab_goes_on(runtime: &mut Runtime<App>, name: &str) {
    let (button, list) = (format!("{name}-trigger"), format!("{name}-content"));
    tab_goes_on_from(runtime, (&button, &list), |runtime| {
        press(runtime, KeyEvent::from(Key::Enter));
    });
}

/// The same for a list with a key of its own. `open` opens it from its button, which has the keyboard,
/// and gives that to the list.
#[track_caller]
pub(crate) fn tab_goes_on_from(
    runtime: &mut Runtime<App>,
    (button, list): (&str, &str),
    open: impl Fn(&mut Runtime<App>),
) {
    let held = |runtime: &Runtime<App>| {
        let held = runtime.elements().into_iter().find(|one| one.focused);
        held.map(|one| one.path).unwrap_or_default()
    };
    let on_button = |runtime: &mut Runtime<App>| {
        runtime.update(|_, tx| {
            tx.scroll_into_view(button.to_owned());
            tx.focus(button, true);
        });
        settle(runtime);
    };
    let tab = |shift: bool| with(Key::Tab, shift, false, false);
    on_button(runtime);
    let at = held(runtime);
    assert!(at.ends_with(button), "{at}");
    press(runtime, tab(false));
    let next = held(runtime);
    assert!(!next.is_empty() && next != at, "{button}: {next}");
    for (shift, to) in [(false, &next), (true, &at)] {
        on_button(runtime);
        open(runtime);
        assert!(runtime.find(list).is_some(), "{button} does not open it");
        press(runtime, tab(shift));
        assert!(runtime.find(list).is_none(), "{button}: still open");
        assert_eq!(&held(runtime), to, "{button}, Shift: {shift}");
    }
}

/// As in the web app, with a search field and without.
#[test]
fn tab_in_a_list_over_the_settings_goes_on_from_its_button() {
    for (at, name) in [
        ("settings-threads", "settings-scope"),
        ("settings-everywhere-threads", "settings-machine"),
        ("read-aloud-settings", "reader-voice"),
    ] {
        let mut runtime = scene(at);
        if name == "settings-scope" {
            many_projects(&mut runtime);
        }
        settle(&mut runtime);
        tab_goes_on(&mut runtime, name);
    }
}

/// The list of projects over the settings has a search field from eight lines on. It is a list and no
/// dialog: what waits for a list waits, and the recent threads open over it, as in the web app.
#[test]
fn a_list_with_a_search_field_is_a_list_to_the_keys() {
    let mut runtime = scene("settings-threads");
    many_projects(&mut runtime);
    let rule = rule("thread.recent.next", "f8", false, false, false);
    bound(&mut runtime, &json!([rule]));
    let known = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        (main.in_front(), main.is_listed_over())
    };
    assert_eq!(known(&runtime), (Front::Nothing, false));

    runtime.click("settings-scope-trigger");
    settle(&mut runtime);
    assert!(runtime.find("settings-scope-search").is_some());
    assert_eq!(known(&runtime), (Front::Nothing, true));
    // Also when no row fits.
    press(&mut runtime, KeyEvent::from(Key::Text("zzz".into())));
    assert_eq!(known(&runtime), (Front::Nothing, true));
    press(&mut runtime, KeyEvent::from(Key::Escape));
    assert!(runtime.find("settings-scope-content").is_none());
    assert_eq!(known(&runtime), (Front::Nothing, false));

    runtime.click("settings-scope-trigger");
    settle(&mut runtime);
    press(&mut runtime, KeyEvent::from(Key::Function(8)));
    // The first of them is the thread behind the settings.
    assert_eq!(main_of(&runtime).settings_page(), None);
    assert_eq!(known(&runtime), (Front::Nothing, false));
}

/// So are those of the speech models and the voices (`CatalogCombobox.tsx`).
#[test]
fn the_recent_threads_open_over_the_lists_of_models_and_voices() {
    for name in ["reader-model", "reader-voice"] {
        let mut runtime = scene("read-aloud-settings");
        let rule = rule("thread.recent.next", "f8", false, false, false);
        bound(&mut runtime, &json!([rule]));
        let trigger = format!("{name}-trigger");
        runtime.update({
            let trigger = trigger.clone();
            |_, tx| tx.scroll_into_view(trigger)
        });
        settle(&mut runtime);
        let known = |runtime: &Runtime<App>| {
            let main = main_of(runtime);
            (main.in_front(), main.is_listed_over())
        };
        assert_eq!(known(&runtime), (Front::Nothing, false), "{name}");
        runtime.click(&trigger);
        settle(&mut runtime);
        assert!(runtime.find(&format!("{name}-search")).is_some());
        assert_eq!(known(&runtime), (Front::Nothing, true), "{name}");
        assert!(main_of(&runtime).settings_page().is_some());
        press(&mut runtime, KeyEvent::from(Key::Function(8)));
        // The first of them is the thread behind the settings.
        assert_eq!(main_of(&runtime).settings_page(), None, "{name}");
        assert_eq!(known(&runtime), (Front::Nothing, false), "{name}");
    }
}

/// Drawn as dialogs, but commands work in them: the palette, and the theme editor
/// beside the thread.
const NOT_IN_THE_WAY: [&str; 2] = ["palette", "theme-editor"];

/// Dialogs by their role that are popovers and menus in the web app: they hold back only what waits
/// for a list, [`WAITS_FOR_LISTS`].
const LISTS: [&str; 4] = [
    "pressure-list",
    "pull-menu",
    "layout-menu-popover-content",
    // What is known of a part of a limit's bar (`SegmentPopover` in `UsageLimitsPooled.tsx`).
    "usage-segment-content",
];

/// The list of recent threads takes every key itself while it is open. One without Ctrl means that
/// Ctrl was let go, and takes the chosen thread (`switcherKeyEvent`).
const TAKES_ALL: &str = "recent-threads";

/// The dialogs and menus on the screen, by their keys. What a page in the browser asks and a card
/// under the pointer hold no keyboard, there as here.
fn dialogs(runtime: &Runtime<App>) -> BTreeSet<String> {
    { runtime.elements().into_iter() }
        .filter(|one| !one.exiting && matches!(one.role, "dialog" | "alertdialog" | "menu"))
        .filter(|one| !one.path.contains("-card-card"))
        .map(|one| {
            let key = one.path.rsplit('/').next().unwrap_or_default();
            format!("{key}{}", if one.role == "menu" { MENU } else { "" })
        })
        .filter(|key| !NOT_IN_THE_WAY.contains(&key.as_str()))
        .filter(|key| {
            !matches!(
                key.as_str(),
                "browser-files" | "browser-sign-in" | "browser-dialog"
            )
        })
        .collect()
}

/// Stands after the key of what is a menu by its role.
const MENU: &str = " (menu)";

/// Whether this one is a list or a menu, and no dialog.
fn is_list(key: &str) -> bool {
    LISTS.contains(&key) || key.ends_with(MENU)
}

/// The function keys that commands are bound to here. Not F6: it takes the keyboard to another
/// part of the window by itself (Rune), also out of a question that stands in a list. Nor F10: with
/// Shift it opens the menu of what has the keyboard (Rune), as of an opened picture.
const KEYS: [u8; 10] = [1, 2, 3, 4, 5, 7, 8, 9, 11, 12];

/// So many commands can be bound at a time: these keys with every set of three modifiers.
const AT_ONCE: usize = KEYS.len() * 8;

/// Every command of the thread and of the list, each with a key that no other of its
/// [`AT_ONCE`] has.
fn every_command() -> Vec<(String, KeyEvent, Value)> {
    let commands = behind_a_dialog().flat_map(|name| match name {
        "thread.jump" | "modelPicker.jump" => vec![format!("{name}.1"), format!("{name}.2")],
        name => vec![name.to_owned()],
    });
    let recent = ["thread.recent.next", "thread.recent.previous"].map(str::to_owned);
    let script = scene("actions");
    let actions = main_of(&script).project_actions();
    let script = { actions.iter() }
        .map(|action| format!("script.{}.run", action.id()))
        .collect::<Vec<_>>();
    let keys = (0..8_u8).flat_map(|mods| KEYS.map(move |number| (mods, number)));
    { commands.chain(recent).chain(script) }
        .zip(keys.cycle())
        .map(|(command, (mods, number))| {
            let [shift, alt, primary] = [mods & 1 > 0, mods & 2 > 0, mods & 4 > 0];
            let event = with(Key::Function(number), shift, alt, primary);
            let rule = rule(&command, &format!("f{number}"), shift, alt, primary);
            (command, event, rule)
        })
        .collect()
}

/// What a command could change: what was asked of the server, the open thread, and the screen.
fn shown(runtime: &Runtime<App>) -> String {
    let main = main_of(runtime);
    let mut out = format!("{} {:?}\n", actions(runtime).len(), main.thread_id());
    for one in runtime.elements() {
        if !one.exiting && one.role != "tooltip" {
            let said = (&one.accessible_name, &one.text, one.focused);
            writeln!(out, "{} {} {said:?}", one.path, one.role).expect("a string takes it");
        }
    }
    out
}

/// Presses every key with this dialog open. The commands that did something.
fn done_behind(runtime: &mut Runtime<App>, commands: &[(String, KeyEvent, Value)]) -> Vec<String> {
    let mut wrong = Vec::new();
    for some in commands.chunks(AT_ONCE) {
        let rules: Vec<_> = some.iter().map(|(.., rule)| rule.clone()).collect();
        bound(runtime, &json!(rules));
        wrong.extend(done_by(runtime, some));
    }
    wrong
}

/// The first line that is not as it was.
fn difference(before: &str, after: &str) -> String {
    let (mut was, mut is) = (before.lines(), after.lines());
    loop {
        let (was, is) = (was.next(), is.next());
        if was != is || was.is_none() {
            return format!("{was:?} became {is:?}");
        }
    }
}

/// What is shown once this changes nothing any more.
fn unchanged_by(runtime: &mut Runtime<App>, step: impl Fn(&mut Runtime<App>)) -> String {
    let mut before = shown(runtime);
    for _ in 0..20 {
        step(runtime);
        let now = shown(runtime);
        if std::mem::replace(&mut before, now) == before {
            return before;
        }
    }
    panic!("the screen changes each time, without a command");
}

/// What is shown before the first command. Rows above a scrolled conversation are built one drawing
/// after they come near, and the first keys after a scene has come up can still take away a row that
/// is out of sight: so a key that no command has is pressed, unless a list takes every key. Nothing
/// but such rows may change with it.
fn at_rest(runtime: &mut Runtime<App>, takes_all: bool) -> String {
    let settled = unchanged_by(runtime, settle);
    if takes_all {
        return settled;
    }
    let still = unchanged_by(runtime, |runtime| {
        press(runtime, with(Key::Function(20), false, false, true));
    });
    let kept = |shown: &str| {
        let lines = shown.lines().filter(|one| !one.contains("/timeline/rows/"));
        lines.collect::<Vec<_>>().join("\n")
    };
    let (before, after) = (kept(&settled), kept(&still));
    assert!(before == after, "{}", difference(&before, &after));
    still
}

fn done_by(runtime: &mut Runtime<App>, commands: &[(String, KeyEvent, Value)]) -> Vec<String> {
    let open = dialogs(runtime);
    let only_lists = open.iter().all(|key| is_list(key));
    let own = open.contains("file-picker") || open.contains("content-search");
    let takes_all = open.contains(TAKES_ALL);
    let models = runtime.find("model-search").is_some();
    let mut before = at_rest(runtime, takes_all);
    let mut wrong = Vec::new();
    for (command, event, _) in commands {
        if takes_all && (!event.mods.ctrl || command.starts_with("thread.recent.")) {
            continue;
        }
        // Their own keys close these two, and the sheet's own closes that. A comment is dictated
        // into its own field. A list of models that is open in a dialog has its keys there, as the
        // message field's has, which stands in none.
        if own
            && matches!(
                command.as_str(),
                "filePicker.toggle" | "projectSearch.toggle"
            )
            || open.contains("shortcut-sheet") && command == "layout.shortcutSheet"
            || models && command.starts_with("modelPicker.")
            || open.contains("citation") && command == "composer.dictation"
            || only_lists && !WAITS_FOR_LISTS.contains(&command.as_str())
        {
            continue;
        }
        press(runtime, event.clone());
        let after = shown(runtime);
        if after != before {
            wrong.push(format!("{command}: {}", difference(&before, &after)));
            before = after;
        }
    }
    wrong
}

/// Large enough for the whole conversation of a scene beside its panel. Where its first message is
/// out of sight and a turn begins, Rune stops in a debug build at a quarter of a pixel
/// (`SnapPhase spun`); it does so at smaller sizes for any conversation.
pub(crate) const ROOMY: (f32, f32) = (1600.0, 1100.0);

#[derive(Default)]
struct Found {
    wrong: BTreeSet<String>,
    dialogs: BTreeSet<String>,
    /// The screens without threads: nothing was tried on them.
    passed_over: BTreeSet<String>,
    /// The kinds of dialogs that are open in a scene from its start.
    stood: BTreeSet<String>,
    /// What this part has to press there.
    presses: Option<Presses>,
}

/// Controls of a scene, each by its path and its name.
struct Presses {
    screen: &'static str,
    controls: Vec<(String, String)>,
    /// The dialogs that are open before a press.
    stands: BTreeSet<String>,
}

/// Whether the app knows of a dialog wherever the screen has one, and of none where it has none.
fn agrees(runtime: &Runtime<App>, whence: &str, found: &mut Found) {
    let open = dialogs(runtime);
    let Some(main) = runtime.state.main() else {
        return;
    };
    let front = main.in_front();
    let dialog = { open.iter() }.any(|key| !is_list(key) && key != TAKES_ALL);
    let listed = main.is_listed_over();
    if (front != Front::Nothing) != dialog || !listed && !open.is_empty() {
        let said =
            format!("{whence}: {front:?} in front, a list: {listed}, and on the screen {open:?}");
        found.wrong.insert(said);
    }
}

/// What a control or some dialogs are, whatever numbers they have.
fn kind(name: &str) -> String {
    name.replace(|one: char| one.is_ascii_digit(), "")
}

fn kind_of(open: &BTreeSet<String>) -> String {
    let all: Vec<String> = open.iter().cloned().collect();
    kind(&all.join(" + "))
}

fn opened(screen: &str) -> Runtime<App> {
    still::forget();
    let mut runtime = scene_in(screen, ROOMY, || scenes::NOW);
    run_a_turn(&mut runtime);
    still::forget();
    runtime
}

/// What one of the tests does. Each opens every scene, and so all of them know the same controls and
/// the same dialogs that stand in a scene: each kind of those belongs to one test.
struct Part<'a> {
    part: usize,
    commands: &'a [(String, KeyEvent, Value)],
    pressed: Mutex<BTreeSet<String>>,
    tried: Mutex<BTreeSet<String>>,
}

impl Part<'_> {
    fn has(&self, kind: &str) -> bool {
        kind.bytes().map(usize::from).sum::<usize>() % PARTS.len() == self.part
    }

    /// Tries every command behind the dialogs that are open, once for each kind of them.
    fn tries(&self, runtime: &mut Runtime<App>, whence: &str, found: &mut Found) {
        let name = dialogs(runtime).into_iter().collect::<Vec<_>>().join(" + ");
        let kind = kind(&name);
        let mut tried = self.tried.lock().expect("no sweep fails with it");
        if name.is_empty() || !tried.insert(kind.clone()) {
            return;
        }
        drop(tried);
        found.dialogs.insert(kind);
        for command in done_behind(runtime, self.commands) {
            found.wrong.insert(format!("{whence}: {name}: {command}"));
        }
        still::forget();
    }

    /// The dialogs that the scene has open, and the controls in it.
    fn looks_at(&self, screen: &'static str) -> Found {
        let mut found = Found::default();
        let mut runtime = opened(screen);
        if runtime.state.main().is_none_or(Main::welcome_shown) {
            found.passed_over.insert(screen.to_owned());
            return found;
        }
        agrees(&runtime, screen, &mut found);
        let stands = dialogs(&runtime);
        let mut mine = controls(&runtime);
        mine.retain(|one| {
            let kind = kind(&name(one));
            let mut pressed = self.pressed.lock().expect("no sweep fails with it");
            !one.disabled && self.has(&kind) && pressed.insert(kind)
        });
        if !stands.is_empty() {
            let all = kind_of(&stands);
            if self.has(&all) {
                self.tries(&mut runtime, screen, &mut found);
            }
            found.stood.insert(all);
        }
        let controls = { mine.into_iter() }.map(|one| {
            let name = name(&one);
            (one.path, name)
        });
        found.presses = Some(Presses {
            screen,
            controls: controls.collect(),
            stands,
        });
        found
    }

    /// The dialogs that these controls open. One that stands in a scene is tried there.
    fn presses(&self, presses: &Presses, stood: &BTreeSet<String>) -> Found {
        let mut found = Found::default();
        for (path, name) in &presses.controls {
            let mut runtime = opened(presses.screen);
            if runtime.try_click(path).is_err() {
                continue;
            }
            still::forget();
            settle(&mut runtime);
            still::forget();
            let open = dialogs(&runtime);
            if open == presses.stands || runtime.state.main().is_none() {
                continue;
            }
            let whence = format!("{}: {name}", presses.screen);
            agrees(&runtime, &whence, &mut found);
            if !stood.contains(&kind_of(&open)) {
                self.tries(&mut runtime, &whence, &mut found);
            }
        }
        found
    }
}

/// Runs this for each of them, on a few threads. The thread has the name of its screen, which a panic
/// then says.
fn on_threads<T: Sync>(
    all: &[T],
    screen: impl Fn(&T) -> &'static str + Sync,
    run: impl Fn(&T) -> Found + Sync,
) -> Vec<Found> {
    let next = &AtomicUsize::new(0);
    let (screen, run) = (&screen, &run);
    let workers = std::thread::available_parallelism().map_or(2, |all| all.get().min(4));
    std::thread::scope(|scope| {
        let work = move || {
            let mut found = Vec::new();
            while let Some(one) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                let thread = std::thread::Builder::new().name(screen(one).to_owned());
                let thread = thread
                    .stack_size(STACK)
                    .spawn_scoped(scope, move || run(one));
                found.push(thread.expect("a thread").join().expect("a sweep"));
            }
            found
        };
        let threads: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();
        { threads.into_iter() }
            .flat_map(|thread| thread.join().expect("a sweep"))
            .collect()
    })
}

/// Every scene, so that a new one cannot be forgotten. A dark one has the dialogs of its light one,
/// and the longest thread only takes long.
fn screens() -> Vec<&'static str> {
    let all: BTreeSet<_> = scenes::ALL.iter().map(|(screen, _)| *screen).collect();
    let light = |screen: &str| match screen {
        "dark" => all.contains("light"),
        _ => { screen.strip_suffix("-dark") }.is_some_and(|light| all.contains(light)),
    };
    { scenes::ALL.iter() }
        .map(|(screen, _)| *screen)
        .filter(|screen| !light(screen) && !is_long(screen))
        .collect()
}

/// The screens without threads and their list: what connects, signs in or sets up the app.
const NO_THREADS: &[&str] = &[
    "connect-first",
    "connect-route-add",
    "connect-route-add-ssh",
    "import-sessions",
    "import-sessions-result",
    "join-first",
    "join-first-many",
    "live",
    "machine-off-all",
    "pairing",
    "pairing-code-kept",
    "pairing-code-spent",
    "pairing-over-ssh",
    "shop-sessions",
    "ssh-add",
    "ssh-aside",
    "ssh-host-key",
    "ssh-password",
    "welcome",
    "welcome-other-app",
    "welcome-other-app-no-agent",
    "welcome-projects",
    "welcome-sign-in",
];

/// Each part tries at least so many dialogs. Fewer: the controls are no longer found or pressed.
const DIALOGS: usize = 20;

/// One test for each name. Together they press every control and try every dialog, whatever their
/// number ([`Part::has`]).
macro_rules! in_parts {
    ($($name:ident)*) => {
        const PARTS: &[&str] = &[$(stringify!($name)),*];
        $(#[test]
        fn $name() {
            no_command_acts_behind_a_dialog_of(stringify!($name));
        })*
    };
}

// They run on different machines.
in_parts! {
    whatever_dialog_is_open_no_command_acts_behind_it_part_1
    whatever_dialog_is_open_no_command_acts_behind_it_part_2
    whatever_dialog_is_open_no_command_acts_behind_it_part_3
    whatever_dialog_is_open_no_command_acts_behind_it_part_4
}

/// Every scene, this part's controls in it, and every command behind each dialog of this part.
fn no_command_acts_behind_a_dialog_of(part: &str) {
    let place = { PARTS.iter() }.position(|name| *name == part);
    let part = Part {
        part: place.expect("one of the parts"),
        commands: &every_command(),
        pressed: Mutex::default(),
        tried: Mutex::default(),
    };
    let screens = screens();
    let mut found = on_threads(&screens, |&screen| screen, |&screen| part.looks_at(screen));
    // Each screen was looked at, or is known to have nothing to look at.
    assert_eq!(found.len(), screens.len());
    let stood: BTreeSet<_> = { found.iter() }
        .flat_map(|one| one.stood.iter().cloned())
        .collect();
    let presses: Vec<_> = { found.iter_mut() }
        .filter_map(|one| one.presses.take())
        .collect();
    let pressed: usize = presses.iter().map(|one| one.controls.len()).sum();
    found.extend(on_threads(
        &presses,
        |one| one.screen,
        |one| part.presses(one, &stood),
    ));
    let mut all = Found::default();
    for one in found {
        all.wrong.extend(one.wrong);
        all.dialogs.extend(one.dialogs);
        all.passed_over.extend(one.passed_over);
    }
    println!(
        "{} screens, {} commands, {pressed} controls, {} dialogs in the scenes, {} tried: {:#?}",
        screens.len(),
        part.commands.len(),
        stood.len(),
        all.dialogs.len(),
        all.dialogs
    );
    println!("passed over: {:?}", all.passed_over);
    assert!(all.wrong.is_empty(), "{:#?}", all.wrong);
    assert!(all.dialogs.len() >= DIALOGS, "{}", all.dialogs.len());
    let known = { screens.iter() }.filter(|screen| NO_THREADS.contains(screen));
    let known: BTreeSet<_> = known.map(|screen| (*screen).to_owned()).collect();
    assert_eq!(all.passed_over, known, "nothing was tried on these screens");
}

/// The web app keeps these keys from the thread while a list is open, and lets the waiting message
/// be sent. The pointer is free beside a list, so nothing else holds them back.
#[test]
fn under_an_open_menu_the_thread_is_neither_settled_nor_pinned() {
    for (key, held) in [
        (Key::Command('s'), true),
        (Key::Command('p'), true),
        (Key::Enter, false),
    ] {
        let mut runtime = scene("queue");
        assert!(run_a_turn(&mut runtime));
        press(&mut runtime, with(Key::Command('m'), true, false, true));
        assert!(main_of(&runtime).is_listed_over());
        let before = actions(&runtime).len();
        press(&mut runtime, with(key.clone(), true, false, true));
        assert_eq!(actions(&runtime).len() == before, held, "{key:?}");
        if !held {
            continue;
        }
        press(&mut runtime, KeyEvent::from(Key::Escape));
        assert!(!main_of(&runtime).is_listed_over());
        press(&mut runtime, with(key.clone(), true, false, true));
        assert!(actions(&runtime).len() > before, "{key:?}, nothing open");
    }
}

/// The list hangs in a row of the conversation, which is drawn later than the window around it.
#[test]
fn under_the_warnings_of_a_turn_the_thread_is_neither_settled_nor_pinned() {
    for screen in ["events-running", "beside-warnings"] {
        for key in ['s', 'p'] {
            let mut runtime = scene(screen);
            let chips = { runtime.elements().into_iter() }.filter(|one| one.role == "button");
            let mut chips =
                chips.filter(|one| one.key.as_deref().is_some_and(|key| key == "turn-warnings"));
            let chip = chips.next().expect("a turn that warns");
            runtime.try_click(&chip.path).expect("in reach");
            settle(&mut runtime);
            assert!(main_of(&runtime).is_listed_over(), "{screen}");
            let before = actions(&runtime).len();
            let event = with(Key::Command(key), true, false, true);
            press(&mut runtime, event.clone());
            assert_eq!(actions(&runtime).len(), before, "{screen}: {key}");
            press(&mut runtime, KeyEvent::from(Key::Escape));
            assert!(!main_of(&runtime).is_listed_over(), "{screen}");
            press(&mut runtime, event);
            assert!(actions(&runtime).len() > before, "{screen}: {key}, closed");
        }
    }
}

/// In a narrow window only the pane with the keyboard is drawn: what is open in the other one holds
/// back no key.
#[test]
fn warnings_that_are_no_longer_on_the_screen_hold_back_no_key() {
    let mut runtime = scene_in("events-running", (700.0, 800.0), || scenes::NOW);
    runtime.click("turn-warnings");
    settle(&mut runtime);
    assert!(main_of(&runtime).is_listed_over());
    let rules = json!([rule("diff.toggle", "f8", false, false, false)]);
    bound(&mut runtime, &rules);
    press(&mut runtime, KeyEvent::from(Key::Function(8)));
    assert!(runtime.find("turn-warnings-list").is_none());
    assert!(!main_of(&runtime).is_listed_over());
}

/// Rune closes the window, and with it the app, for a ⌘W that nobody took.
#[test]
fn the_key_that_closes_a_tab_is_never_left_to_the_window() {
    let mut menu = scene("queue");
    press(&mut menu, with(Key::Command('m'), true, false, true));
    assert!(main_of(&menu).is_listed_over());
    let mut question = scene("environments");
    crate::machines::environments(&mut question);
    crate::machines::in_row_menu(&mut question, "machine-remove:laptop");
    settle(&mut question);
    assert_eq!(main_of(&question).in_front(), Front::Question);
    for mut runtime in [searching(), menu, question, scene("settings")] {
        let before = shown(&runtime);
        let mut taken = false;
        let key = with(Key::Command('w'), false, false, true);
        runtime.update(|app, tx| taken = keys::key(app, &key, tx));
        settle(&mut runtime);
        assert!(taken, "{before}");
        assert_eq!(shown(&runtime), before);
    }
}

#[test]
fn the_window_keeps_its_own_commands_under_a_dialog() {
    let mut runtime = searching();
    let hidden = |runtime: &Runtime<App>| main_of(runtime).sidebar_hidden;
    let was = hidden(&runtime);
    press(&mut runtime, with(Key::Command('b'), false, false, true));
    assert_ne!(hidden(&runtime), was);
    assert!(runtime.find("content-search").is_some());
    // Its own key closes it, also from another control than its field, and the palette takes its
    // place.
    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);
    press(&mut runtime, with(Key::Command('f'), true, false, true));
    assert!(runtime.find("content-search").is_none());
    let mut runtime = searching();
    press(&mut runtime, with(Key::Command('k'), false, false, true));
    assert!(runtime.find("content-search").is_none() && runtime.find("palette").is_some());
}

/// On a Mac a key that the window leaves goes on to the menu bar, whose entries have the same ones.
#[test]
fn the_menu_bar_does_nothing_behind_a_dialog_either() {
    for title in [
        "New Thread",
        "Toggle Right Panel",
        "Toggle Diff",
        "Toggle Terminal",
    ] {
        let mut runtime = searching();
        let before = shown(&runtime);
        let items = menu::items(true, false, shortcuts::defaults());
        let item = items.iter().find(|item| item.title() == title);
        let item = item.expect("an entry");
        runtime.update(|app, tx| assert!(item.invoke(app, tx)));
        settle(&mut runtime);
        assert_eq!(shown(&runtime), before, "{title}");
    }
}
