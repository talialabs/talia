//! On a pull request's page: how far it is behind its base with the buttons that bring it up,
//! and the buttons of auto-merge.

use rune::{El, Tx, col, row, text};
use rune_kit::MenuItem;
use talia_native_client::commits::pulls::{self, Detail};
use talia_native_client::{pull_branch, pull_review};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::commits::pulls::{Page, Stack};
use crate::app::notices::Notice;
use crate::app::pull_branch::Drawn;
use crate::app::{App, Main};
use crate::icons;
use crate::keys;
use crate::look::{Look, SMALL};

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// The ways to bring a branch that is behind up to its base.
pub(crate) fn behind(look: &Look, main: &Main, page: &Page, detail: &Detail) -> Option<El> {
    let behind = pull_branch::behind(detail)?;
    let drawn = Drawn {
        page: main.pull_key()?,
        head: detail.head_sha.clone(),
    };
    let running = main.pull_branch_running();
    let busy = running.is_some() || page.merging || !page.fresh || main.pull_stack_held();
    let armed = main.pull_rebase_armed();
    let buttons = { behind.methods.iter() }
        .filter(|_| main.pull_may_write())
        .map(|method| {
            let (method, drawn) = ((*method).to_owned(), drawn.clone());
            let key = format!("pull-update:{method}");
            let rebase = method == "rebase";
            let words = if armed && method == "rebase" {
                "Confirm rebase?"
            } else {
                pull_branch::update_words(&method)
            };
            let button = Button::new(words)
                .variant(Variant::Secondary)
                .size(Size::Compact)
                .disabled(busy)
                .busy(running == Some("update-branch"))
                .build(look.paint())
                .on_press(keys::confirms(
                    move |main| {
                        rebase
                            .then(|| main.pull_action_asked("update-branch"))
                            .flatten()
                    },
                    move |app: &mut App, _: &mut Tx| {
                        let now = app.time();
                        act(app, |main| main.update_pull_branch(&drawn, &method, now));
                    },
                ))
                .key(key);
            // The other button of the two must not take the question back before it is asked.
            if rebase {
                ends_question(button, main, "update-branch")
            } else {
                button
            }
        });
    let said = text("Changes can be cleanly merged.")
        .font(SMALL)
        .color(look.muted)
        .wrap();
    let line = col().key("pull-behind").gap(6.0).child(said);
    let updating = (running == Some("update-branch"))
        .then(|| text("Updating the branch…").font(SMALL).color(look.muted));
    // What a rebase does, said once it is asked about.
    let question = armed.then(|| {
        let mut words = pull_branch::REBASE_QUESTION.to_owned();
        match page.stack {
            _ if !detail.may_be_stacked() => {}
            Stack::Alone => {}
            Stack::Stacked => words.push_str(" The layers above it stay on the old commits."),
            _ => words.push_str(" In a stack, the layers above stay on the old commits."),
        }
        said_beside(look, "pull-rebase-question", words)
    });
    Some(
        line.child(row().key("pull-updates").gap(8.0).children(buttons))
            .children(question)
            .children(updating),
    )
}

pub(crate) fn said_beside(look: &Look, key: &str, words: String) -> El {
    let words = text(words).font(SMALL).color(look.waiting).wrap();
    col().key(key).child(words.role("status"))
}

/// A question ends with a press anywhere else. It is that of one page of one server: the same
/// button of a page beside it is elsewhere too, and leaves that page's own question.
fn ends_question(button: El, main: &Main, action: &'static str) -> El {
    let (pane, page) = (main.keyboard_pane(), main.pull_key().unwrap_or_default());
    button.on_any_press(move |app: &mut App, _, at, _| {
        if (at.x < 0.0 || at.y < 0.0 || at.x > at.w || at.y > at.h)
            && let Some(main) = app.main_with_mut(pane)
        {
            main.disarm_pull_question(&page, action);
        }
    })
}

