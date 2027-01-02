//! The card at the right of an open thread, as the web app's "Thread details": where it runs, which
//! checkout and branch, the lines changed there, the project's actions, and how full the agent's
//! context is, with the provider's limits above that.

use rune::{Color, El, Icon, Key, KeyEvent, PointerPress, Tx, col, el, icon, row, text};
use talia_native_client::details_card::change_total;
use talia_native_client::media_reference;
use talia_native_client::shell::ThreadRow;
use talia_native_client::threads::Mode;
use talia_native_client::time::Millis;
use talia_native_client::vcs::Changes;
use talia_native_parts::button::{IconButton, Square, Variant};

use crate::app::small_menu::Act;
use crate::app::threads::{self, Draft};
use crate::app::{App, Main};
use crate::diff_stat::{grouped, signed};
use crate::field::Menu;
use crate::floats::Floats as _;
use crate::left::Left as _;
use crate::look::{Look, SMALL_MEDIUM};
use crate::{actions, choose, git_actions, icons, limits, pane_view, spread_view, starts_view};

/// The window has to be this wide for the conversation and the card side by side.
pub const FITS: f32 = 1280.0;
/// The card's width, and the space around it.
pub const CARD: f32 = 280.0;
const RIGHT: f32 = 12.0;
/// Its column, with the room around it.
pub const WIDTH: f32 = CARD + RIGHT + 8.0;
/// The width of the grip that moves a block, the room beside its rows.
pub(crate) const GRIP: f32 = 7.0;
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
            surface()
                .key("details")
                .role("region")
                .label("Thread details")
                .grow(1.0)
                .min_h(0.0)
                .fill(look.panel)
                // The report button is in this corner.
                .pb(crate::report_box_view::BELOW)
                .child(
                    col()
                        .key("details-scroll")
                        .grow(1.0)
                        .min_h(0.0)
                        .pr(RIGHT)
                        .pt(12.0)
                        // With an action's form open it is taller than a low window.
                        .scroll(crate::issues_view::scrolls())
                        .child(card(look, app, main, app.now, 14.0)),
                ),
        )
}

/// The column's end of the thread's panel: only the corners at the window's edge are round.
fn surface() -> El {
    col().corners([0.0, 12.0, 12.0, 0.0])
}

/// The room of the column before the list has come, so that the message field is at its place from
/// the start.
pub fn empty_column(app: &App, dark: bool) -> El {
    col()
        .w(WIDTH)
        .ml(-COVER)
        .h_full()
        .pr(8.0)
        .pb(8.0)
        .pt(44.0)
        .child(surface().grow(1.0).fill(app.look(dark).panel))
}

/// One surface; what tells its groups apart is a line.
fn card(look: &Look, app: &App, main: &Main, now: Millis, radius: f32) -> El {
    col()
        .key("card-surface")
        .radius(radius)
        .fill(if look.kit.dark {
            Color::WHITE.alpha(0.022)
        } else {
            Color::WHITE.alpha(0.5)
        })
        .border(1.0, look.line)
        .children(blocks(look, app, main, now))
        .on_key(choose::key)
        .on_secondary_press(|app: &mut App, at: PointerPress, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_card_menu(Some((at.x, at.y)));
            }
        })
}

/// Neighbours of one kind stand together as a group, with a line before the next one. A headed
/// section is a group of its own (`ThreadDetailsBlocks.tsx`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Environment,
    Row,
    Meter,
    Load,
    Section,
}

impl Kind {
    fn of(block: &str) -> Self {
        match block {
            "environment" => Self::Environment,
            "workspace" | "openIn" | "branch" | "git" | "repositories" | "scripts" => Self::Row,
            "usage" | "context" => Self::Meter,
            "machineLoad" => Self::Load,
            _ => Self::Section,
        }
    }

    /// The room above and below a group, and beside its blocks.
    fn pad(self) -> (f32, f32) {
        match self {
            Self::Section => (4.0, 4.0),
            _ => (5.0, 7.0),
        }
    }

    fn joins(self, next: Self) -> bool {
        self == next && self != Self::Section
    }
}

/// Where a started thread works, in words.
pub(crate) fn checkout_words(thread: &ThreadRow) -> &str {
    if !thread.worktree {
        return "Local checkout";
    }
    (thread.cwd.rsplit(['/', '\\']))
        .find(|part| !part.is_empty())
        .unwrap_or("Worktree")
}

