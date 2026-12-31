//! What stands beside a thread's conversation, in panes of its own: what each of these tabs shows,
//! and the rows of a new tab that open them (`SurfaceHost`, `SurfaceLauncher`). Another kind needs
//! an arm in [`body`] and [`sign`] and, to be opened from a new tab, an [`Opens`] in [`offers`].

use rune::{El, Icon, Key, KeyEvent, Mods, Tx, col, el, icon, row, text};
use talia_native_client::browser_settings::profiles::{self, Profile};
use talia_native_parts::button::{IconButton, Square, Variant};

use crate::app::right::Surface;
use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::palette_view::keycap;
use crate::{browser_view, diff_panel, icons, keys, tabs_view, terminal_view};

/// What such a pane draws on, which has the keyboard where nothing in it asks for it.
pub const PANEL: &str = "panel";

/// The sign of a surface.
#[must_use]
pub fn sign(surface: &Surface) -> &'static Icon {
    match surface {
        Surface::Side(_) => &icons::MESSAGES,
        Surface::Diff => &icons::DIFF,
        Surface::Terminal(_) => &icons::TERMINAL,
        Surface::File(_) | Surface::Attachment { .. } => &icons::FILE,
        Surface::Files => &icons::FOLDER_TREE,
        Surface::PullRequest { .. } => &icons::PULL_REQUEST,
        Surface::Issue { .. } => &icons::CIRCLE_DOT,
        Surface::Browser(_) => &icons::GLOBE,
        Surface::Device(_) => &icons::PHONE,
        Surface::PullRequests => &icons::LINK,
        Surface::Subagents => &icons::AGENT,
        Surface::Linked { .. } => &icons::AGENT,
    }
}

/// What the keyboard goes to when the pane with it shows this.
#[must_use]
pub fn field(main: &Main, surface: &Surface) -> String {
    match surface {
        Surface::Terminal(tab) => terminal_view::key(&main.terminal_active(tab)),
        Surface::Side(thread) => format!("side-field-{thread}"),
        Surface::Browser(tab) if main.is_blank_page(tab) => crate::app::browser::ADDRESS.to_owned(),
        // `data-workspace-focus-default` of `FileBrowserPanel`.
        Surface::Files => crate::browse_view::FILTER.to_owned(),
        _ => PANEL.to_owned(),
    }
}

/// What a tab holds, in a pane `wide` points across.
pub fn body(app: &App, main: &Main, dark: bool, surface: &Surface, wide: f32) -> El {
    let look = app.look(dark);
    match surface {
        Surface::Side(thread) => crate::forks_view::side_pane(app, main, dark, thread),
        Surface::Linked {
            machine, thread, ..
        } => crate::linked_view::pane(app, main, dark, machine, thread),
        Surface::Diff => diff_panel::view(app, main, dark, wide),
        Surface::Terminal(terminal) => terminal_view::body(app, main, dark, terminal),
        Surface::File(path) => crate::browse_view::file_tab(app, main, dark, path, wide),
        Surface::Files => crate::browse_view::panel(app, main, dark),
        Surface::Attachment { id, name } => crate::attached_view::view(app, main, dark, id, name),
        Surface::Browser(tab) => browser_view::view(look, main, tab, app.downloads.is_some()),
        Surface::Device(tab) => {
            crate::devices_view::view(look, main, tab.as_ref(), app.downloads.is_some())
        }
        Surface::Issue { id, .. } => crate::issues_view::issue(app, main, dark, id, true),
        Surface::PullRequest { .. } => crate::pull_code_view::page(app, main, dark, wide),
        Surface::PullRequests => crate::thread_pulls_view::panel(app, main, dark),
        Surface::Subagents => crate::forks_view::subagents(app, main, dark),
    }
}

/// What lies over the whole pane: the lists of the Diff tab.
pub fn over(app: &App, main: &Main, dark: bool, surface: &Surface) -> Vec<El> {
    match surface {
        Surface::Diff => diff_panel::menu(app, main, dark),
        _ => Vec::new(),
    }
}

/// One thing that a new tab opens for its thread, by its letter.
struct Opens {
    letter: char,
    sign: &'static Icon,
    title: &'static str,
    /// Which one, or how many.
    detail: String,
}