/// Switching auto-merge on, on a second press, or off; taking it out of the merge queue.
pub(crate) struct Auto {
    /// The host is going to merge it: what is offered is taking that back.
    off: bool,
    /// It is what is to be done next, before merging.
    pub first: bool,
    words: &'static str,
    disabled: bool,
    /// What the second press answers, or why the item is off.
    pub said: Option<String>,
    drawn: Drawn,
}

impl Auto {
    fn press(&self) -> impl Fn(&mut App, &mut Tx) + use<> {
        let (off, drawn) = (self.off, self.drawn.clone());
        let asked = move |main: &Main| {
            let since = main.pull_action_asked("enable-auto-merge");
            since.filter(|_| !off)
        };
        keys::confirms(asked, move |app: &mut App, _: &mut Tx| {
            let now = app.time();
            act(app, |main| {
                if off {
                    main.disable_pull_auto_merge(&drawn);
                } else {
                    main.enable_pull_auto_merge(&drawn, now);
                }
            });
        })
    }
}

/// What is offered of auto-merge, or why taking it back is not.
pub(crate) fn auto_merge(
    main: &Main,
    page: &Page,
    detail: &Detail,
) -> Result<Option<Auto>, &'static str> {
    let may = |action| pull_review::can_perform(detail, action);
    if !main.pull_may_write() || detail.state != "open" {
        return Ok(None);
    }
    let running = main.pull_branch_running();
    let queued = detail.merge_queue.is_some();
    let waiting = queued || detail.auto_merge_enabled == Some(true);
    let off = waiting && may("disable-auto-merge");
    if waiting && !off {
        return Err(
            "You need write access on this repository to stop it being merged for you once it is \
             ready.",
        );
    }
    let stacked = detail.may_be_stacked() && page.stack != Stack::Alone;
    let in_stack = stacked && page.stack == Stack::Stacked && page.stack_number.is_some();
    if off && queued && in_stack {
        return Err("It is queued as part of a stack; take it out in the browser.");
    }
    // Switching off names the stack, so it waits to know it.
    let unknown = (off && stacked && !in_stack).then_some(if page.stack == Stack::Unknown {
        "Checking stack membership…"
    } else {
        "Couldn't check stack membership"
    });
    let enabling = running == Some("enable-auto-merge");
    // A draft and one with conflicts have no way of being merged yet.
    let no_way = detail.head_sha.is_none() || main.merge_method().is_none();
    if !off && !enabling && (stacked || no_way || !may("enable-auto-merge")) {
        return Ok(None);
    }
    let Some(key) = main.pull_key() else {
        return Ok(None);
    };
    let armed = main.pull_auto_armed();
    let first = !off && pull_branch::auto_merge_first(detail);
    let words = match running {
        Some("enable-auto-merge") => "Enabling...",
        Some("disable-auto-merge") => "Disabling...",
        _ if off && queued => "Remove from queue",
        _ if off => "Disable auto-merge",
        _ if armed => "Confirm auto-merge?",
        _ if first => "Auto-merge",
        _ => "Enable auto-merge",
    };
    let question = (armed && !off).then(|| pull_branch::auto_merge_question(detail));
    Ok(Some(Auto {
        off,
        first,
        words,
        disabled: running.is_some()
            || page.merging
            || !page.fresh
            || unknown.is_some()
            || main.pull_stack_held(),
        said: question.or_else(|| unknown.map(str::to_owned)),
        drawn: Drawn {
            page: key,
            head: page.seen_head().map(str::to_owned),
        },
    }))
}

/// The button, where auto-merge is what comes next.
pub(crate) fn auto_button(look: &Look, main: &Main, detail: &Detail, auto: &Auto) -> El {
    // With one way of merging nothing else on the page says which it is.
    let named = match detail.merge_methods()[..] {
        [method] => Some(format!("{}: {}", auto.words, pulls::method_words(method))),
        _ => None,
    };
    let button = Button::new(auto.words)
        .variant(Variant::Default)
        .size(Size::Compact)
        .disabled(auto.disabled)
        .build(look.paint())
        .on_press(auto.press())
        .key("pull-auto");
    let button = ends_question(button, main, "enable-auto-merge");
    match named {
        Some(named) => button.label(named),
        None => button,
    }
}