/// The blocks that are on the card, in the chosen order.
fn blocks(look: &Look, app: &App, main: &Main, now: Millis) -> Vec<El> {
    // A worktree goes by its folder's name (`resolveLockedWorkspaceLabel`).
    let thread = main.thread_row();
    // Only while it is written: from the press of Send the card is the thread's.
    let draft = main.draft_page();
    let checkout = thread.map_or("Local checkout", |thread| main.checkout_words(thread));
    // As the web app: a folder that is no repository has no branch and no changes, and its Git
    // row is there only to make it one.
    let ours = !main.git_is_not_ours();
    let repository = ours && main.git().is_none_or(|status| status.is_repo);
    let folder = thread.filter(|thread| !thread.cwd.is_empty());
    // The branch's row and that of the changes stand from the first drawing, so that nothing moves
    // under the pointer when the folder's state comes.
    let waits = repository && folder.is_some() && !main.has_no_repository();
    // A new thread says what it starts from, as the line under its field does.
    let starts = draft
        .filter(|draft| draft.is_repo())
        .map(Draft::branch_words);
    let branch = match draft {
        Some(_) => starts.as_deref(),
        None => main.branch(),
    };
    let branch = branch.filter(|_| repository);
    let quiet =
        (draft.is_some() || main.branch_waits().is_some()) && git_actions::nothing_to_do(main);
    let git = main.card_shows("gitActions") && !quiet && (repository || main.offers_git_init());
    let changes =
        { folder.filter(|_| repository) }.and_then(|thread| main.shown_changes(&thread.cwd));
    let changes_row = main.card_shows("changes") && (waits || changes.is_some());
    let branch_row = main.card_shows("branch") && (waits || branch.is_some());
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
            "git" => git || changes_row,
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

    // What is drawn, in order; a block that draws nothing is no part of any group.
    let mut drawn: Vec<(Kind, &'static str, Vec<El>)> = Vec::new();
    let mut empty: Vec<&'static str> = Vec::new();
    let mut to_come = false;
    for block in &shown {
        let block: &'static str = block;
        // Whether the account has limits is not known yet, so what stands under them waits too: it
        // would be pushed down.
        to_come |= block == "usage" && main.card_shows("usage") && main.config_to_come();
        let content = match block {
            _ if to_come => Vec::new(),
            "environment" => {
                if let Some(machine) = draft.and_then(|draft| draft_machine(app, look, main, draft))
                {
                    if open_beside {
                        let line = git_actions::machine(look, main, machine);
                        let mut all = vec![line];
                        all.extend(git_actions::editors(look, main, true));
                        all
                    } else {
                        vec![machine]
                    }
                } else if open_beside {
                    let line = line(look, &icons::CLOUD, &main.environment);
                    let mut all = vec![git_actions::environment(look, main, line)];
                    all.extend(git_actions::editors(look, main, true));
                    all
                } else {
                    vec![still(look, &icons::CLOUD, &main.environment)]
                }
            }
            "workspace" => vec![match draft {
                Some(draft) => draft_workspace(look, main, draft),
                None if main.offers_workspace_choice() => col()
                    .key("workspace-row")
                    .child(choose::started_workspace(look, main, true)),
                None => workspace(look, main, checkout),
            }],
            "openIn" if !open_beside => {
                let mut all = vec![git_actions::open_in(look, main)];
                all.extend(git_actions::editors(look, main, false));
                all
            }
            // Beside the environment's row, it has none of its own.
            "openIn" => Vec::new(),
            "branch" => {
                let mut all = of_branch(look, main, branch, branch_row, git_beside, now);
                all.extend(git_actions::pulls(look, main));
                all.extend(crate::issue_links_view::card(look, main));
                all
            }
            "git" => {
                let mut all = Vec::new();
                if git {
                    if !git_beside {
                        let words = still(look, &icons::BRANCH, "Git actions");
                        all.push(git_actions::beside(look, main, words));
                    }
                    all.extend(git_actions::under(look, main, now));
                }
                all.extend(changes_row.then(|| changed(look, changes)));
                all
            }
            "repositories" => git_actions::repositories::rows(look, main, now),
            "scripts" => actions::rows(look, main),
            block => standing(look, app, main, now, block),
        };
        if content.is_empty() {
            empty.push(block);
        } else {
            drawn.push((Kind::of(block), block, content));
        }
    }

    // The workflows of the open thread stand under the first rows.
    let workflows = crate::workflows_view::in_thread::section(look, main, now);
    let below = drawn
        .iter()
        .position(|(kind, ..)| !matches!(kind, Kind::Environment | Kind::Row))
        .unwrap_or(drawn.len());
    if let Some(workflows) = workflows {
        drawn.insert(below, (Kind::Section, "workflows", vec![workflows]));
    }
    if drawn.is_empty() {
        let choose = crate::details_card_view::choose_parts(look);
        drawn.push((Kind::Row, "choose", vec![choose]));
    }

    let kinds: Vec<Kind> = drawn.iter().map(|(kind, ..)| *kind).collect();
    let mut parts: Vec<El> = (drawn.into_iter().enumerate())
        .map(|(at, (kind, block, content))| {
            let first = at == 0 || !kinds[at - 1].joins(kind);
            let last = kinds.get(at + 1).is_none_or(|next| !kind.joins(*next));
            let (pad, side) = kind.pad();
            let held = match block {
                "workflows" | "choose" => col().px(side).children(content),
                _ => placed(look, main, block, content, side),
            };
            let slot = col()
                .key(format!("slot-{block}"))
                // Meters of one group keep apart.
                .pt(if first {
                    pad
                } else if kind == Kind::Meter {
                    2.0
                } else {
                    0.0
                })
                .pb(if last { pad } else { 0.0 })
                .child(held);
            if first && at > 0 {
                slot.border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            } else {
                slot
            }
        })
        .collect();
    // A block that is left out keeps its place in the list, so that where it was drawn is
    // forgotten.
    let out = order.iter().copied().filter(|block| !shown.contains(block));
    parts.extend(empty.into_iter().chain(out).map(|block| {
        col()
            .key(format!("slot-{block}"))
            .absolute(0.0, 0.0)
            .size(0.0, 0.0)
            .child(placed(look, main, block, Vec::new(), 0.0))
    }));
    parts
}

/// The branch's own row, with the buttons of git where they are beside it, and its list.
fn of_branch(
    look: &Look,
    main: &Main,
    branch: Option<&str>,
    stands: bool,
    git_beside: bool,
    now: Millis,
) -> Vec<El> {
    let mut all = Vec::new();
    let named = branch.map(|branch| match main.draft_page() {
        Some(draft) => draft_branch(look, main, draft, branch),
        None => switch(look, main, branch),
    });
    // Its name is empty until it is known.
    let named = named.or_else(|| {
        let unknown = line(look, &icons::BRANCH, "").key("branch-unknown");
        stands.then(|| unknown.role("group").label("Branch"))
    });
    if git_beside {
        let words = named.unwrap_or_else(|| line(look, &icons::BRANCH, "Git actions"));
        all.push(git_actions::beside(look, main, words));
    } else if let Some(named) = named {
        all.push(row().child(col().grow(1.0).min_w(0.0).child(named)));
    }
    if branch.is_some() {
        // Its list opens under it.
        let open = main.menu() == Some(Menu::Branch) && main.menu_of().is_none();
        let open = open && !main.menu_under;
        all.extend(open.then(|| choose::card_branches(look, main, now)));
    }
    all
}

/// What a block that is not a row of the tray draws.
fn standing(look: &Look, app: &App, main: &Main, now: Millis, block: &str) -> Vec<El> {
    let mut drawn = Vec::new();
    // Nothing can have come of a thread that was not started.
    let of_a_started_one = matches!(block, "servers" | "relationships" | "automations");
    if of_a_started_one && main.new_draft().is_some() {
        return drawn;
    }
    match block {
        "usage" if main.card_shows("usage") => {
            drawn.extend(limits::section(look, app, main, now));
        }
        "context" if main.card_shows("context") => {
            // It stands from the moment a thread is opened or started, and not only once that is
            // read: what is below it would make room for it then.
            let started = main.thread_id().is_some() && main.draft_page().is_none();
            drawn.extend(started.then(|| {
                let said = main.thread().map(|thread| thread.context);
                crate::details_card_view::context(look, main, said)
            }));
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

/// A block in its place, `side` in from the card's edges: with the grip that moves it in that room,
/// and the line where a carried one lands. One that draws nothing takes no room.
fn placed(look: &Look, main: &Main, block: &'static str, content: Vec<El>, side: f32) -> El {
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
        // A section has its own room above its heading, which the grip stands level with.
        let top = if side < GRIP { 1.0 } else { 0.0 };
        col()
            .px(side)
            .hover_group()
            // A block of two sections keeps them apart.
            .gap(if block == "relationships" { 8.0 } else { 0.0 })
            .children(content)
            .child(crate::details_card_view::grip(look, main, block, top))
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
    let line = line.key("branch");
    let waits = main.branch_waits();
    let line = match waits {
        // What it starts from, which is no branch of its own.
        Some(_) => line,
        None => line.on_secondary_press(crate::small_menu_view::branch(branch)),
    };
    if main.thread_row().is_none_or(|thread| thread.cwd.is_empty()) {
        return line;
    }
    let line = line.role("button").label(format!("Branch: {branch}"));
    if let Some(why) = waits {
        return line.aria_disabled(true).help(why);
    }
    line.focusable(true)
        .opens_list(
            main.menu() == Some(Menu::Branch) && main.menu_of().is_none() && !main.menu_under,
            "menu",
            crate::choose::close,
        )
        .radius(8.0)
        .hover_fill(look.hover)
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_menu(Menu::Branch);
                // As under the field: the list's search has the keyboard at once.
                choose::focus_list(main, tx, false);
            }
        })
}

/// A row of a new thread's card, which opens the list that the same button under its field opens.
fn picks(
    main: &Main,
    look: &Look,
    menu: threads::Menu,
    line: El,
    (key, said): (&str, String),
) -> El {
    let button = line
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(said)
        .expanded(main.draft_menu() == Some(menu) && main.draft_menu_on_card())
        .radius(8.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if menu == threads::Menu::Machine {
                spread_view::open(app, tx, true);
            } else if let Some(main) = app.main_mut() {
                main.open_draft_menu(menu);
                main.starts.on_card = true;
                choose::focus_list(main, tx, false);
            }
        });
    pane_view::opens(main, starts_view::card_mark_of(menu), button)
}