/// What can be opened for the thread of the pane (`SURFACE_LAUNCHER_ENTRIES`). What cannot is left
/// out, as in the web app.
fn offers(main: &Main) -> Vec<Opens> {
    let mut offers = Vec::new();
    let mut offer = |there: bool, letter, sign, title, detail: String| {
        if there {
            offers.push(Opens {
                letter,
                sign,
                title,
                detail,
            });
        }
    };
    let none = String::new;
    let linked = main.linked_pulls().len();
    let pull = main.thread_pull().map(|pull| format!("#{}", pull.number));
    let place = main.terminal_place().is_some();
    let folder = main.project_folder().is_some();
    let side = main.side_chats_offered() && main.side_chat_unavailable().is_none();
    offer(
        main.browser_supported(),
        'b',
        &icons::GLOBE,
        "Browser",
        none(),
    );
    offer(place, 't', &icons::TERMINAL, "Terminal", none());
    offer(folder, 'f', &icons::FOLDER_TREE, "Files", none());
    let repository = main.diff_offered();
    offer(repository, 'd', &icons::DIFF, "Diff", none());
    let sign = &icons::PULL_REQUEST;
    if linked > 1 {
        offer(true, 'p', sign, "Pull requests", linked.to_string());
    } else {
        offer(
            pull.is_some(),
            'p',
            sign,
            "Pull request",
            pull.unwrap_or_default(),
        );
        // The web app opens these from the thread's card only.
        offer(
            main.links_pulls(),
            'l',
            &icons::LINK,
            "Linked items",
            none(),
        );
    }
    offer(true, 'm', &icons::PHONE, "Device", none());
    let subagents = main.has_subagents();
    offer(subagents, 'a', &icons::AGENT, "Subagents", none());
    offer(side, 's', &icons::MESSAGES, "Side chat", none());
    offers
}

/// Opens it for the thread of the pane. What has yet to be made gives the key of its field, which
/// waits for the keyboard.
fn open(main: &mut Main, letter: char) -> Option<String> {
    match letter {
        'b' => main.new_browser_tab(None),
        't' => main.new_terminal(),
        'f' => main.open_surface(Surface::Files),
        'd' => main.open_diff(),
        'p' if main.linked_pulls().len() > 1 => main.open_surface(Surface::PullRequests),
        'p' => main.open_pull(),
        'l' => main.open_surface(Surface::PullRequests),
        's' => {
            let made = main.new_side_chat(String::new())?;
            return Some(field(main, &Surface::Side(made)));
        }
        'a' => main.open_surface(Surface::Subagents),
        'm' => main.open_surface(Surface::Device(None)),
        _ => {}
    }
    None
}

/// What can be opened beside the conversation now: the letter and the name.
pub(crate) fn beside(main: &Main) -> Vec<(char, &'static str)> {
    let offers = offers(main).into_iter();
    offers.map(|one| (one.letter, one.title)).collect()
}

/// Opens what a letter of [`beside`] stands for.
pub(crate) fn open_beside(main: &mut Main, letter: char, tx: &mut Tx) {
    let made = open(main, letter);
    give_keyboard(main, made, tx);
}

fn give_keyboard(main: &Main, made: Option<String>, tx: &mut Tx) {
    match made {
        // Of a thread that is still being made: its pane is not known, and the key is its own.
        Some(field) => tx.focus_when_shown(field, false),
        None => tabs_view::focus(main, tx),
    }
}

/// Opens something in the place of the new tab, or with `turned` in the other place: from the tabs
/// in the side panel, and from there in a tab.
pub(crate) fn in_launcher(main: &mut Main, turned: bool, open: impl FnOnce(&mut Main)) {
    match turned.then(|| main.turn_launcher()).flatten() {
        Some(pane) => {
            main.in_pane(pane, open);
        }
        None => open(main),
    }
}

fn choose(main: &mut Main, letter: char, turned: bool, tx: &mut Tx) {
    in_launcher(main, turned, |main| {
        let made = main.from_launcher(|main| open(main, letter)).flatten();
        give_keyboard(main, made, tx);
    });
}

