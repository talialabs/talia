//! The panel at the right of a thread: the tabs, and under them what the one that is shown holds.
//! Another kind of tab needs an arm in [`body`] and, to be opened from "+", a row in [`launcher`].

use rune::{Cursor, Drag, El, Icon, Key, KeyEvent, Phase, Tx, col, el, icon, row, text};

use crate::app::right::{SHARE, Surface};
use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::{composer, diff_panel, icons, keys, sidebar};

const LAUNCHER: &str = "launcher";

/// The space between the thread and the panel, which drags, and at the window's edge.
const GAP: f32 = 8.0;
/// The narrowest a column is dragged to, where the window has room for two of them
/// (`LAYOUT_READABLE_COLUMN_PX`).
const READABLE: f32 = 420.0;

/// The two columns together, in a window of this width.
fn both(main: &Main, window: f32) -> f32 {
    (window - sidebar::width(main) - 2.0 * GAP).max(0.0)
}

/// The panel's width, in a window of this width.
#[must_use]
pub fn width(main: &Main, window: f32) -> f32 {
    let both = both(main, window);
    let least = READABLE.min(both / 2.0);
    (both * main.right.share.unwrap_or(SHARE)).clamp(least, both - least)
}

/// The bar between the columns, which is dragged to size them.
pub fn handle(main: &Main, window: f32) -> El {
    let both = both(main, window);
    let share = width(main, window) / both.max(1.0);
    el().key("panel-resize")
        .role("separator")
        .label("Resize panel")
        .w(GAP)
        .h_full()
        .cursor(Cursor::ResizeColumn)
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            if drag.phase == Phase::Down {
                drag.data = share;
                return;
            }
            if let Some(main) = app.main_mut() {
                main.resize_panel(drag.data - drag.dx / both.max(1.0));
            }
        })
}

/// The column: its tabs and the panel. `wide` is the panel's [`width`].
pub fn column(app: &App, main: &Main, dark: bool, wide: f32) -> El {
    let look = app.look(dark);
    let (surfaces, shown) = main.panel_tabs().unwrap_or_default();
    let listing = main.right.adding || shown.is_none();
    let first = !listing && surfaces.first() == shown;
    let tabs = surfaces.iter().map(|surface| {
        let agent = matches!(surface, Surface::Side(thread) if main.side_is_agent(thread));
        let drawn = if agent { &icons::AGENT } else { sign(surface) };
        let title = match surface {
            Surface::Side(thread) => { main.view.shell.thread(thread) }.map_or_else(
                || surface.title(),
                |row| match agent {
                    true => talia_native_client::thread::agent::title(&row.title),
                    false => row.title.clone(),
                },
            ),
            Surface::Browser(tab) => main.browser_title(tab),
            other => other.title(),
        };
        let preview = main.is_preview(&surface.id());
        tab(
            look,
            surface,
            drawn,
            title,
            !listing && Some(surface) == shown,
            preview,
        )
        .children(crate::file_tools_view::mark(look, main, surface))
    });
    let adds = el()
        .key("add-surface")
        .role("button")
        .focusable(true)
        .label("Add panel surface")
        .expanded(listing)
        .size(24.0, 24.0)
        .mb(6.0)
        .ml(8.0)
        .radius(8.0)
        .center()
        .hover_fill(look.hover)
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.right.adding = !main.right.adding;
                if main.right.adding {
                    tx.focus_when_shown(LAUNCHER, false);
                }
            }
        })
        .child(icon(&icons::PLUS, 14.0).color(look.muted));
    let content = if listing {
        launcher(look, main)
    } else {
        match shown {
            Some(surface) => body(app, main, dark, surface, wide),
            None => el(),
        }
    };
    let actions = match shown {
        Some(Surface::Side(thread))
            if !listing && main.side_chat(thread).is_some() && !main.side_is_agent(thread) =>
        {
            Some(crate::forks_view::side_actions(look, main, thread))
        }
        _ => None,
    };
    col()
        .w(wide + GAP)
        .h_full()
        .pr(GAP)
        .pb(GAP)
        .child(
            row()
                .h(44.0)
                .items_end()
                .window_drag()
                .children(tabs)
                .child(adds)
                .children(actions),
        )
        .child(
            col()
                .key("right-panel")
                .role("complementary")
                .label("Panel")
                .grow(1.0)
                .min_h(0.0)
                .corners([if first { 0.0 } else { 12.0 }, 12.0, 12.0, 12.0])
                .fill(look.panel)
                .clip_rounded(12.0)
                .child(content),
        )
        .children(diff_menu(app, main, dark, listing, shown))
}

