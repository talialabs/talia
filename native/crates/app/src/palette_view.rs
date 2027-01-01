//! The command palette's dialog over the window, its keys, and what running a row does.

use std::sync::Arc;

use rune::{
    Color, El, Icon, Key, KeyEvent, PointerEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row,
    text,
};
use rune_kit::TextInput;
use talia_native_client::glance::Mark;
use talia_native_client::short_list;
use talia_native_client::shortcuts::{self, Shortcut};
use talia_native_client::tabs::Direction;
use talia_native_client::thread_menu::Item;
use talia_native_client::threads::actions::RowAction;
use talia_native_client::time::Millis;
use talia_native_parts::keys::Keys;

use crate::app::pages::Page as Shown;
use crate::app::palette::{self, Command, Entry, GroupWay, Page, Shape};
use crate::app::right::Surface;
use crate::app::settings::Page as Settings;
use crate::app::thread_groups::{Asks, Grouping};
use crate::app::threads::Menu;
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::project_setup_view::icon;
use crate::theme_previews;
use crate::{
    agent_sign, browse_view, choose, composer, find_view, glance_view, icons, navigate_view,
    surfaces, tabs_view,
};

pub(crate) const FIELD: &str = "palette-input";
const WIDTH: f32 = 576.0;
/// One line of the keys at the foot.
const HINTS: f32 = 22.0;
/// The icon of a thread's project, among the small words.
const UNDER: f32 = 16.0;

/// `commandPalette.toggle`: opens the palette, and closes it.
pub fn toggle(main: &mut Main, now: Millis, tx: &mut Tx) {
    if main.palette().is_some() {
        close(main, tx);
    } else {
        main.open_palette(now);
        tx.focus_when_shown(FIELD, false);
    }
}

/// `theme.select`: the palette on its list of themes.
pub fn open_themes(main: &mut Main, now: Millis, tx: &mut Tx) {
    main.open_palette(now);
    main.palette_enter(Page::Theme);
    tx.focus_when_shown(FIELD, false);
}

fn close(main: &mut Main, tx: &mut Tx) {
    main.close_palette();
    composer::focus(main, tx);
}