/// The press of an item that asks first: the menu stays while it does.
pub(crate) fn closes(
    press: impl Fn(&mut App, &mut Tx),
    asks: impl Fn(&Main) -> bool,
) -> impl Fn(&mut App, &mut Tx) {
    move |app, tx| {
        press(app, tx);
        if let Some(main) = app.main_mut()
            && !asks(main)
        {
            main.show_pull_more(false);
        }
    }
}

/// The item of the menu of more actions, everywhere else.
pub(crate) fn auto_item(auto: &Auto) -> MenuItem {
    let item = MenuItem::new(auto.words)
        .key(if auto.off {
            "pull-auto-off"
        } else {
            "pull-auto"
        })
        .icon(&icons::MERGE)
        // The first press only asks.
        .close_on_select(false)
        .aria_disabled(auto.disabled)
        .on_select_tx(closes(auto.press(), Main::pull_auto_armed));
    match &auto.said {
        Some(said) => item.description(said.clone()).wrap(true),
        None => item,
    }
}

/// "Approve workflows to run", among the checks: asked for on a second press, with what will
/// run said beside it.
pub(crate) fn approve(look: &Look, main: &Main, page: &Page, detail: &Detail) -> Option<El> {
    const ACTION: &str = "approve-workflows";
    // Runs are not approved past a head nobody saw.
    let seen = detail.head_sha.is_some() && page.unseen_head().is_none();
    if !seen || !main.pull_may_write() || !pull_review::can_perform(detail, ACTION) {
        return None;
    }
    let drawn = Drawn {
        page: main.pull_key()?,
        head: page.seen_head().map(str::to_owned),
    };
    let armed = main.pull_branch_asks(ACTION);
    let running = main.pull_branch_running();
    let words = match () {
        () if running == Some(ACTION) => "Approving...",
        () if armed => "Confirm approve?",
        () => "Approve workflows to run",
    };
    let question = armed.then(|| {
        let count = detail.workflow_approvals_required.unwrap_or(0);
        let runs = if count == 1 {
            "1 workflow run".to_owned()
        } else {
            format!("{count} workflow runs")
        };
        let sha: String =
            { drawn.head.as_deref() }.map_or_else(String::new, |sha| sha.chars().take(7).collect());
        let words = format!(
            "This lets {runs} of {} at {sha} run, with the code of this {}.",
            detail.head_branch,
            pull_review::term(&detail.provider)
        );
        said_beside(look, "pull-approve-question", words)
    });
    let button = Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .icon(&icons::PLAY)
        .disabled(running.is_some() || page.merging || !page.fresh || main.pull_stack_held())
        .busy(running == Some(ACTION))
        .build(look.paint())
        .on_press(keys::confirms(
            |main: &Main| main.pull_action_asked(ACTION),
            move |app: &mut App, _: &mut Tx| {
                let now = app.time();
                act(app, |main| main.press_pull_action(&drawn, ACTION, now));
            },
        ))
        // As wide either way, so that the confirming press lands on it.
        .min_w(220.0)
        .key("pull-do:approve-workflows");
    Some(
        col()
            .key("pull-approve")
            .gap(6.0)
            .child(row().child(ends_question(button, main, ACTION)))
            .children(question),
    )
}

const WORKS: &str = "Working...";
const REVERTS: &str = "Revert asked for";

/// How wide a small button is that may say each of these, in the font and size that are set.
fn room(look: &Look, says: &[&str]) -> f32 {
    let (bounds, kit) = (Size::Compact.bounds(), &look.kit);
    let font = rune::tok::TextStyle {
        size: kit.text_size(bounds.words),
        line_height: 0.0,
        ..kit.ty.ui_medium
    };
    let wide = |words: &&str| rune::text::measure(words, &[], font, None).0;
    let words = says.iter().map(wide).fold(0.0, f32::max);
    words.ceil() + 2.0 * bounds.pad + 1.0
}

