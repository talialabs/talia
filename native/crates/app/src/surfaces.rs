//! What stands beside a thread's conversation, in panes of its own: what each of these tabs shows,
//! and the rows of a new tab that open them (`SurfaceHost`, `SurfaceLauncher`). Another kind needs
//! an arm in [`body`] and [`sign`] and, to be opened from a new tab, an [`Opens`] in [`offers`].

use rune::{El, Icon, Key, KeyEvent, Tx, col, el, icon, row, text};
use talia_native_client::browser_settings::profiles::{self, Profile};

use crate::app::right::Surface;
use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY};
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
    let repository = main.own_changes().is_some();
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
    offer(side, 's', &icons::MESSAGES, "Side chat", none());
    let subagents = main.has_subagents();
    offer(subagents, 'a', &icons::AGENT, "Subagents", none());
    offer(true, 'm', &icons::PHONE, "Device", none());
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

/// Opens it in the place of the new tab.
fn choose(main: &mut Main, letter: char, tx: &mut Tx) {
    let made = main.from_launcher(|main| open(main, letter)).flatten();
    give_keyboard(main, made, tx);
}

/// "Open for <thread>": what a new tab opens besides a thread.
pub fn launcher(look: &Look, main: &Main) -> Option<El> {
    let pane = main.launcher_pane()?;
    let (offers, title) = main.with_pane(pane, |main| {
        let title = main.thread_row().map(|row| row.title.clone());
        (offers(main), title)
    })?;
    let title = title.unwrap_or_else(|| "New thread".to_owned());
    let profiles = profiles::all(main.device());
    let listed = main.browser_settings.profiles.listed;
    let letters: Vec<char> = offers.iter().map(|one| one.letter).collect();
    let rows = offers.into_iter().map(|one| {
        let letter = one.letter;
        let label = format!("{} {}", one.title, one.detail);
        row()
            .key(format!("open:{letter}"))
            .role("button")
            .focusable(true)
            .label(label.trim_end().to_owned())
            .h(34.0)
            .px(10.0)
            .gap(10.0)
            .radius(8.0)
            .items_center()
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    choose(main, letter, tx);
                }
            })
            .child(icon(one.sign, 16.0).color(look.muted))
            .child(text(one.title).font(SMALL_MEDIUM).color(look.text))
            .child(el().grow(1.0))
            .children(
                (!one.detail.is_empty()).then(|| text(one.detail).font(TINY).color(look.muted)),
            )
            .child(
                text(letter.to_ascii_uppercase().to_string())
                    .font(TINY)
                    .color(look.muted),
            )
    });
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
    let rows: Vec<El> = rows
        .zip(letters)
        .flat_map(|(row, letter)| {
            let inside = (letter == 'b').then(|| in_profile(look, &profiles, listed));
            std::iter::once(row).chain(inside.into_iter().flatten())
        })
        .collect();
    Some(
        col()
            .key("launcher")
            .role("group")
            .label("Open a surface")
            .gap(2.0)
            .child(head)
            .children(rows),
    )
}

/// Under "Browser": a tab in another profile than the default one.
fn in_profile(look: &Look, all: &[Profile], listed: bool) -> Vec<El> {
    let line = |key: String, label: String| {
        row()
            .key(key)
            .role("button")
            .focusable(true)
            .label(label.clone())
            .h(28.0)
            .px(36.0)
            .items_center()
            .radius(8.0)
            .hover_fill(look.hover)
            .child(text(label).font(TINY).color(look.muted))
    };
    let toggle = line(
        "open-profiles".to_owned(),
        "Browser in a profile\u{2026}".to_owned(),
    )
    .checked(listed)
    .on_press(|app: &mut App, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            let listed = &mut main.browser_settings.profiles.listed;
            *listed = !*listed;
        }
    });
    let each = all.iter().filter(|_| listed).map(|one| {
        let id = one.id.clone();
        line(format!("open-profile:{id}"), one.name.clone()).on_press(
            move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.browser_settings.profiles.listed = false;
                    main.from_launcher(|main| main.new_browser_tab_in_profile(&id));
                    give_keyboard(main, None, tx);
                }
            },
        )
    });
    std::iter::once(toggle).chain(each).collect()
}

/// A letter while the new tab has the keyboard (`useSurfaceLauncherKeys`).
fn launcher_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    let there = tx
        .focused()
        .is_some_and(|key| key == tabs_view::NEW_TAB || key.starts_with("open:"));
    if !there || mods.cmd || mods.ctrl || mods.alt {
        return false;
    }
    let Some((main, letter)) = app.main_mut().zip(keys::letter(event)) else {
        return false;
    };
    let offered = |main: &Main| offers(main).iter().any(|one| one.letter == letter);
    let pane = main.launcher_pane();
    let known = pane.and_then(|pane| main.with_pane(pane, offered));
    if known == Some(true) {
        choose(main, letter, tx);
    }
    known == Some(true)
}

/// `rightPanel.toggle`: what stands beside the conversation goes away or comes back. Where nothing
/// ever was, the tab of "Side pane opens on" is opened (`toggleThreadSidePane`).
pub(crate) fn toggle(main: &mut Main, tx: &mut Tx) {
    if !main.toggle_side_tabs() {
        main.open_side_pane();
    }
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

pub(crate) fn toggle_diff(main: &mut Main, tx: &mut Tx) {
    if !main.toggle_tab_of(&Surface::Diff) {
        main.open_diff();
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
    // Lines of the diff that are selected, while nothing else has taken the key.
    let Some(lines) = main.diff().view.selected_text() else {
        return false;
    };
    tx.copy(lines);
    true
}