fn input(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.palette_input() {
            Some(input) => input,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn changed(app: &mut App, tx: &mut Tx) {
    let now = app.time();
    if let Some(due) = app.main_mut().and_then(|main| main.palette_changed(now)) {
        tx.wake_at_unix_key(crate::app::palette::WAKE, due);
    }
    if let Some(first) = commands(app).first()
        && let Some(main) = app.main_mut()
    {
        // Of other lists the first row stays lit, whichever it is: nobody chose it.
        if matches!(first, Command::Ports(_)) {
            main.palette_hold(first);
        }
        tx.scroll_into_view(row_key(0, first));
    }
    app.follow_ahead(now, tx);
}

/// Back to the list above, with what was typed there; false on the first page.
fn back(app: &mut App, tx: &mut Tx) -> bool {
    let went = app.main_mut().is_some_and(Main::palette_back);
    if went {
        changed(app, tx);
    }
    went
}

/// The button that stands where the sign of searching does, in a list inside another.
fn back_button(look: &Look) -> El {
    el().key("palette-back")
        .size(22.0, 22.0)
        .radius(6.0)
        .center()
        .role("button")
        .label("Back")
        .help("Back")
        .child(icon(&icons::ARROW_LEFT, 16.0).color(look.muted))
        .on_press(|app: &mut App, tx: &mut Tx| {
            if back(app, tx) {
                // The press took the keyboard from the field.
                tx.focus_when_shown(FIELD, false);
            }
        })
}

/// The rows' commands, in the order shown.
fn commands(app: &App) -> Vec<Command> {
    let Some(main) = app.main() else {
        return Vec::new();
    };
    let listed = app.palette_rows(main, app.now);
    let entries = listed.groups.into_iter().flat_map(|group| group.entries);
    entries.map(|entry| entry.command).collect()
}

/// What a row does about a thread's group, which is of no one server.
fn group(app: &mut App, tx: &mut Tx, thread: &str, way: GroupWay) {
    let server: Arc<str> = Arc::from(app.shown_server());
    let row = app.main().and_then(|main| main.view.shell.thread(thread));
    let was = row.and_then(|row| row.group.as_deref().map(|member| member.group.clone()));
    if let Some(main) = app.main_mut() {
        close(main, tx);
    }
    match way {
        GroupWay::Ask => app.ask_group(Asks::Add(vec![Grouping {
            server,
            thread: thread.to_owned(),
            was,
        }])),
        GroupWay::Join(group) => app.set_group(&server, thread, Some(&group)),
        GroupWay::Leave => app.set_group(&server, thread, None),
    }
}

/// Add, rename and remove of a saved server: they are the app's, not the shown server's.
fn of_environments(app: &mut App, tx: &mut Tx, command: Command) {
    let Some(main) = app.main_mut() else { return };
    close(main, tx);
    if let Command::RenameEnvironment(id) = &command {
        return app.ask_to_rename(id);
    }
    main.open_settings(crate::app::settings::Page::Environments);
    match command {
        Command::RemoveEnvironment(id) => app.ask_to_remove(Some(&id)),
        _ => app.add_environment(None),
    }
}

/// Does what a row says.
pub fn run(app: &mut App, tx: &mut Tx, command: Command) {
    if let Command::There(server, command) = command {
        if let Some(main) = app.main_mut() {
            close(main, tx);
        }
        app.open_there(&server, tx, |_| {});
        if app.shown_server() == server {
            run(app, tx, *command);
        }
        return;
    }
    match command {
        Command::Appearance(appearance) => app.set_appearance(appearance),
        Command::BlackChrome => app.set_black_chrome(),
        _ => {}
    }
    match &command {
        Command::Theme(id) => app.choose_theme(id),
        Command::ThemeEditor => app.toggle_theme_editor(),
        _ => {}
    }
    if let Command::Ports(act) = command {
        return crate::app::forwards::run(app, tx, act);
    }
    if let Command::AddEnvironment | Command::RenameEnvironment(_) | Command::RemoveEnvironment(_) =
        command
    {
        return of_environments(app, tx, command);
    }
    // A greyed row does nothing, and the palette stays.
    if matches!(command, Command::Off(_)) {
        return;
    }
    if let Command::Group(thread, way) = command {
        return group(app, tx, &thread, way);
    }
    let now = app.now;
    let snapshot = command == Command::TakeSnapShot;
    let update = command == Command::UpdateTalia;
    let Some(main) = app.main_mut() else { return };
    match command {
        Command::ChooseProject => return main.palette_enter(Page::NewThreadIn),
        Command::ChooseAppearance => return main.palette_enter(Page::Appearance),
        Command::ChooseTheme => return main.palette_enter(Page::Theme),
        Command::ChooseBeside => return main.palette_enter(Page::OpenBeside),
        Command::ChooseLayout => return main.palette_enter(Page::Layout),
        Command::ChooseSnooze => return main.palette_enter(Page::Snooze),
        Command::ChooseCopy => return main.palette_enter(Page::CopyOther),
        Command::ChooseGroup => return main.palette_enter(Page::Group),
        Command::ChooseAutoSettle => return main.palette_enter(Page::AutoSettle),
        _ => close(main, tx),
    }
    // The usage page lies over the panes: what is chosen would be under it.
    // How the app looks can be changed wherever one is.
    let looks = matches!(
        command,
        Command::Appearance(_)
            | Command::BlackChrome
            | Command::Theme(_)
            | Command::ThemeEditor
            | Command::ReportProblem
            | Command::Folders(_)
            | Command::ShortList(_)
    );
    if !looks && main.page() == Some(Shown::Usage) {
        main.close_page();
    }
    // What leads somewhere else leaves the settings behind; a dialog would be under them. The usage
    // takes their place itself, and asks before what is not saved is lost.
    if !looks
        && !matches!(
            command,
            Command::Settings(_) | Command::Setting(_) | Command::Usage
        )
        && main.settings_page().is_some()
    {
        main.close_settings();
    }
    match command {
        Command::NewThread(project) => main.new_thread_in(&project),
        Command::AddProject => app.add_project(),
        Command::ReportProblem => app.show_report_box(tx),
        Command::WithoutProject => app.new_without_project(tx),
        Command::GoToFile => browse_view::toggle_picker(main, tx),
        Command::SearchFiles => browse_view::toggle_search(main, tx),
        Command::Find => {
            let side = main.side_has_keyboard().map(str::to_owned);
            navigate_view::find_in_thread(main, side.as_deref(), tx);
        }
        Command::Pulls => main.open_page(Shown::Pulls),
        Command::Workflows => main.open_page(Shown::Workflows),
        Command::Issues => main.open_page(Shown::Issues),
        Command::Usage => main.open_usage(now),
        Command::Settings(page) => main.open_settings(page),
        Command::ProjectSettings(project) => main.set_up_project(&project),
        Command::Copy { value, done } => {
            tx.copy(value.clone());
            main.copied_reference(done, &value);
        }
        Command::LinkPull => main.open_link_dialog(),
        Command::LinkedItems => main.open_pulls(),
        Command::SplitTerminal(vertical) => {
            if main.split_terminal(vertical).is_some() {
                crate::composer::focus(main, tx);
            }
        }
        Command::RestartSession(thread) => main.restart_agent_session(&thread),
        Command::Act(thread, action) => main.row_action(&thread, action),
        Command::Thread(thread, message) => {
            main.open_at(&thread, message);
            if let Some(found) = main.take_found() {
                tx.scroll_center(found);
            }
        }
        Command::Project(project) => main.open_project(&project),
        Command::ChooseWorkspace => {
            main.open_draft_menu(Menu::Mode);
            choose::focus_list(main, tx, true);
            crate::pane_view::lists(app);
        }
        Command::Beside(letter) => {
            surfaces::open_beside(main, letter, tx);
        }
        Command::Layout("layout.splitRight") => {
            tabs_view::split(main, tx, Direction::Right);
        }
        Command::Layout("layout.splitDown") => {
            tabs_view::split(main, tx, Direction::Down);
        }
        Command::Layout(command) => {
            if main.lay_out(command) {
                tabs_view::focus(main, tx);
            }
        }
        Command::FocusArea(back) => {
            main.focus_area(back, tx);
        }
        Command::ShortcutSheet => {
            main.run_command("layout.shortcutSheet", now, tx);
        }
        Command::Snooze(thread, preset) => main.snooze(&thread, &preset, now),
        Command::SnoozeForm(thread) => main.open_snooze_form(&thread, now),
        Command::ContinueElsewhere(thread) => main.ask_move(&thread),
        Command::CopyOf(thread, what) => main.copy_of_thread(&thread, what, tx),
        Command::Menu(thread, item) => main.title_action(&thread, item),
        Command::AutoSettle(thread, enabled) => main.set_auto_settle(&thread, enabled),
        Command::Subagents => main.open_surface(Surface::Subagents),
        Command::NewProject => app.new_project(),
        // The dialog is one of the settings.
        Command::UseElsewhere => {
            main.open_settings(Settings::Access);
            main.open_mcp_wizard();
        }
        Command::PinProject(project, pinned) => main.pin_project(&project, pinned),
        Command::Folders(on) => main.keep_preference(crate::app::folders::ON, on.into()),
        Command::ShortList(on) => {
            let list = if on { short_list::SHORT } else { "cards" };
            main.keep_preference(short_list::CHOICE, list.into());
        }
        Command::Setting(id) => main.open_setting(id, tx),
        // Taken below: it needs the system's way, which the app holds.
        Command::TakeSnapShot
        | Command::UpdateTalia
        | Command::There(..)
        | Command::ChooseProject
        | Command::ChooseAppearance
        | Command::ChooseBeside
        | Command::ChooseLayout
        | Command::ChooseSnooze
        | Command::ChooseCopy
        | Command::ChooseGroup
        | Command::ChooseAutoSettle
        | Command::Group(..)
        | Command::Off(_)
        | Command::Appearance(_)
        | Command::BlackChrome
        | Command::Ports(_)
        | Command::ChooseTheme
        | Command::Theme(_)
        | Command::ThemeEditor
        | Command::AddEnvironment
        | Command::RenameEnvironment(_)
        | Command::RemoveEnvironment(_) => {}
    }
    if snapshot {
        app.take_snapshot();
    }
    if update {
        app.press_update();
    }
}

/// A row of the list of ports is keyed by what it does, not by where it stands: a press must not
/// reach another port because the list changed under it.
fn row_key(index: usize, command: &Command) -> String {
    match command {
        Command::Ports(act) => format!("palette-port-{act:?}"),
        _ => format!("palette-{index}"),
    }
}

/// The keys of the field.
fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.shift {
        return false;
    }
    match event.key {
        Key::Up | Key::Down => {
            let commands = commands(app);
            if let Some(main) = app.main_mut() {
                let from = main.palette_lit(commands.iter());
                main.palette_point(from);
                let next = main.palette_move(event.key == Key::Down, commands.len());
                if let Some(command) = commands.get(next) {
                    main.palette_hold(command);
                    tx.scroll_into_view(row_key(next, command));
                }
            }
            app.follow_ahead(app.time(), tx);
            true
        }
        Key::Enter => {
            let mut commands = commands(app);
            let at = app
                .main()
                .map_or(0, |main| main.palette_lit(commands.iter()));
            if at < commands.len() && !tx.key_repeat() {
                run(app, tx, commands.swap_remove(at));
            }
            true
        }
        Key::Escape => {
            // A held key says its press again, which neither steps back nor closes, as in the web
            // app.
            if !tx.key_repeat()
                && !back(app, tx)
                && let Some(main) = app.main_mut()
            {
                close(main, tx);
            }
            true
        }
        Key::Backspace if !tx.key_repeat() => {
            let main = app.main_mut();
            let empty = main
                .and_then(|main| main.palette())
                .is_some_and(|one| one.input.text.is_empty());
            empty && back(app, tx)
        }
        _ => false,
    }
}

/// How a binding reads, as the web app writes it (`formatShortcutLabel`).
fn label_of(shortcut: &Shortcut, mac: bool) -> String {
    let key = match shortcut.key.as_str() {
        " " => "Space".to_owned(),
        "escape" => "Esc".to_owned(),
        "arrowup" => "Up".to_owned(),
        "arrowdown" => "Down".to_owned(),
        "arrowleft" => "Left".to_owned(),
        "arrowright" => "Right".to_owned(),
        "pageup" => "PageUp".to_owned(),
        "pagedown" => "PageDown".to_owned(),
        key => {
            let mut letters = key.chars();
            let first = letters.next().map(|one| one.to_uppercase().to_string());
            first.unwrap_or_default() + letters.as_str()
        }
    };
    let meta = shortcut.meta || shortcut.primary && mac;
    let ctrl = shortcut.ctrl || shortcut.primary && !mac;
    let parts = [
        (ctrl, "⌃", "Ctrl"),
        (shortcut.alt, "⌥", "Alt"),
        (shortcut.shift, "⇧", "Shift"),
        (meta, "⌘", "Meta"),
    ];
    let held = parts.iter().filter(|part| part.0);
    if mac {
        held.map(|part| part.1).chain([key.as_str()]).collect()
    } else {
        let words: Vec<&str> = held.map(|part| part.2).chain([key.as_str()]).collect();
        words.join("+")
    }
}

/// The keys bound to `command` while the list of models is open.
pub(crate) fn keys_in_model_list(main: &Main, command: &str) -> Option<String> {
    let context = shortcuts::Context {
        mac: cfg!(target_os = "macos"),
        model_picker_open: true,
        ..shortcuts::Context::default()
    };
    keys_while(main, command, context)
}

/// The keys bound to `command` where `context` holds.
pub(crate) fn keys_while(
    main: &Main,
    command: &str,
    context: shortcuts::Context,
) -> Option<String> {
    let all = main.rules();
    Some(label_of(
        &*shortcuts::shown_while(&all, command, context)?,
        context.mac,
    ))
}

/// The keys bound to `command`, the last rule winning.
pub(crate) fn keys_of(main: &Main, command: &str) -> Option<String> {
    let all = main.rules();
    let mac = cfg!(target_os = "macos");
    Some(label_of(&*shortcuts::shown(&all, command, mac)?, mac))
}

fn sign_of(command: &Command) -> &'static Icon {
    match command {
        Command::Off(command) => sign_of(command),
        Command::Menu(_, Item::NewThread) => &icons::SQUARE_PEN,
        Command::Menu(_, Item::ShareWithGuest) => &icons::USER_PLUS,
        Command::Menu(..) => &icons::FOLDER,
        Command::ChooseGroup | Command::Group(..) => &icons::FOLDER,
        Command::ChooseAutoSettle | Command::AutoSettle(..) => &icons::ALARM,
        Command::Subagents => &icons::AGENT,
        Command::NewProject => &icons::FOLDER_PLUS,
        Command::UseElsewhere => &icons::PLUG,
        Command::NewThread(_) | Command::ChooseProject => &icons::SQUARE_PEN,
        Command::WithoutProject => &icons::MESSAGE_SQUARE,
        Command::GoToFile => &icons::FILE,
        Command::SearchFiles | Command::Find => &icons::SEARCH,
        Command::Pulls => &icons::PULL_REQUEST,
        Command::Workflows => &icons::WORKFLOW,
        Command::AddProject => &icons::FOLDER_PLUS,
        Command::Issues => &icons::CIRCLE_DOT,
        Command::Usage => &icons::CHART,
        Command::ChooseAppearance => &icons::MONITOR,
        Command::ReportProblem => &icons::BUG,
        Command::TakeSnapShot => &icons::CAMERA,
        Command::UpdateTalia => &icons::UPDATE,
        Command::ChooseTheme | Command::Theme(_) | Command::ThemeEditor => &icons::MONITOR,
        Command::BlackChrome => &icons::APP_WINDOW,
        Command::Appearance(appearance) => match appearance.dark() {
            None => &icons::MONITOR,
            Some(false) => &icons::SUN,
            Some(true) => &icons::MOON,
        },
        Command::Settings(_) => &icons::SETTINGS,
        Command::Ports(_) => &icons::PLUG,
        Command::Folders(_) | Command::ProjectSettings(_) | Command::Project(_) => &icons::FOLDER,
        Command::ShortList(_) => &icons::SIDEBAR,
        Command::Copy { .. } => &icons::LINK,
        Command::LinkPull | Command::LinkedItems => &icons::PULL_REQUEST,
        Command::SplitTerminal(_) => &icons::TERMINAL,
        Command::RestartSession(_) => &icons::RESET,
        Command::Act(_, action) => match action {
            RowAction::Pin => &icons::PIN,
            RowAction::Unpin => &icons::PIN_OFF,
            RowAction::Settle | RowAction::Unsettle => &icons::CIRCLE_CHECK,
            RowAction::MarkUnread => &icons::MAIL_OPEN,
            RowAction::Rename => &icons::PENCIL,
            RowAction::Archive => &icons::ARCHIVE,
            RowAction::Delete => &icons::TRASH,
            RowAction::Snooze => &icons::ALARM,
            RowAction::Wake => &icons::ALARM_OFF,
            RowAction::RegenerateTitle => &icons::SYNC,
            RowAction::CopyLink => &icons::LINK,
            RowAction::CopyOther => &icons::COPY,
        },
        Command::Thread(..) => &icons::MESSAGE_SQUARE,
        Command::There(_, command) => sign_of(command),
        Command::ChooseWorkspace => &icons::FOLDER,
        Command::ChooseBeside | Command::Beside(_) => &icons::COLUMNS,
        Command::ChooseLayout | Command::Layout(_) => &icons::COLUMNS,
        Command::FocusArea(_) | Command::ShortcutSheet => &icons::MONITOR,
        Command::ChooseSnooze | Command::Snooze(..) | Command::SnoozeForm(_) => &icons::ALARM,
        Command::ContinueElsewhere(_) => &icons::MONITOR,
        Command::ChooseCopy | Command::CopyOf(..) => &icons::COPY,
        Command::PinProject(_, true) => &icons::PIN,
        Command::PinProject(_, false) => &icons::PIN_OFF,
        Command::Setting(_) => &icons::SETTINGS,
        Command::AddEnvironment | Command::RenameEnvironment(_) | Command::RemoveEnvironment(_) => {
            &icons::SERVER
        }
    }
}