/// The machine of a new thread, where there is another one to choose.
fn draft_machine(app: &App, look: &Look, main: &Main, draft: &Draft) -> Option<El> {
    let facts = app.spread_facts()?;
    if facts.machines.len() < 2 || draft.stage != threads::Stage::Writing {
        return None;
    }
    let label = facts.label();
    let line = line(look, &icons::CLOUD, &label).grow(1.0).min_w(0.0);
    let named = ("card-machine", format!("Run on: {label}"));
    Some(picks(main, look, threads::Menu::Machine, line, named))
}

fn draft_workspace(look: &Look, main: &Main, draft: &Draft) -> El {
    let (words, sign) = match draft.mode() {
        Mode::Checkout => starts_view::here(draft),
        Mode::Worktree => (Mode::Worktree.words(), &icons::FOLDER_GIT),
    };
    if !main.chooses_workspace() {
        return still(look, sign, words).key("workspace-row");
    }
    let named = ("card-workspace", format!("Work in: {words}"));
    picks(
        main,
        look,
        threads::Menu::Mode,
        line(look, sign, words),
        named,
    )
}

fn draft_branch(look: &Look, main: &Main, draft: &Draft, words: &str) -> El {
    let line = line(look, &icons::BRANCH, words);
    if draft.stage != threads::Stage::Writing {
        return line.key("card-branch");
    }
    let named = format!("{}: {words}", starts_view::branch_name(draft));
    picks(
        main,
        look,
        threads::Menu::Base,
        line,
        ("card-branch", named),
    )
}

