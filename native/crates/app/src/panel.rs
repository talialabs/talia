//! The card at the right of an open thread, as the web app's "Thread details": where it runs, which
//! checkout and branch, the lines changed there, the project's actions, and how full the agent's
//! context is, with the provider's limits above that.

use rune::{Color, El, Icon, Key, KeyEvent, PointerPress, Shadow, Tx, col, el, icon, row, text};
use talia_native_client::media_reference;
use talia_native_client::time::Millis;
use talia_native_client::vcs::Changes;

use crate::app::small_menu::Act;
use crate::app::{App, Main};
use crate::field::Menu;
use crate::look::{Look, SMALL_MEDIUM};
use crate::{actions, choose, git_actions, icons, limits};

/// The window has to be this wide for the conversation and the card side by side.
pub const FITS: f32 = 1280.0;
/// The card's width, and the space around it.
const CARD: f32 = 272.0;
const RIGHT: f32 = 12.0;
/// Its column, with the room around it.
pub const WIDTH: f32 = CARD + RIGHT + 8.0;
/// The corner radius of the thread's panel, which this column covers so that the two read as one.
pub(crate) const COVER: f32 = 12.0;

/// The column beside the thread view: the panel's colour goes on in it to the window's edge.
pub fn column(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    col()
        .w(WIDTH)
        .ml(-COVER)
        .h_full()
        .pr(8.0)
        .pb(8.0)
        .child(row().h(44.0).window_drag())
        .child(
            col()
                .key("details")
                .role("region")
                .label("Thread details")
                .grow(1.0)
                .min_h(0.0)
                .corners([0.0, 12.0, 12.0, 0.0])
                .fill(look.panel)
                .pr(RIGHT)
                .pt(12.0)
                // With an action's form open it is taller than a low window.
                .scroll(crate::issues_view::scrolls())
                .child(card(look, app, main, app.now)),
        )
}

fn card(look: &Look, app: &App, main: &Main, now: Millis) -> El {
    let dark = look.kit.dark;
    let soft = |y, blur, alpha: f32| Shadow {
        y,
        blur,
        color: Color::BLACK.alpha(if dark { alpha * 4.0 } else { alpha }),
        ..Shadow::default()
    };
    col()
        .padding(5.0)
        .gap(6.0)
        .radius(14.0)
        .fill(if dark {
            Color::WHITE.alpha(0.022)
        } else {
            Color::WHITE.alpha(0.5)
        })
        .border(1.0, look.text.alpha(0.03))
        .box_shadow(soft(2.0, 8.0, 0.055))
        .children(blocks(look, app, main, now, |rows| {
            rows.padding(2.0)
                .radius(10.0)
                .fill(look.raised)
                .box_shadow(soft(1.0, 2.0, 0.06))
        }))
        .on_key(choose::key)
        .on_secondary_press(|app: &mut App, at: PointerPress, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_card_menu(Some((at.x, at.y)));
            }
        })
}

