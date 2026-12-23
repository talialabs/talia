//! On a pull request's page: how far it is behind its base with the buttons that bring it up,
//! and the buttons of auto-merge.

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::{pull_branch, pull_review};

use crate::app::commits::pulls::{Page, Stack};
use crate::app::pull_branch::Drawn;
use crate::app::{App, Main};
use crate::look::{Look, SMALL};

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// "3 commits behind main", and the ways to bring it up.
pub(crate) fn behind(look: &Look, main: &Main, page: &Page, detail: &Detail) -> Option<El> {
    let behind = pull_branch::behind(detail)?;
    let said = pull_branch::behind_words(behind.by, &detail.base_branch);
    let drawn = Drawn {
        page: main.pull_key()?,
        head: detail.head_sha.clone(),
    };
    let running = main.pull_branch_running();
    let busy = running.is_some() || page.merging || !page.fresh;
    let buttons = { behind.methods.iter() }
        .filter(|_| main.pull_may_write())
        .map(|method| {
            let (method, drawn) = ((*method).to_owned(), drawn.clone());
            let key = format!("pull-update:{method}");
            Button::new(pull_branch::update_words(&method))
                .variant(ButtonVariant::Neutral)
                .disabled(busy)
                .on_press(move |app: &mut App| {
                    act(app, |main| main.update_pull_branch(&drawn, &method));
                })
                .build(&look.kit)
                .key(key)
        });
    let said = text(said)
        .font(SMALL)
        .color(look.waiting)
        .wrap()
        .role("status");
    let line = col().key("pull-behind").gap(6.0).child(said);
    let updating = (running == Some("update-branch"))
        .then(|| text("Updating the branch…").font(SMALL).color(look.muted));
    Some(
        line.child(row().key("pull-updates").gap(8.0).children(buttons))
            .children(updating),
    )
}

/// Switching auto-merge on, on a second press, or off; taking it out of the merge queue.
pub(crate) fn auto_merge(look: &Look, main: &Main, page: &Page, detail: &Detail) -> Option<El> {
    let may = |action| pull_review::can_perform(detail, action);
    let stacked = detail.may_be_stacked() && page.stack != Stack::Alone;
    if !main.pull_may_write() || stacked || detail.head_sha.is_none() {
        return None;
    }
    let off = may("disable-auto-merge");
    if !off && !may("enable-auto-merge") {
        return None;
    }
    let drawn = Drawn {
        page: main.pull_key()?,
        head: page.seen_head().map(str::to_owned),
    };
    let running = main.pull_branch_running();
    let armed = main.pull_auto_armed();
    let first = pull_branch::auto_merge_first(detail);
    let words = match running {
        Some("enable-auto-merge") => "Enabling...",
        Some("disable-auto-merge") => "Disabling...",
        _ if off && detail.merge_queue.is_some() => "Remove from queue",
        _ if off => "Disable auto-merge",
        _ if armed => "Confirm auto-merge?",
        _ if first => "Auto-merge",
        _ => "Enable auto-merge",
    };
    let variant = if first {
        ButtonVariant::Contrast
    } else {
        ButtonVariant::Neutral
    };
    let button = Button::new(words)
        .variant(variant)
        .disabled(running.is_some() || page.merging || !page.fresh)
        .on_press(move |app: &mut App| {
            let now = app.time();
            act(app, |main| {
                if off {
                    main.disable_pull_auto_merge(&drawn);
                } else {
                    main.enable_pull_auto_merge(&drawn, now);
                }
            });
        })
        .build(&look.kit)
        .key(if off { "pull-auto-off" } else { "pull-auto" })
        // The question ends with a press anywhere else.
        .on_any_press(|app: &mut App, _, at, _| {
            if at.x < 0.0 || at.y < 0.0 || at.x > at.w || at.y > at.h {
                act(app, |main| {
                    main.disarm_pull_branch();
                });
            }
        });
    Some(row().key("pull-auto-row").child(button))
}