/// A row of a new tab: a press opens what it stands for there, and with Shift, or on the button
/// that comes under the pointer, in the other place. `keys`: what stands at the end otherwise.
pub(crate) fn opens(
    look: &Look,
    main: &Main,
    row: El,
    keys: Option<El>,
    open: impl Fn(&mut App, bool, &mut Tx) + Clone + 'static,
) -> El {
    let (plain, turned, button) = (open.clone(), open.clone(), open);
    let row = row
        .on_press(move |app: &mut App, tx: &mut Tx| plain(app, false, tx))
        .on_press_with(Mods::SHIFT, move |app: &mut App, tx: &mut Tx| {
            turned(app, true, tx);
        });
    let (sign, words) = if main.is_side_pane() {
        (&icons::APP_WINDOW, "Open in a tab (Shift)")
    } else {
        (&icons::PANEL_RIGHT, "Open in the side panel (Shift)")
    };
    let button = IconButton::new(sign, words)
        .size(Square::Xs)
        .variant(Variant::GhostMuted)
        .help(words)
        .build(look.paint())
        .key("other-place")
        // The row is the stop of the keyboard, where Shift does the same.
        .focusable(false)
        .group_opacity(0.0, 1.0)
        .on_press(move |app: &mut App, tx: &mut Tx| button(app, true, tx));
    row.hover_group().child(button).children(keys)
}

/// The least room for two columns (`SurfaceLauncherGrid`).
const TWO_COLUMNS: f32 = 428.0;

/// The row that an arrow key goes to from the one with the keyboard, or from the tab around them
/// (`moveLauncherFocus`): up and down stay in the column and go round, left and right go to the
/// one before and the one after.
#[must_use]
pub fn neighbour<'a>(
    lines: &'a [Vec<String>],
    focused: Option<&str>,
    event: &KeyEvent,
) -> Option<&'a str> {
    let mods = event.mods;
    if mods.cmd || mods.ctrl || mods.alt {
        return None;
    }
    let forward = matches!(event.key, Key::Down | Key::Right);
    let vertical = matches!(event.key, Key::Down | Key::Up);
    let mut keys = lines.iter().flatten();
    match event.key {
        Key::Up | Key::Down | Key::Left | Key::Right => {}
        // The web app has these two in its menus, not here.
        Key::Home => return keys.next().map(String::as_str),
        Key::End => return keys.next_back().map(String::as_str),
        _ => return None,
    }
    let all: Vec<(usize, usize, &str)> = { lines.iter().enumerate() }
        .flat_map(|(at, line)| {
            let keys = line.iter().enumerate();
            keys.map(move |(column, key)| (at, column, key.as_str()))
        })
        .collect();
    // So many further, and from the end to the beginning.
    let step = |at: usize, by: usize, of: usize| {
        if forward {
            (at + by) % of
        } else {
            (at + of - by) % of
        }
    };
    let Some(here) = focused.and_then(|key| all.iter().position(|one| one.2 == key)) else {
        let end = if forward { all.first() } else { all.last() };
        return end.map(|one| one.2);
    };
    let (line, column, own) = all[here];
    if !vertical {
        return Some(all[step(here, 1, all.len())].2);
    }
    // A row over the whole width is above and below both columns.
    let paired = lines.iter().any(|line| line.len() > 1);
    let half = |line: &[String]| paired && line.iter().all(|key| key.starts_with("open:"));
    let mut others = (1..lines.len()).map(|by| &lines[step(line, by, lines.len())]);
    let next = others.find_map(|other| {
        let both = half(other) && half(&lines[line]);
        other.get(if both { column } else { 0 })
    });
    Some(next.map_or(own, String::as_str))
}

/// "Open for <thread>": what a new tab opens besides a thread, with the keys of its lines.
pub fn launcher(look: &Look, main: &Main, room: f32) -> Option<(El, Vec<Vec<String>>)> {
    let pane = main.launcher_pane()?;
    let (offers, title) = main.with_pane(pane, |main| {
        let title = main.thread_row().map(|row| row.title.clone());
        (offers(main), title)
    })?;
    let title = title.unwrap_or_else(|| "New thread".to_owned());
    let profiles = profiles::all(main.device());
    let listed = main.browser_settings.profiles.listed;
    let columns = if room < TWO_COLUMNS { 1 } else { 2 };
    let lines: Vec<Vec<char>> = (offers.chunks(columns))
        .map(|line| line.iter().map(|one| one.letter).collect())
        .collect();
    let mut cells = offers.into_iter().map(|one| {
        let letter = one.letter.to_ascii_uppercase().to_string();
        let letter = text(letter).font(TINY).color(look.muted);
        cell(look, main, one, letter)
            .h(34.0)
            .grow(1.0)
            .flex_basis(0.0)
    });
    let (mut rows, mut keys) = (Vec::new(), Vec::new());
    for letters in lines {
        let mut line: Vec<El> = cells.by_ref().take(letters.len()).collect();
        // One alone is as wide as those above it.
        while line.len() < columns {
            line.push(el().px(10.0).grow(1.0).flex_basis(0.0));
        }
        // By key: the profiles come and go between two lines.
        let name: String = letters.iter().collect();
        rows.push(row().key(format!("line:{name}")).gap(28.0).children(line));
        keys.push(letters.iter().map(|one| format!("open:{one}")).collect());
        // Under the line of "Browser", over the whole width.
        if letters.contains(&'b') {
            for (key, line) in in_profile(look, main, &profiles, listed) {
                rows.push(line);
                keys.push(vec![key]);
            }
        }
    }
    let head = row()
        .px(10.0)
        .pb(4.0)
        .gap(4.0)
        .child(text("Open for").font(TINY).color(look.muted))
        .child(
            text(title)
                .font(TINY)
                .color(look.text)
                .truncate()
                .min_w(0.0),
        );
    let view = col()
        .key("launcher")
        .role("group")
        .label("Open a surface")
        .gap(2.0)
        .child(head)
        .children(rows);
    Some((view, keys))
}