/// The blocks that are on the card, in the chosen order. Rows that stand together share one
/// raised box, which `tray` draws.
fn blocks(look: &Look, app: &App, main: &Main, now: Millis, tray: impl Fn(El) -> El) -> Vec<El> {
    // A worktree goes by its folder's name (`resolveLockedWorkspaceLabel`).
    let checkout = match main.thread_row().filter(|thread| thread.worktree) {
        Some(thread) => (thread.cwd.rsplit(['/', '\\']))
            .find(|part| !part.is_empty())
            .unwrap_or("Worktree"),
        None => "Local checkout",
    };
    // As the web app: a folder that is no repository has no branch and no changes, and its Git
    // row is there only to make it one.
    let ours = !main.git_is_not_ours();
    let repository = ours && main.git().is_none_or(|status| status.is_repo);
    let branch = main.branch().filter(|_| repository);
    let git = main.card_shows("gitActions") && (repository || main.offers_git_init());
    let changes = (main.view.changes.as_ref()).filter(|_| repository && main.card_shows("changes"));
    let opens = git_actions::opens(main) && main.card_shows("openIn");
    let order = main.card_order();
    // Open in shares the environment's row, and the git buttons the branch's, while the order
    // keeps them next to each other.
    let shown: Vec<&str> = (order.iter().copied())
        .filter(|block| match *block {
            "environment" => main.card_shows("environment"),
            "workspace" => main.card_shows("workspace"),
            "openIn" => opens,
            "branch" => main.card_shows("branch"),
            "git" => git || changes.is_some(),
            "repositories" => {
                !main.repositories().is_empty()
                    || main.repositories_explained()
                    || main.offers_repositories()
            }
            "scripts" => main.card_shows("scripts"),
            _ => true,
        })
        .collect();
    let follows = |block: &str, next: &str| {
        let at = shown.iter().position(|one| *one == block);
        at.and_then(|at| shown.get(at + 1)) == Some(&next)
    };
    let open_beside = shown.contains(&"environment")
        && (follows("environment", "openIn")
            || follows("environment", "workspace") && follows("workspace", "openIn"));
    // Also while the branch is not known yet: a press on a button is kept by where the button is in
    // the tree, and the branch can arrive under it.
    let git_beside = git && repository && follows("branch", "git");

    let mut parts = Vec::new();
    let mut rows: Vec<El> = Vec::new();
    let mut trays = 0;
    let mut drawn_any = false;
    // The workflows of the open thread stand under the first rows.
    let mut workflows = crate::workflows_view::in_thread::section(look, main, now);
    let mut flush = |parts: &mut Vec<El>, rows: &mut Vec<El>| {
        if !rows.is_empty() {
            let drawn = col().key(format!("tray-{trays}")).children(rows.drain(..));
            parts.push(tray(drawn));
            trays += 1;
        }
    };
    for block in &shown {
        let block: &'static str = block;
        let content = match block {
            "environment" => {
                let line = line(look, &icons::CLOUD, &main.environment);
                if open_beside {
                    let mut all = vec![git_actions::environment(main, line)];
                    all.extend(git_actions::editors(look, main));
                    all
                } else {
                    vec![line]
                }
            }
            "workspace" => vec![workspace(look, main, checkout)],
            "openIn" if !open_beside => {
                let mut all = vec![git_actions::open_in(look, main)];
                all.extend(git_actions::editors(look, main));
                all
            }
            // Beside the environment's row, it has none of its own.
            "openIn" => Vec::new(),
            "branch" => {
                let mut all = of_branch(look, main, branch, git_beside);
                all.extend(git_actions::pulls(look, main));
                all.extend(crate::issue_links_view::card(look, main));
                all
            }
            "git" => {
                let mut all = Vec::new();
                if git {
                    if !git_beside {
                        let words = line(look, &icons::BRANCH, "Git actions");
                        all.push(git_actions::beside(look, main, words));
                    }
                    all.extend(git_actions::under(look, main, now));
                }
                all.extend(changes.map(|changes| changed(look, changes)));
                all
            }
            "repositories" => git_actions::repositories::rows(look, main, now),
            "scripts" => actions::rows(look, main),
            // What follows is not a row of the tray.
            block => {
                let drawn = standing(look, app, main, now, block);
                if !drawn.is_empty() {
                    flush(&mut parts, &mut rows);
                    parts.extend(workflows.take());
                    drawn_any = true;
                }
                parts.push(placed(look, main, block, drawn));
                continue;
            }
        };
        if content.is_empty() {
            parts.push(placed(look, main, block, content));
        } else {
            rows.push(placed(look, main, block, content));
        }
    }
    drawn_any |= !rows.is_empty();
    flush(&mut parts, &mut rows);
    drawn_any |= workflows.is_some();
    parts.extend(workflows.take());
    // A block that is left out keeps its place in the list, so that where it was drawn is
    // forgotten.
    let out = order.iter().filter(|block| !shown.contains(block));
    parts.extend(out.map(|block| placed(look, main, block, Vec::new())));
    if !drawn_any {
        parts.push(crate::details_card_view::choose_parts(look));
    }
    parts
}

/// The branch's own row, with the buttons of git where they are beside it, and its list.
fn of_branch(look: &Look, main: &Main, branch: Option<&str>, git_beside: bool) -> Vec<El> {
    let mut all = Vec::new();
    let named = branch.map(|branch| switch(look, main, branch));
    if git_beside {
        let words = named.unwrap_or_else(|| line(look, &icons::BRANCH, "Git actions"));
        all.push(git_actions::beside(look, main, words));
    } else if let Some(named) = named {
        all.push(row().child(col().grow(1.0).min_w(0.0).child(named)));
    }
    if branch.is_some() {
        // Its list opens under it.
        let open = main.menu() == Some(Menu::Branch) && main.menu_of().is_none();
        all.extend(choose::menu(look, main).filter(|_| open));
    }
    all
}