/// The lists of the Diff tab lie over the whole column.
fn diff_menu(
    app: &App,
    main: &Main,
    dark: bool,
    listing: bool,
    shown: Option<&Surface>,
) -> Vec<El> {
    if listing || shown != Some(&Surface::Diff) {
        return Vec::new();
    }
    diff_panel::menu(app, main, dark)
}

fn sign(surface: &Surface) -> &'static Icon {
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
    }
}

/// A tab. Its sign gives way to a cross under the pointer, as in the web app.
fn tab(
    look: &Look,
    surface: &Surface,
    drawn: &'static Icon,
    title: String,
    shown: bool,
    preview: bool,
) -> El {
    let (show, close) = (surface.id(), surface.id());
    let cross = el()
        .key("close")
        .role("button")
        .focusable(true)
        .label(format!("Close {title}"))
        .absolute(0.0, 0.0)
        .size(14.0, 14.0)
        .radius(4.0)
        .center()
        .group_opacity(0.0, 1.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_surface(&close);
            }
        })
        .child(icon(&icons::CLOSE, 12.0).color(look.muted));
    let tab = row()
        .key(format!("tab:{}", surface.id()))
        .role("tab")
        .focusable(true)
        .label(title.clone())
        .a11y_selected(shown)
        .hover_group()
        .h(36.0)
        .max_w(220.0)
        .px(12.0)
        .gap(7.0)
        .items_center()
        .corners([9.0, 9.0, 0.0, 0.0])
        .on_double_press({
            let kept = surface.id();
            move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.keep_surface(&kept);
                }
            }
        })
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.show_surface(&show);
            }
        })
        .child(
            el().size(14.0, 14.0)
                .child(
                    el().absolute(0.0, 0.0)
                        .size(14.0, 14.0)
                        .center()
                        .group_opacity(1.0, 0.0)
                        .child(icon(drawn, 14.0).color(look.muted)),
                )
                .child(cross),
        )
        .child(
            text(title)
                .font(if preview {
                    SMALL_MEDIUM.italic()
                } else {
                    SMALL_MEDIUM
                })
                .color(if shown { look.text } else { look.muted })
                .truncate(),
        );
    if shown { tab.fill(look.panel) } else { tab }
}

/// What the tab that is shown holds.
fn body(app: &App, main: &Main, dark: bool, surface: &Surface, wide: f32) -> El {
    let look = app.look(dark);
    match surface {
        Surface::Side(thread) => crate::forks_view::side_pane(app, main, dark, thread),
        Surface::Diff => diff_panel::view(app, main, dark, wide),
        // It has a tab beside the thread.
        Surface::Terminal(_) => el(),
        Surface::File(path) => crate::browse_view::file_tab(app, main, dark, path, wide),
        Surface::Files => crate::browse_view::panel(app, main, dark),
        Surface::Attachment { id, name } => crate::attached_view::view(app, main, dark, id, name),
        Surface::Browser(tab) => {
            crate::browser_view::view(look, main, tab, app.downloads.is_some())
        }
        Surface::Device(tab) => crate::devices_view::view(look, main, tab.as_ref()),
        Surface::Issue { id, .. } => crate::issues_view::issue(app, main, dark, id, true),
        Surface::PullRequest { .. } => crate::pull_code_view::page(app, main, dark, wide),
        Surface::PullRequests => crate::thread_pulls_view::panel(app, main, dark),
        Surface::Subagents => crate::forks_view::subagents(app, main, dark),
    }
}