fn drawn(look: &Look, sign: &'static Icon) -> El {
    el().size(16.0, 16.0)
        .center()
        .child(icon(sign, 14.0).color(look.muted))
}

/// The provider's mark, as on the sidebar's rows.
pub(crate) fn mark(look: &Look, main: &Main, provider: &str) -> El {
    let drawn = el().size(16.0, 16.0).center();
    let driver = agent_sign::driver(main, provider);
    drawn.child(agent_sign::of_agent(
        look,
        main,
        Some(provider),
        driver,
        14.0,
    ))
}

/// What stands under or beside a thread's title, of the parts it has.
fn beside(first: Option<&str>, second: Option<&str>) -> Option<String> {
    let parts = [first, second].into_iter().flatten();
    let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
    (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
}

/// The cloud of a thread of another server than the shown one.
fn elsewhere(look: &Look, entry: &Entry) -> Option<El> {
    let there = matches!(entry.command, Command::There(..));
    there.then(|| icon(&icons::CLOUD, 12.0).color(look.faint))
}

/// The icon of the project a row is, or whose thread it is, on the server the row leads to.
fn project_sign(app: &App, look: &Look, main: &Main, command: &Command, size: f32) -> El {
    match command {
        Command::Off(command) => project_sign(app, look, main, command, size),
        Command::There(server, command) => match app.server_screen(server) {
            Some(there) => project_sign(app, look, there, command, size),
            None => el().size(size, size),
        },
        Command::Project(id) | Command::NewThread(id) => icon::of(look, main, id, size),
        Command::Thread(id, _) => icon::of_thread(look, main, id, size),
        _ => el(),
    }
}

/// The dot and the word of a thread's status, before its title.
fn pill(look: &Look, mark: Mark) -> Option<El> {
    let words = palette::pill(mark)?;
    let ink = glance_view::ink_of(look, mark);
    let pill = row()
        .gap(4.0)
        .mr(6.0)
        .items_center()
        .child(el().size(6.0, 6.0).radius(3.0).fill(ink))
        .child(text(words).font(TINY).color(ink));
    Some(pill)
}

fn title(look: &Look, entry: &Entry) -> El {
    let words = row()
        .items_center()
        .min_w(0.0)
        .children(entry.status.and_then(|mark| pill(look, mark)))
        .child(
            text(entry.title.clone())
                .font(SMALL)
                .color(look.text)
                .min_w(0.0)
                .truncate(),
        );
    if entry.strong.is_empty() {
        words
    } else {
        words.child(
            text(entry.strong.clone())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate(),
        )
    }
}

fn dim(look: &Look, words: &str) -> El {
    text(words.to_owned())
        .font(TINY)
        .color(look.muted)
        .truncate()
}

fn time(look: &Look, words: &str) -> El {
    el().min_w(52.0)
        .items_end()
        .child(text(words.to_owned()).font(TINY).color(look.faint))
}

/// One key, or a whole binding in one cap where a row has little room for it.
pub(crate) fn keycap(look: &Look, words: &str) -> El {
    Keys::new([words]).build(look.paint())
}

fn line(
    app: &App,
    main: &Main,
    dark: bool,
    entry: &Entry,
    query: &str,
    index: usize,
    lit: bool,
) -> El {
    let look = app.look(dark);
    let name = entry.spoken();
    let mut line = row()
        .key(row_key(index, &entry.command))
        .role("option")
        .checked(lit)
        .label(name)
        .min_h(32.0)
        .px(8.0)
        .py(6.0)
        .gap(8.0)
        .items_center()
        .radius(8.0);
    let grow = || row().grow(1.0).min_w(0.0).gap(8.0).items_center();
    let stack = || col().grow(1.0).min_w(0.0).gap(2.0);
    let off = matches!(entry.command, Command::Off(_));
    line = match &entry.shape {
        Shape::Action {
            under,
            current,
            keys,
            more,
        } => {
            let under = match &entry.machine {
                Some(machine) if under.is_empty() => machine,
                _ => under,
            };
            let words = grow()
                .child(title(look, entry))
                .children((!under.is_empty()).then(|| dim(look, under)));
            line.child(drawn(look, sign_of(&entry.command)))
                .child(words)
                .children(current.then(|| dim(look, "Current")))
                .children(theme_previews::dots(main, &entry.command))
                .children(
                    keys.and_then(|command| keys_of(main, command))
                        .map(|keys| dim(look, &keys)),
                )
                .children(more.then(|| drawn(look, &icons::CHEVRON)))
        }
        Shape::Project { root } => {
            let under = match &entry.machine {
                Some(machine) if root.is_empty() => machine,
                _ => root,
            };
            let words = grow()
                .child(title(look, entry))
                .children((!under.is_empty()).then(|| dim(look, under)));
            line.child(project_sign(app, look, main, &entry.command, 16.0))
                .child(words)
        }
        Shape::Recent {
            provider,
            branch,
            time: when,
        } => {
            let under = beside(entry.machine.as_deref(), branch.as_deref());
            line.child(mark(look, main, provider))
                .child(
                    grow()
                        .child(title(look, entry))
                        .child(project_sign(app, look, main, &entry.command, UNDER))
                        .children(under.map(|under| dim(look, &under))),
                )
                .children(elsewhere(look, entry))
                .child(time(look, when))
        }
        Shape::Thread {
            project,
            time: when,
            why,
        } => line
            .items_start()
            .child(drawn(look, sign_of(&entry.command)))
            .child(
                stack()
                    .child(title(look, entry))
                    .child(
                        row()
                            .gap(4.0)
                            .items_center()
                            .child(project_sign(app, look, main, &entry.command, UNDER))
                            .children(
                                beside(Some(project), entry.machine.as_deref())
                                    .map(|under| dim(look, &under)),
                            ),
                    )
                    .children(why.as_deref().map(|why| dim(look, why))),
            )
            .children(elsewhere(look, entry))
            .child(time(look, when)),
        Shape::Message {
            project,
            time: when,
            hit,
        } => line
            .items_start()
            .child(drawn(look, sign_of(&entry.command)))
            .child(
                stack()
                    .child(
                        row()
                            .gap(8.0)
                            .items_center()
                            .child(title(look, entry).grow(1.0))
                            .child(project_sign(app, look, main, &entry.command, UNDER))
                            .children(
                                beside(Some(project), entry.machine.as_deref())
                                    .map(|under| dim(look, &under)),
                            ),
                    )
                    .child(find_view::excerpt(look, hit, query)),
            )
            .children(elsewhere(look, entry))
            .child(time(look, when)),
    };
    if off {
        line = line.aria_disabled(true).opacity(0.5);
    }
    let (command, hovered) = (entry.command.clone(), entry.command.clone());
    let line = line
        .on_press(move |app: &mut App, tx: &mut Tx| run(app, tx, command.clone()))
        // Only a pointer that moves lights a row: one that rests where the list comes up, or where
        // it changes with what is typed, would choose what Return runs.
        .on_pointer_move_local(move |app: &mut App, _: PointerEvent, tx: &mut Tx| {
            match app.main_mut().filter(|_| !lit) {
                Some(main) => {
                    main.palette_point(index);
                    main.palette_hold(&hovered);
                    app.follow_ahead(app.time(), tx);
                }
                None => tx.live_only(),
            }
        });
    if lit { line.fill(look.hover) } else { line }
}

pub(crate) fn hint(look: &Look, keys: &[&str], does: &str) -> El {
    row()
        .gap(4.0)
        .items_center()
        .child(Keys::new(keys.iter().copied()).build(look.paint()))
        .child(text(does.to_owned()).font(TINY).color(look.muted))
}

/// The keys at the foot of a dialog, one line of them: what has no room beside the words at its end
/// is left out whole.
pub(crate) fn hints(all: impl IntoIterator<Item = El>) -> El {
    row()
        .key("hints")
        .grow(1.0)
        .shrink()
        .flex_basis(0.0)
        .min_w(0.0)
        .h(HINTS)
        .gap(12.0)
        .items_center()
        .flex_wrap()
        .clip_rounded(0.0)
        .children(all)
}

pub fn overlay(app: &App, main: &Main, dark: bool) -> Option<El> {
    let palette = main.palette()?;
    let look = app.look(dark);
    let listed = app.palette_rows(main, app.now);
    let rows: usize = listed.groups.iter().map(|group| group.entries.len()).sum();
    let commands: Vec<&Command> = (listed.groups.iter())
        .flat_map(|group| group.entries.iter().map(|entry| &entry.command))
        .collect();
    let highlighted = main.palette_lit(commands.into_iter());
    let deeper = palette.page != Page::Root;
    let placeholder = if deeper {
        "Search..."
    } else {
        "Search threads, projects, and commands…"
    };
    let field = TextInput::new(&palette.input)
        .label(placeholder)
        .placeholder(placeholder)
        .width(None)
        .height(36.0)
        .text_style(SMALL)
        .leading_icon_size(16.0)
        .plain()
        .on_change(changed)
        .on_edit(input);
    let field = match deeper {
        true => field.leading(back_button(look)),
        false => field.leading_icon(&icons::SEARCH),
    };
    let field = field
        .build(&look.kit)
        .key(FIELD)
        .autofocus()
        .on_key_preview(key);
    let mut at = 0;
    let mut list = Vec::new();
    for group in &listed.groups {
        list.push(
            row()
                .key(format!("palette-group-{}-{at}", group.label))
                .px(8.0)
                .pt(if at == 0 { 2.0 } else { 8.0 })
                .pb(4.0)
                .child(text(group.label).font(TINY_MEDIUM).color(look.muted)),
        );
        for entry in &group.entries {
            let lit = at == highlighted;
            list.push(line(app, main, dark, entry, &listed.hit_query, at, lit));
            at += 1;
        }
    }
    if rows == 0 {
        let words = match listed.searching {
            Some(crate::app::find::Empty::Searching) => "Searching thread messages…",
            Some(crate::app::find::Empty::Failed) => "Couldn't search thread messages.",
            _ if palette.input.text.trim_start().starts_with('>') => "No matching actions.",
            _ => "No matching commands, projects, or threads.",
        };
        list.push(
            col()
                .key("palette-empty")
                .py(32.0)
                .items_center()
                .child(text(words).font(SMALL).color(look.muted).wrap()),
        );
    }
    let searching = listed.searching == Some(crate::app::find::Empty::Searching) && rows > 0;
    let footer = row()
        .key("palette-foot")
        .px(12.0)
        .h(40.0)
        .gap(12.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .child(hints(
            [
                Some(hint(look, &["↑", "↓"], "Navigate")),
                Some(hint(look, &["Enter"], "Select")),
                deeper.then(|| hint(look, &["Backspace"], "Back")),
                Some(hint(look, &["Esc"], if deeper { "Back" } else { "Close" })),
            ]
            .into_iter()
            .flatten(),
        ))
        .children(searching.then(|| {
            text("Searching messages…")
                .font(TINY_MEDIUM)
                .color(look.muted)
        }));
    let panel = col()
        .key("palette")
        .role("dialog")
        .label("Command palette")
        .w(WIDTH)
        .max_w_full()
        .radius(16.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal_tx(true, |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                close(main, tx);
            }
        })
        .child(
            row()
                .px(8.0)
                .py(6.0)
                .gap(8.0)
                .items_center()
                .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
                .child(col().grow(1.0).min_w(0.0).child(field))
                .child(keycap(look, "Esc")),
        )
        .child(
            col()
                .key("palette-list")
                .role("listbox")
                .label("Results")
                .max_h(400.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .px(6.0)
                .py(6.0)
                .children(list),
        )
        .child(footer);
    Some(
        col()
            .key("palette-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .px(16.0)
            .pt(96.0)
            .fill(Color::BLACK.alpha(if dark { 0.45 } else { 0.2 }))
            .hit()
            .child(panel),
    )
}