/// Where the thread works. A right press on it offers the folder's path, not the card's menu.
fn workspace(look: &Look, main: &Main, words: &str) -> El {
    let row = still(look, &icons::FOLDER, words).key("workspace-row");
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
    inked(look, sign, words, look.title)
}

/// A row that opens nothing is muted.
fn still(look: &Look, sign: &'static Icon, words: &str) -> El {
    inked(look, sign, words, look.muted)
}

fn inked(look: &Look, sign: &'static Icon, words: &str, ink: Color) -> El {
    row()
        .h(28.0)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .child(icon(sign, 16.0).color(look.muted))
        .child(text(words).font(SMALL_MEDIUM).color(ink).truncate())
}

/// The lines the checkout has changed, against the branch's base or uncommitted; no numbers until
/// they are known.
fn changed(look: &Look, changes: Option<&Changes>) -> El {
    let base = changes.map(|changes| {
        (changes.base.as_ref())
            .map_or_else(|| "Uncommitted".to_owned(), |base| format!("vs {base}"))
    });
    let totals = changes.map(|changes| {
        let counts = [changes.insertions, changes.deletions];
        let [more, less] = signed(change_total(counts[0]), change_total(counts[1]));
        [
            (more, counts[0], look.added, 0.0),
            (less, counts[1], look.removed, 8.0),
        ]
    });
    let totals = totals
        .into_iter()
        .flatten()
        .map(|(words, lines, ink, apart)| {
            let ink = if lines > 0 { ink } else { look.muted };
            text(words).font(SMALL_MEDIUM.mono()).color(ink).ml(apart)
        });
    // What it is against and the exact counts are not drawn: they are read out, and shown on
    // resting on the row.
    let exact = changes.zip(base.as_ref()).map(|(changes, base)| {
        format!(
            "{base}: {} additions, {} deletions",
            grouped(changes.insertions),
            grouped(changes.deletions)
        )
    });
    let said =
        (exact.as_ref()).map_or_else(|| "Changes".to_owned(), |exact| format!("Changes {exact}"));
    let line = row()
        .h(28.0)
        .px(10.0)
        .items_center()
        .key("changes")
        .role("button")
        .focusable(true)
        .radius(8.0)
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_diff();
            }
        })
        .label(said)
        .child(icon(&icons::DIFF, 16.0).color(look.muted))
        .child(
            text("Changes")
                .font(SMALL_MEDIUM)
                .color(look.title)
                .ml(10.0),
        )
        .child(el().grow(1.0))
        .children(totals);
    match exact {
        Some(exact) => line.help(exact),
        None => line,
    }
}