/// The rest of what can be done with it (`PullRequestActionsMenu`): copying, closing and so on.
pub(crate) fn more(look: &Look, main: &Main, page: &Page, detail: &Detail) -> Option<El> {
    let shown = main.shown_pull()?;
    let number = shown.number;
    // A fork's branch is in the fork.
    let repository = detail
        .head_repository_name_with_owner
        .clone()
        .unwrap_or_else(|| {
            shown.payload["repository"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        });
    let drawn = Drawn {
        page: main.pull_key()?,
        head: page.seen_head().map(str::to_owned),
    };
    let term = pull_review::term(&detail.provider);
    let running = main.pull_branch_running();
    let busy = running.is_some() || page.merging || !page.fresh || main.pull_stack_held();
    let address = detail.url.clone();
    let copy = Button::new("Copy link")
        .variant(Variant::Ghost)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| {
            tx.copy(address.clone());
            act(app, |main| {
                main.notify(Notice::success("Link copied"));
            });
        })
        .key("pull-copy-link");
    let offered = [
        ("draft", "Convert to draft", ""),
        ("close", "Close", "Confirm close?"),
        ("reopen", "Reopen", ""),
        ("revert", "Revert changes", "Confirm revert?"),
        ("delete-branch", "Delete branch", "Confirm delete branch?"),
    ];
    let room = |action: &str, words: &str, again: &str| match action {
        // One that asks nothing is as wide as what it says.
        _ if again.is_empty() => 0.0,
        "revert" => room(look, &[words, again, WORKS, REVERTS]),
        _ => room(look, &[words, again, WORKS]),
    };
    let mut question = None;
    let buttons: Vec<El> = { offered.into_iter() }
        .filter(|(action, ..)| main.pull_may_write() && pull_review::can_perform(detail, action))
        .map(|(action, words, again)| {
            let room = room(action, words, again);
            let armed = !again.is_empty() && main.pull_branch_asks(action);
            if armed && question.is_none() {
                let head = &detail.head_branch;
                let base = &detail.base_branch;
                question = match action {
                    "delete-branch" => {
                        let mut words = format!(
                            "This deletes {head} from {repository}. Local branches and worktrees \
                             are not changed."
                        );
                        if detail.state == "closed" {
                            words.push_str(" It was not merged.");
                        }
                        if let Some(above) = page.above {
                            words.push_str(&format!(
                                " #{above}, above it in the stack, has {head} as its base."
                            ));
                        }
                        Some(words)
                    }
                    "revert" => Some(format!(
                        "This opens a {term} that takes #{number} ({head}) out of {base}."
                    )),
                    _ => None,
                };
            }
            let sent = main.pull_action_sent(&drawn, action);
            let words = match () {
                () if running == Some(action) => WORKS,
                () if sent => REVERTS,
                () if armed => again,
                () => words,
            };
            let drawn = drawn.clone();
            let button = Button::new(words)
                .variant(Variant::Ghost)
                .size(Size::Compact)
                .disabled(busy || sent)
                .busy(running == Some(action))
                .build(look.paint())
                .on_press(keys::confirms(
                    move |main: &Main| main.pull_action_asked(action),
                    move |app: &mut App, _: &mut Tx| {
                        let now = app.time();
                        act(app, |main| main.press_pull_action(&drawn, action, now));
                    },
                ))
                // As wide either way, so that the confirming press lands on it. The words begin
                // where they do in the question, not in the middle of the room for it.
                .min_w(room)
                .justify_start()
                .key(format!("pull-do:{action}"));
            ends_question(button, main, action)
        })
        .collect();
    // What changes it stays together where the line is too short for all.
    let changes = (!buttons.is_empty()).then(|| {
        row()
            .key("pull-changes")
            .gap(4.0)
            .flex_wrap()
            .max_w_full()
            .children(buttons)
    });
    let row = row()
        .key("pull-more-row")
        // The words begin where the cards do.
        .ml(-Size::Compact.bounds().pad)
        .gap(4.0)
        .flex_wrap()
        .child(copy)
        .children(changes);
    let question = question.map(|words| said_beside(look, "pull-more-question", words));
    Some(
        col()
            .key("pull-more")
            .gap(6.0)
            .child(row)
            .children(question)
            .children(crate::pull_stack_view::held(look, main)),
    )
}