/// One thing that can be opened.
struct Opens {
    surface: Surface,
    letter: &'static str,
    /// Why it cannot be opened now.
    unavailable: Option<&'static str>,
}

/// Opens what a row of the launcher offers.
fn open(main: &mut Main, surface: &Surface, tx: &mut Tx) {
    match surface {
        Surface::Diff => main.open_diff(),
        Surface::Side(_) => {
            if let Some(made) = main.new_side_chat(String::new()) {
                tx.focus_when_shown(format!("side-field-{made}"), false);
            }
        }
        Surface::Browser(_) => main.new_browser_tab(None),
        Surface::Terminal(_) => {
            main.new_terminal();
            composer::focus(main, tx);
        }
        other => main.open_surface(other.clone()),
    }
}

/// Shows the diff, or hides the panel when the diff is what it shows.
pub(crate) fn toggle_diff(main: &mut Main) {
    if main.surface() == Some(&Surface::Diff) {
        main.toggle_panel();
    } else {
        main.open_diff();
    }
}

/// Hides the panel, or shows it as it was left.
pub(crate) fn toggle(main: &mut Main, tx: &mut Tx) {
    main.toggle_panel();
    if listing(main) {
        tx.focus_when_shown(LAUNCHER, false);
    }
}

/// The launcher is shown: asked for with "+", or the panel has no tab.
fn listing(main: &Main) -> bool {
    let tabs = main.panel_tabs();
    tabs.is_some_and(|(_, shown)| main.right.adding || shown.is_none())
}

/// A letter or Escape while the launcher has the keyboard (`useSurfaceLauncherKeys`).
fn launcher_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    let there = tx
        .focused()
        .is_some_and(|key| key == LAUNCHER || key == "add-surface" || key.starts_with("open:"));
    let Some(main) = app.main_mut().filter(|main| there && listing(main)) else {
        return false;
    };
    if mods.cmd || mods.ctrl || mods.alt {
        return false;
    }
    if event.key == Key::Escape && main.right.adding {
        main.right.adding = false;
        return true;
    }
    let letter = keys::letter(event);
    letter.is_some_and(|letter| open_beside(main, letter, tx))
}

/// Opens what the letter of a launcher's row stands for. False where it cannot be opened now.
pub(crate) fn open_beside(main: &mut Main, letter: char, tx: &mut Tx) -> bool {
    let surface = match Some(letter) {
        Some('f') if main.project_folder().is_some() => Surface::Files,
        Some('b') if main.browser_supported() => Surface::Browser(String::new()),
        Some('t') if main.terminal_place().is_some() => Surface::Terminal(String::new()),
        Some('d') if main.own_changes().is_some() => Surface::Diff,
        Some('m') => Surface::Device(None),
        Some('s') if main.side_chats_offered() && main.side_chat_unavailable().is_none() => {
            Surface::Side(String::new())
        }
        Some('l') if main.links_pulls() => Surface::PullRequests,
        Some('a') if main.has_subagents() => Surface::Subagents,
        Some('p') if main.thread_pull().is_some() => {
            main.open_pull();
            return true;
        }
        _ => return false,
    };
    open(main, &surface, tx);
    true
}

/// What can be opened beside the chat now, in the web app's order: the letter and the name.
pub(crate) fn beside(main: &Main) -> Vec<(char, &'static str)> {
    let side = main.side_chats_offered() && main.side_chat_unavailable().is_none();
    let all = [
        (main.browser_supported(), 'b', "Browser"),
        (main.terminal_place().is_some(), 't', "Terminal"),
        (main.project_folder().is_some(), 'f', "Files"),
        (main.own_changes().is_some(), 'd', "Diff"),
        (main.thread_pull().is_some(), 'p', "Pull request"),
        (main.links_pulls(), 'l', "Linked items"),
        (side, 's', "Side chat"),
        (main.has_subagents(), 'a', "Subagents"),
        (true, 'm', "Device"),
    ];
    let there = all.into_iter().filter(|one| one.0);
    there.map(|(_, letter, name)| (letter, name)).collect()
}