/// One line of what can be opened, without its height and width. `letter`: its key, as drawn.
fn cell(look: &Look, main: &Main, one: Opens, letter: El) -> El {
    let key = one.letter;
    let label = format!("{} {}", one.title, one.detail);
    let detail = (!one.detail.is_empty()).then(|| text(one.detail).font(TINY).color(look.muted));
    let line = row()
        .key(format!("open:{key}"))
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(label.trim_end().to_owned())
        .min_w(0.0)
        .px(10.0)
        .gap(10.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(one.sign, 16.0).color(look.muted))
        .child(text(one.title).font(SMALL_MEDIUM).color(look.text))
        .child(el().grow(1.0))
        .children(detail);
    opens(look, main, line, Some(letter), move |app, turned, tx| {
        if let Some(main) = app.main_mut() {
            choose(main, key, turned, tx);
        }
    })
}

/// What the empty side pane offers for its thread, one under the other (`RightPanelEmptyState`),
/// with the keys of its lines.
pub fn empty_panel(look: &Look, main: &Main) -> Option<(Vec<El>, Vec<Vec<String>>)> {
    let pane = main.launcher_pane()?;
    let offers = main.with_pane(pane, |main| {
        let mut offers = offers(main);
        // Without any the thread's card is where the first is linked.
        let linked = !main.linked_pulls().is_empty() || !main.linked_issues().is_empty();
        offers.retain(|one| one.letter != 'l' || linked);
        offers
    })?;
    let profiles = profiles::all(main.device());
    let listed = main.browser_settings.profiles.listed;
    let (mut rows, mut keys) = (Vec::new(), Vec::new());
    for one in offers {
        let browser = one.letter == 'b';
        let letter = keycap(look, &one.letter.to_ascii_uppercase().to_string());
        keys.push(vec![format!("open:{}", one.letter)]);
        rows.push(cell(look, main, one, letter).h(32.0).w_full());
        if browser && profiles.len() > 1 {
            for (key, line) in in_profile(look, main, &profiles, listed) {
                rows.push(line);
                keys.push(vec![key]);
            }
        }
    }
    Some((rows, keys))
}

/// Under "Browser": a tab in another profile than the default one.
fn in_profile(look: &Look, main: &Main, all: &[Profile], listed: bool) -> Vec<(String, El)> {
    let line = |key: &str, label: String| {
        row()
            .key(key.to_owned())
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(label.clone())
            .h(28.0)
            .px(36.0)
            .items_center()
            .radius(8.0)
            .hover_fill(look.hover)
            .child(text(label).font(TINY).color(look.muted))
    };
    let toggle = line("open-profiles", "Browser in a profile\u{2026}".to_owned())
        .checked(listed)
        .on_press(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                let listed = &mut main.browser_settings.profiles.listed;
                *listed = !*listed;
            }
        });
    let each = all.iter().filter(|_| listed).map(|one| {
        let id = one.id.clone();
        let key = format!("open-profile:{id}");
        let drawn = line(&key, one.name.clone()).child(el().grow(1.0));
        let shown = opens(look, main, drawn, None, move |app, turned, tx| {
            let Some(main) = app.main_mut() else { return };
            main.browser_settings.profiles.listed = false;
            in_launcher(main, turned, |main| {
                main.from_launcher(|main| main.new_browser_tab_in_profile(&id));
                give_keyboard(main, None, tx);
            });
        });
        (key, shown)
    });
    let toggle = ("open-profiles".to_owned(), toggle);
    std::iter::once(toggle).chain(each).collect()
}