/// What a block that is not a row of the tray draws.
fn standing(look: &Look, app: &App, main: &Main, now: Millis, block: &str) -> Vec<El> {
    let mut drawn = Vec::new();
    match block {
        "usage" if main.card_shows("usage") => {
            drawn.extend(limits::section(look, main, now));
        }
        "context" if main.card_shows("context") => {
            let context = main.thread().map(|thread| thread.context);
            drawn.extend(context.map(|one| crate::details_card_view::context(look, main, one)));
        }
        "servers" if main.card_shows("servers") => {
            drawn.extend(crate::details_card_view::servers(look, main));
        }
        "relationships" => {
            if main.card_shows("lineage") {
                drawn.extend(crate::forks_view::lineage(look, app, main, now));
            }
            if main.card_shows("sideChats") {
                drawn.extend(crate::forks_view::side_chats(look, main));
            }
        }
        "tasks" if main.card_shows("tasks") => {
            drawn.extend(crate::details_card_view::tasks(look, main));
        }
        "automations" if main.card_shows("automations") => {
            drawn.extend(crate::details_card_view::automations(look, main, now));
        }
        "machineLoad" if main.card_shows("machineLoad") => {
            drawn.extend(crate::details_card_view::load(look, main));
        }
        _ => {}
    }
    drawn
}

/// A block in its place: with the grip that moves it, and the line where a carried one lands. One
/// that draws nothing takes no room.
fn placed(look: &Look, main: &Main, block: &'static str, content: Vec<El>) -> El {
    let holder = if content.is_empty() {
        el().absolute(0.0, 0.0).size(0.0, 0.0)
    } else {
        let landing = main
            .card_carried()
            .filter(|(carried, over)| *over == block && carried != over);
        let line = landing.and_then(|(carried, _)| {
            let order = main.card_order();
            let at = |wanted: &str| order.iter().position(|one| *one == wanted);
            // Moved down it lands after the one it is over, moved up before it.
            let after = at(carried) < at(block);
            let width = main.card_block_at(block)?[2];
            Some(
                el().key("drop-line")
                    .absolute_frac(0.03, if after { 1.0 } else { 0.0 })
                    .size(width * 0.94, 2.0)
                    .radius(1.0)
                    .fill(look.link),
            )
        });
        col()
            .hover_group()
            .children(content)
            .child(crate::details_card_view::grip(look, main, block))
            .children(line)
    };
    holder
        .key(format!("block-{block}"))
        .on_layout(move |app: &mut App, rect: [f32; 4]| {
            if let Some(main) = app.main_mut() {
                main.card_block_drawn(block, rect);
            }
        })
}

/// The branch's row, which switches branches where there is a folder to do it in.
fn switch(look: &Look, main: &Main, branch: &str) -> El {
    let line = line(look, &icons::BRANCH, branch);
    let line = line
        .key("branch")
        .on_secondary_press(crate::small_menu_view::branch(branch));
    if main.thread_row().is_none_or(|thread| thread.cwd.is_empty()) {
        return line;
    }
    line.role("button")
        .focusable(true)
        .label(format!("Branch: {branch}"))
        .expanded(main.menu() == Some(Menu::Branch) && main.menu_of().is_none())
        .radius(7.0)
        .hover_fill(look.hover)
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_menu(Menu::Branch);
                // As under the field: the list's search has the keyboard at once.
                choose::focus_list(main, tx, false);
            }
        })
}

/// Where the thread works. A right press on it offers the folder's path, not the card's menu.
fn workspace(look: &Look, main: &Main, words: &str) -> El {
    let row = line(look, &icons::FOLDER, words).key("workspace-row");
    let Some(path) = (main.thread_row().map(|thread| thread.cwd.clone())).filter(|p| !p.is_empty())
    else {
        return row;
    };
    let name = words.to_owned();
    row.help(path.clone())
        .on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                let copied = media_reference::for_clipboard(&path, &path);
                let entry = ("Copy full path".to_owned(), Act::Copy(copied));
                main.open_small_menu(name.clone(), vec![entry], at);
            }
        })
}

