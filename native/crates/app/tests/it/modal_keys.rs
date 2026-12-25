//! With a dialog in front no key acts on the thread or the list behind it (layers-6): it does not
//! send, stop, settle, pin, commit, run a script, close a tab or go to another thread.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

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
use crate::{scene, scene_in, settle, still};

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

/// What is shown once nothing changes it any more. Rows above a scrolled conversation are built one
/// drawing after they come near, and the first keys after a scene has come up can still take away a
/// row that is out of sight: so a key that no command has is pressed, unless a list takes every key.
fn at_rest(runtime: &mut Runtime<App>, takes_all: bool) -> String {
    let mut before = shown(runtime);
    for _ in 0..20 {
        if takes_all {
            settle(runtime);
        } else {
            press(runtime, with(Key::Function(20), false, false, true));
        }
        let now = shown(runtime);
        if std::mem::replace(&mut before, now) == before {
            return before;
        }
    }
    panic!("the screen changes each time, without a command");
}

fn done_by(runtime: &mut Runtime<App>, commands: &[(String, KeyEvent, Value)]) -> Vec<String> {
    let open = dialogs(runtime);
    let only_lists = open.iter().all(|key| is_list(key));
    let own = open.contains("file-picker") || open.contains("content-search");
    let takes_all = open.contains(TAKES_ALL);
    let mut before = at_rest(runtime, takes_all);
    let mut wrong = Vec::new();
    for (command, event, _) in commands {
        if takes_all && (!event.mods.ctrl || command.starts_with("thread.recent.")) {
            continue;
        }
        // Their own keys close these two, and the sheet's own closes that. A comment is dictated
        // into its own field.
        if own
            && matches!(
                command.as_str(),
                "filePicker.toggle" | "projectSearch.toggle"
            )
            || open.contains("shortcut-sheet") && command == "layout.shortcutSheet"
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
const ROOMY: (f32, f32) = (1600.0, 1100.0);

#[derive(Default)]
struct Found {
    wrong: BTreeSet<String>,
    dialogs: BTreeSet<String>,
    /// The screens without threads: nothing was tried on them.
    passed_over: BTreeSet<String>,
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

/// Every dialog that the scene has open or that one of its controls opens.
fn sweep(
    screen: &str,
    commands: &[(String, KeyEvent, Value)],
    [pressed, tried]: [&Mutex<BTreeSet<String>>; 2],
) -> Found {
    let mut found = Found::default();
    let settled = |runtime: &mut Runtime<App>| {
        still::forget();
        settle(runtime);
        still::forget();
    };
    let open = || {
        still::forget();
        let mut runtime = scene_in(screen, ROOMY, || scenes::NOW);
        run_a_turn(&mut runtime);
        still::forget();
        runtime
    };
    let new = |set: &Mutex<BTreeSet<String>>, one: String| {
        set.lock().expect("no sweep fails with it").insert(one)
    };
    let mut first = open();
    if first.state.main().is_none_or(Main::welcome_shown) {
        found.passed_over.insert(screen.to_owned());
        return found;
    }
    agrees(&first, screen, &mut found);
    let all = controls(&first);
    let stands = dialogs(&first);
    let mut look = |runtime: &mut Runtime<App>, whence: String| {
        agrees(runtime, &whence, &mut found);
        let name = dialogs(runtime).into_iter().collect::<Vec<_>>().join(" + ");
        let kind = name.replace(|one: char| one.is_ascii_digit(), "");
        if name.is_empty() || !new(tried, kind.clone()) {
            return;
        }
        found.dialogs.insert(kind);
        for command in done_behind(runtime, commands) {
            found.wrong.insert(format!("{whence}: {name}: {command}"));
        }
        still::forget();
    };
    if !stands.is_empty() {
        look(&mut first, screen.to_owned());
    }
    for control in all.iter().filter(|one| !one.disabled) {
        let kind = name(control).replace(|one: char| one.is_ascii_digit(), "");
        if !new(pressed, kind) {
            continue;
        }
        let mut runtime = open();
        if runtime.try_click(&control.path).is_err() {
            continue;
        }
        settled(&mut runtime);
        if dialogs(&runtime) != stands && runtime.state.main().is_some() {
            look(&mut runtime, format!("{screen}: {}", name(control)));
        }
    }
    found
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
        .filter(|screen| !light(screen) && *screen != "very-long")
        .collect()
}

/// The screens without threads and their list: what connects, signs in or sets up the app.
const NO_THREADS: &[&str] = &[
    "live",
    "pairing",
    "ssh-add",
    "ssh-host-key-dark",
    "ssh-password",
    "welcome",
    "welcome-projects",
];

/// Each part finds at least so many dialogs; it was about a hundred when this was written. Fewer:
/// the controls are no longer found or pressed.
const DIALOGS: usize = 80;

/// One test for each name. Together they go over every screen, whatever their number: each takes
/// the screens whose place in the list, divided by the number of names, leaves its own place.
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

/// Every scene of this part, every control in it, and every command behind each dialog.
fn no_command_acts_behind_a_dialog_of(part: &str) {
    let part = { PARTS.iter() }.position(|name| *name == part);
    let commands = &every_command();
    let [pressed, tried] = &[(); 2].map(|()| Mutex::new(BTreeSet::new()));
    let next = &AtomicUsize::new(0);
    let screens: Vec<_> = { screens().into_iter() }
        .skip(part.expect("one of the parts"))
        .step_by(PARTS.len())
        .collect();
    let workers = std::thread::available_parallelism().map_or(2, |all| all.get().min(4));
    let found: Vec<Found> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..workers)
            .map(|_| {
                let work = || {
                    let mut all = Vec::new();
                    while let Some(screen) = screens.get(next.fetch_add(1, Ordering::Relaxed)) {
                        // Named after its screen, which a panic then says.
                        let thread = std::thread::Builder::new().name((*screen).to_owned());
                        let sweep = move || sweep(screen, commands, [pressed, tried]);
                        let thread = thread.stack_size(STACK).spawn_scoped(scope, sweep);
                        all.push(thread.expect("a thread").join().expect("a sweep"));
                    }
                    all
                };
                scope.spawn(work)
            })
            .collect();
        { threads.into_iter() }
            .flat_map(|thread| thread.join().expect("a sweep"))
            .collect()
    });
    // Each screen was looked at, or is known to have nothing to look at.
    assert_eq!(found.len(), screens.len());
    let mut all = Found::default();
    for one in found {
        all.wrong.extend(one.wrong);
        all.dialogs.extend(one.dialogs);
        all.passed_over.extend(one.passed_over);
    }
    println!(
        "{} screens, {} commands, {} dialogs: {:#?}",
        screens.len(),
        commands.len(),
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
    question.click("machine-remove:laptop");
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
