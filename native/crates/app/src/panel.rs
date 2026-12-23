//! The card at the right of an open thread, as the web app's "Thread details": where it runs, which
//! checkout and branch, the lines changed there, the project's actions, and how full the agent's
//! context is, with the provider's limits above that.

use rune::{Color, El, Icon, Shadow, col, el, icon, row, text};
use talia_native_client::time::Millis;
use talia_native_client::vcs::Changes;
use talia_native_client::wire::ContextUsage;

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
const COVER: f32 = 12.0;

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
                .child(card(look, main, app.now)),
        )
}

fn card(look: &Look, main: &Main, now: Millis) -> El {
    let dark = look.kit.dark;
    let soft = |y, blur, alpha: f32| Shadow {
        y,
        blur,
        color: Color::BLACK.alpha(if dark { alpha * 4.0 } else { alpha }),
        ..Shadow::default()
    };
    let thread = main.thread_row();
    let checkout = if thread.is_some_and(|thread| thread.worktree) {
        "Worktree"
    } else {
        "Local checkout"
    };
    let branch = main.branch();
    let context = main.thread().map(|thread| thread.context);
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
        .child(
            col()
                .padding(2.0)
                .radius(10.0)
                .fill(look.raised)
                .box_shadow(soft(1.0, 2.0, 0.06))
                .child(git_actions::environment(
                    main,
                    line(look, &icons::CLOUD, &main.environment),
                ))
                .children(git_actions::editors(look, main))
                .child(line(look, &icons::FOLDER, checkout))
                // Keys from here on: what is above a part comes and goes, and it must not move.
                .children(branch.map(|branch| {
                    let row = git_actions::beside(look, main, switch(look, main, branch));
                    col().key("on-branch").child(row)
                }))
                // Its list opens under it.
                .children(choose::menu(look, main).filter(|_| main.menu() == Some(Menu::Branch)))
                .child(
                    col()
                        .key("git")
                        .children(git_actions::under(look, main, now)),
                )
                .children(
                    main.view
                        .changes
                        .as_ref()
                        .map(|changes| changed(look, changes)),
                )
                .child(
                    col()
                        .key("thread-actions")
                        .children(actions::rows(look, main)),
                )
                .child(
                    col()
                        .key("linked-issues")
                        .children(crate::issue_links_view::card(look, main)),
                ),
        )
        .children(crate::workflows_view::in_thread::section(look, main, now))
        .children(limits::section(look, main, now))
        .children(context.map(|context| filled(look, main, context)))
        .children(crate::details_card_view::servers(look, main))
        .children(crate::forks_view::lineage(look, main))
        .children(crate::forks_view::side_chats(look, main))
        .on_key(choose::key)
}

/// The branch's row, which switches branches where there is a folder to do it in.
fn switch(look: &Look, main: &Main, branch: &str) -> El {
    let line = line(look, &icons::BRANCH, branch);
    if main.thread_row().is_none_or(|thread| thread.cwd.is_empty()) {
        return line;
    }
    line.key("branch")
        .role("button")
        .focusable(true)
        .label(format!("Branch: {branch}"))
        .expanded(main.menu() == Some(Menu::Branch))
        .radius(7.0)
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_menu(Menu::Branch);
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

/// How long the bar of a full context is.
const BAR: f32 = 76.0;

/// How full the context is: a bar and a percentage, the number of tokens when the agent does not say
/// how many fit, or that it has said nothing.
fn filled(look: &Look, main: &Main, context: Option<ContextUsage>) -> El {
    let share = context.and_then(|context| {
        let max = context.max_tokens.filter(|max| *max > 0)?;
        #[expect(clippy::cast_precision_loss, reason = "a share of a few pixels")]
        let share = context.used_tokens as f32 / max as f32;
        Some(share.min(1.0))
    });
    let words = match (share, context) {
        (Some(share), _) => format!("{:.0}%", share * 100.0),
        (None, Some(context)) => tokens(context.used_tokens),
        (None, None) => "N/A".to_owned(),
    };
    let bar = share.map(|share| {
        el().w(BAR)
            .h(4.0)
            .radius(2.0)
            .fill(look.text.alpha(0.1))
            .child(el().w(BAR * share).h(4.0).radius(2.0).fill(look.muted))
    });
    // The other rows' padding, and the card's inner one.
    row()
        .key("context")
        .h(28.0)
        .pl(12.0)
        .pr(2.0)
        .gap(10.0)
        .items_center()
        .label(format!("Context: {words}"))
        .child(icon(&icons::GAUGE, 16.0).color(look.muted))
        .child(
            text("Context")
                .font(SMALL_MEDIUM)
                .color(look.title)
                .grow(1.0),
        )
        .children(bar)
        .child(text(words).font(SMALL_MEDIUM).color(look.muted))
        .child(compacts(look, main))
}

/// Compacts the context. While it cannot, it says why when the pointer rests on it.
fn compacts(look: &Look, main: &Main) -> El {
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

/// `61234` as `61k`, `1000000` as `1m`.
fn tokens(count: u64) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..1_000_000 => format!("{}k", count / 1_000),
        _ => format!("{}m", count / 1_000_000),
    }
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
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.details_hidden = !main.details_hidden;
            }
        })
        .child(icon(&icons::FILTER, 14.0).color(look.muted))
}