fn line(look: &Look, sign: &'static Icon, words: &str) -> El {
    row()
        .h(28.0)
        .pl(10.0)
        .pr(8.0)
        .gap(10.0)
        .items_center()
        .child(icon(sign, 16.0).color(look.muted))
        .child(text(words).font(SMALL_MEDIUM).color(look.title).truncate())
}

/// The lines the checkout has changed, against the branch's base or uncommitted.
fn changed(look: &Look, changes: &Changes) -> El {
    let base = changes
        .base
        .as_ref()
        .map_or_else(|| "Uncommitted".to_owned(), |base| format!("vs {base}"));
    let count = |words: String| text(words).font(SMALL_MEDIUM.mono()).color(look.muted);
    row()
        .h(28.0)
        .pl(10.0)
        .pr(4.0)
        .items_center()
        .key("changes")
        .role("button")
        .focusable(true)
        .radius(7.0)
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_diff();
            }
        })
        .label(format!(
            "Changes {base}: {} additions, {} deletions",
            changes.insertions, changes.deletions
        ))
        .child(icon(&icons::DIFF, 16.0).color(look.muted))
        .child(
            text("Changes")
                .font(SMALL_MEDIUM)
                .color(look.title)
                .ml(10.0),
        )
        .child(
            text(base)
                .font(SMALL_MEDIUM)
                .color(look.muted)
                .ml(6.0)
                .grow(1.0)
                .truncate(),
        )
        .child(count(format!("+{}", changes.insertions)))
        .child(count(format!("-{}", changes.deletions)).ml(7.0))
}

/// Compacts the context. While it cannot, it says why when the pointer rests on it.
pub(crate) fn compacts(look: &Look, main: &Main) -> El {
    let reason = main.compact_unavailable();
    let words = reason.unwrap_or("Compact context");
    let ink = if reason.is_some() {
        look.faint
    } else {
        look.muted
    };
    let button = row()
        .key("compact")
        .role("button")
        .label(words)
        .help(words)
        .help_above()
        .w(24.0)
        .h(24.0)
        .radius(6.0)
        .items_center()
        .justify_center()
        .child(icon(&icons::MINIMIZE, 14.0).color(ink));
    if reason.is_some() {
        return button.disabled(true);
    }
    button
        .focusable(true)
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.compact();
            }
        })
}

/// The card over the window, under the button, where it has no place beside the conversation. A
/// press beside it closes it, and so does Escape.
pub fn floating(app: &App, main: &Main, dark: bool, window: (f32, f32)) -> [El; 2] {
    let look = app.look(dark);
    // The list at the side stays in reach, as beside the web app's popover: a press on one of its
    // rows closes the card itself.
    let side = crate::sidebar::width(main, window.0);
    let behind = el()
        .key("details-behind")
        .absolute(side, 0.0)
        .size((window.0 - side).max(0.0), window.1)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_floating_card();
            }
        });
    let shown = col()
        .key("details")
        .role("region")
        .label("Thread details")
        .absolute(window.0 - WIDTH - 4.0, 46.0)
        .w(WIDTH - 4.0)
        .max_h((window.1 - 56.0).max(0.0))
        .radius(14.0)
        .fill(look.panel)
        .box_shadow(look.raised_shadow)
        .scroll(crate::issues_view::scrolls())
        .on_escape(|app: &mut App, tx: &mut Tx| {
            let escape = KeyEvent::from(Key::Escape);
            // Its open list first, then a block on its way (`ThreadDetailsCard.tsx`).
            if crate::choose::key(app, &escape, tx) {
                return;
            }
            if let Some(main) = app.main_mut() {
                if main.card_carried().is_some() {
                    main.put_down_block(false);
                } else {
                    main.close_floating_card();
                }
            }
        })
        .child(card(look, app, main, app.now));
    [behind, shown]
}

/// The button at the window's top right that puts the card away and brings it back.
pub fn toggle(look: &Look, width: f32, shown: bool) -> El {
    el().key("details-toggle")
        .role("button")
        .label("Toggle thread details panel")
        .absolute(width - 44.0, 12.0)
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .expanded(shown)
        .hover_fill(look.hover)
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.toggle_card();
                main.move_panels(tx);
            }
        })
        .child(icon(&icons::FILTER, 14.0).color(look.muted))
}