/// Compacts the context. While it cannot, it says why when the pointer rests on it.
pub(crate) fn compacts(look: &Look, main: &Main) -> El {
    let reason = main.compact_unavailable();
    let words = reason.unwrap_or("Compact context");
    let button = IconButton::new(&icons::MINIMIZE, words)
        .size(Square::Xs)
        .variant(Variant::Secondary)
        .icon_size(13.0)
        .icon_color(look.muted)
        .help(words)
        .disabled(reason.is_some())
        .build(look.paint())
        .key("compact")
        .help_above();
    if reason.is_some() {
        return button;
    }
    // It asks the agent for work: the second press of a double one is not another. It stands in the
    // card that may float over the window, so a key is taken there too.
    button.on_press(crate::keys::meant_for(Main::compact))
}

/// What is in the card while that lies over the window.
pub(crate) const FLOATING: &str = "details-floating";

/// The card over the window, under the button, where it has no place beside the conversation. A
/// press beside it closes it, and so does Escape.
pub fn floating(app: &App, main: &Main, dark: bool, window: (f32, f32)) -> [El; 2] {
    let look = app.look(dark);
    // The list at the side stays in reach, as beside the web app's popover: what is pressed in it
    // acts, and the card closes.
    let side = crate::sidebar::width(main, window.0);
    // The button that shows a hidden list in a narrow window counts as the list.
    let low = if crate::sidebar::is_low(main, window.0) {
        crate::sidebar::low_end(main)
    } else {
        0.0
    };
    let beside = move |x: f32, y: f32| {
        x < side && (x < window.0 - WIDTH - 4.0 || y < 46.0) || x < low && y < 44.0
    };
    let behind = el()
        .key("details-behind")
        .absolute(side, 0.0)
        .size((window.0 - side).max(0.0), window.1)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_floating_card();
            }
        })
        .on_any_press(move |app: &mut App, _, at, _: &mut Tx| {
            if beside(at.window_x, at.window_y)
                && let Some(main) = app.main_mut()
            {
                main.close_floating_card();
            }
        });
    let shown = col()
        .key("details")
        // A press that nothing in it takes is not one beside it.
        .surface("region")
        .label("Thread details")
        .absolute(window.0 - CARD - RIGHT, 46.0)
        .w(CARD)
        .max_h((window.1 - 56.0).max(0.0))
        .radius(16.0)
        .fill(look.panel)
        .box_shadow(look.raised_shadow)
        .scroll(crate::issues_view::scrolls())
        .on_escape(|app: &mut App, tx: &mut Tx| {
            let escape = KeyEvent::from(Key::Escape);
            // Its open list first, then a block on its way (`ThreadDetailsCard.tsx`), then the form of
            // an action, which hears it itself while it has the keyboard.
            if crate::choose::key(app, &escape, tx) {
                return;
            }
            if let Some(main) = app.main_mut() {
                if main.card_carried().is_some() {
                    main.put_down_block(false);
                } else if !actions::step_out(main, tx) {
                    main.close_floating_card();
                }
            }
        })
        .child(
            // The pane has the card's own word of the keyboard.
            col()
                .key(FLOATING)
                .w_full()
                .closes_when_left(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.close_floating_card();
                    }
                })
                .child(card(look, app, main, app.now, 16.0)),
        );
    [behind, shown]
}