/// "Open a surface": what can be opened here.
fn launcher(look: &Look, main: &Main) -> El {
    let repository = main.own_changes().is_some();
    // Its id is chosen when it is opened.
    let terminal = main.terminal_place().map(|_| Opens {
        surface: Surface::Terminal(String::new()),
        letter: "T",
        unavailable: None,
    });
    let diff = Opens {
        surface: Surface::Diff,
        letter: "D",
        unavailable: (!repository).then_some("Available for Git repositories."),
    };
    let browser = main.browser_supported().then(|| Opens {
        surface: Surface::Browser(String::new()),
        letter: "B",
        unavailable: None,
    });
    let pull = main.thread_pull().map(|pull| Opens {
        surface: Surface::PullRequest {
            project: None,
            host: pull.host,
            repository: pull.repository,
            number: pull.number,
        },
        letter: "P",
        unavailable: None,
    });
    let files = main.project_folder().map(|_| Opens {
        surface: Surface::Files,
        letter: "F",
        unavailable: None,
    });
    let devices = Opens {
        surface: Surface::Device(None),
        letter: "M",
        unavailable: None,
    };
    let linked = main.links_pulls().then_some(Opens {
        surface: Surface::PullRequests,
        letter: "L",
        unavailable: None,
    });
    let subagents = main.thread_id().map(|_| Opens {
        surface: Surface::Subagents,
        letter: "A",
        unavailable: (!main.has_subagents()).then_some("No subagents in this thread yet."),
    });
    let side = main.side_chats_offered().then(|| Opens {
        surface: Surface::Side(String::new()),
        letter: "S",
        unavailable: main.side_chat_unavailable(),
    });
    let offered = (browser.into_iter())
        .chain(terminal)
        .chain(files)
        .chain([diff])
        .chain(pull)
        .chain(linked)
        .chain([devices])
        .chain(side)
        .chain(subagents);
    let rows = offered.map(|one| {
        let title = match &one.surface {
            Surface::PullRequest { number, .. } => format!("Pull request #{number}"),
            surface => surface.title(),
        };
        let line = row()
            .key(format!("open:{}", one.surface.id()))
            .role("button")
            .label(title.clone())
            .h(36.0)
            .px(10.0)
            .gap(10.0)
            .radius(8.0)
            .items_center()
            .child(icon(sign(&one.surface), 16.0).color(look.muted))
            .child(
                text(title)
                    .font(SMALL_MEDIUM)
                    .color(if one.unavailable.is_some() {
                        look.muted
                    } else {
                        look.text
                    })
                    .grow(1.0),
            );
        if let Some(why) = one.unavailable {
            return line
                .aria_disabled(true)
                .child(text(why).font(TINY).color(look.muted));
        }
        line.focusable(true)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    open(main, &one.surface, tx);
                }
            })
            .child(text(one.letter).font(TINY).color(look.muted))
    });
    // Holds the keyboard when it is opened, so that the letters open what they stand by.
    col()
        .key(LAUNCHER)
        .role("group")
        .focusable(true)
        .grow(1.0)
        .center()
        .px(16.0)
        .label("Open a surface")
        .child(col().w_full().max_w(440.0).gap(2.0).children(rows))
}

/// The letters of the launcher, Escape for the open list, and copying the diff's selected lines.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if launcher_key(app, event, tx) {
        return true;
    }
    let mods = event.mods;
    if event.key == Key::Escape {
        let open = app.main_mut().and_then(|main| main.changes.menu.take());
        return open.is_some();
    }
    if keys::letter(event) != Some('c') || !(mods.cmd || mods.ctrl) || mods.shift || mods.alt {
        return false;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    // Lines of the diff that are selected, while nothing else has taken the key.
    let shown = main.surface() == Some(&Surface::Diff);
    let Some(lines) = main.changes.diff.selected_text().filter(|_| shown) else {
        return false;
    };
    tx.copy(lines);
    true
}