/// A letter while the new tab has the keyboard (`useSurfaceLauncherKeys`), with Shift for the other
/// place.
fn launcher_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    let there = tx.focused().is_some_and(|key| {
        key == tabs_view::NEW_TAB || key.starts_with("open:") || key.starts_with("open-profile")
    });
    if !there || mods.cmd || mods.ctrl || mods.alt {
        return false;
    }
    let Some((main, letter)) = app.main_mut().zip(keys::letter(event)) else {
        return false;
    };
    let known = opens_with(main, event);
    if known {
        choose(main, letter, mods.shift, tx);
    }
    known
}

/// Whether the shown new tab opens something with this letter.
pub(crate) fn opens_with(main: &Main, event: &KeyEvent) -> bool {
    let Some((pane, letter)) = main.launcher_pane().zip(keys::letter(event)) else {
        return false;
    };
    let offered = |main: &Main| offers(main).iter().any(|one| one.letter == letter);
    main.with_pane(pane, offered) == Some(true)
}

/// `rightPanel.toggle`: what stands beside the conversation goes away or comes back. Where nothing
/// ever was, it is what can be opened, or the tab of "Side pane opens on".
pub(crate) fn toggle(main: &mut Main, tx: &mut Tx) {
    main.turn_side_pane();
    tabs_view::focus(main, tx);
}

/// `rightPanel.toggleMaximized`: what stands beside the conversation fills the window, or every
/// pane comes back.
pub(crate) fn toggle_fill(main: &mut Main, tx: &mut Tx) -> bool {
    let done = main.toggle_side_fill(|main| toggle(main, tx));
    if done {
        tabs_view::focus(main, tx);
    }
    done
}

/// `terminal.toggle`, also from the empty side pane, for its thread.
pub(crate) fn toggle_terminal(main: &mut Main, tx: &mut Tx) {
    let pane = main.panel_pane().unwrap_or_else(|| main.pane());
    if main.in_pane(pane, Main::toggle_terminal) == Some(true) {
        tabs_view::focus(main, tx);
    }
}

/// Opens something in the empty side pane that has the keyboard, or else for the pane's thread.
fn open_here(main: &mut Main, open: impl FnOnce(&mut Main)) {
    if main.empty_panel_of().is_some() {
        main.from_launcher(open);
    } else {
        open(main);
    }
}

pub(crate) fn toggle_diff(main: &mut Main, tx: &mut Tx) {
    if !main.toggle_tab_of(&Surface::Diff) {
        open_here(main, Main::open_diff);
    }
    tabs_view::focus(main, tx);
}

pub(crate) fn toggle_linked(main: &mut Main, tx: &mut Tx) -> bool {
    if !main.links_pulls() {
        return false;
    }
    if !main.toggle_tab_of(&Surface::PullRequests) {
        main.open_surface(Surface::PullRequests);
    }
    tabs_view::focus(main, tx);
    true
}

/// `preview.toggle`: the thread's page is shown or put away.
pub(crate) fn toggle_preview(main: &mut Main, tx: &mut Tx) -> bool {
    if main.new_draft().is_some() || !main.browser_supported() {
        return false;
    }
    match main.browser_to_toggle() {
        Some(page) => {
            if !main.toggle_tab_of(&page) {
                main.open_surface(page);
            }
        }
        None => main.new_browser_tab(None),
    }
    tabs_view::focus(main, tx);
    true
}

/// The letters of a new tab, Escape for the Diff tab's open list, and copying its selected lines.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if launcher_key(app, event, tx) {
        return true;
    }
    let mods = event.mods;
    let shown = |main: &&mut Main| main.surface() == Some(&Surface::Diff);
    let Some(main) = app.main_mut().filter(shown) else {
        return false;
    };
    if event.key == Key::Escape {
        return main.diff_mut().menu.take().is_some();
    }
    if keys::letter(event) != Some('c') || !(mods.cmd || mods.ctrl) || mods.shift || mods.alt {
        return false;
    }
    // Marked words are copied by themselves, also where lines were chosen before them.
    if tx.text_selection().is_some() {
        return false;
    }
    // Lines of the diff that are selected, while nothing else has taken the key.
    let Some(lines) = main.diff().view.selected_text() else {
        return false;
    };
    tx.copy(lines);
    true
}
