//! On the page of all pull requests: the folded row of a stack, the layers it opens to, and the
//! "2/3" of a single row with its list (`PullRequestStackGroup`, `PullRequestStackPopover`).

use rune::{Align, Color, El, Side, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::issues::ago;
use talia_native_client::pull_list::Entry;
use talia_native_client::pull_review;
use talia_native_client::pull_stack;
use talia_native_client::pull_stack_list::{self, Dot, Link};
use talia_native_client::scheduled;

use crate::app::pull_stack_list::{Heard, Popover};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::pulls_view::{entry_row, status};
use crate::{icons, pane_view};

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn quiet(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted).truncate()
}

fn badge_key(one: &Entry) -> String {
    format!("pull-stack-badge:{}", one.key())
}

/// The "2/3" of a row that stands alone while it is in a stack.
pub(crate) fn badge(look: &Look, main: &Main, one: &Entry) -> Option<El> {
    let stack = one.stack?;
    let entry = one.clone();
    let words = format!(
        "View stack #{}, layer {} of {}",
        stack.number, stack.position, stack.size
    );
    let button = row()
        .key(badge_key(one))
        .role("button")
        .focusable(true)
        .label(words.clone())
        .help(words)
        .gap(3.0)
        .px(4.0)
        .radius(5.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(&icons::LAYERS, 12.0).color(look.muted))
        .child(quiet(look, format!("{}/{}", stack.position, stack.size)))
        .on_press(move |app: &mut App| {
            act(app, |main| main.toggle_pull_stack_popover(&entry));
        });
    Some(pane_view::opens(main, &badge_key(one), button))
}

fn dot(look: &Look, one: &Entry) -> El {
    let dot = el().w(7.0).h(7.0).radius(4.0);
    let color: Color = match pull_stack_list::dot(one) {
        Dot::Draft => return dot.border(1.5, look.muted),
        Dot::Merged => look.project(13),
        Dot::Closed => look.faint,
        Dot::Stuck => look.failed,
        Dot::Running => look.waiting,
        Dot::Fine => look.done,
    };
    dot.fill(color)
}

/// The line up the stack with this layer's node on it; the last one's stops at its node.
fn rail(look: &Look, one: &Entry, last: bool) -> El {
    let under = el().w(1.0).h(16.0);
    col()
        .w(16.0)
        .items_center()
        .child(el().w(1.0).h(14.0).fill(look.line))
        .child(dot(look, one))
        .child(if last { under } else { under.fill(look.line) })
}

fn chain(look: &Look, layers: &[&Entry]) -> El {
    let worst = pull_stack_list::worst(layers);
    let mut links = row().gap(5.0).items_center().min_w(0.0);
    for (at, link) in pull_stack_list::chain(layers).into_iter().enumerate() {
        if at > 0 {
            links = links.child(text("→").font(TINY).color(look.faint));
        }
        links = links.child(match link {
            Link::Hidden(count) => quiet(look, format!("+{count}")),
            Link::Layer(layer) => {
                let one = layers[layer];
                let stuck = layer == worst && pull_stack_list::rank(one) <= 2;
                let number = text(format!("#{}", one.number)).font(TINY).color(if stuck {
                    look.text
                } else {
                    look.muted
                });
                row()
                    .gap(3.0)
                    .items_center()
                    .child(dot(look, one))
                    .child(number)
            }
        });
    }
    links
}

/// The one row two or more layers fold into.
fn summary(look: &Look, layers: &[&Entry], key: &str, open: bool, now: i64, wide: f32) -> El {
    let folded = pull_stack_list::folded(layers);
    let bottom = layers[0];
    let worst = layers[folded.worst];
    let term = pull_review::term(&bottom.provider);
    let tone = if pull_stack_list::rank(worst) <= 2 {
        look.waiting
    } else if folded.all_drafts {
        look.muted
    } else {
        look.done
    };
    // The summed lines, and the signs of the layer that speaks for all.
    let spoken = Entry {
        additions: folded.additions,
        deletions: folded.deletions,
        ..if folded.all_drafts {
            Entry::default()
        } else {
            worst.clone()
        }
    };
    let signs = status(look, &spoken);
    let named = !folded.all_drafts && !folded.same_rank && !signs.is_empty();
    let mut first = row()
        .gap(8.0)
        .items_center()
        .child(
            text(bottom.title.clone())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate()
                .min_w(0.0),
        )
        .child(chain(look, layers))
        .child(icon(&icons::CHEVRON_DOWN, 13.0).color(look.faint))
        .child(col().grow(1.0));
    if folded.all_drafts {
        first = first
            .child(icon(&icons::PULL_REQUEST, 12.0).color(look.muted))
            .child(quiet(look, pull_stack_list::drafts(layers.len())));
    }
    if named {
        first = first.child(quiet(look, format!("#{}:", worst.number)));
    }
    let first = first.children(signs);
    let author = bottom.author.as_ref().map_or("ghost", |one| &one.login);
    let labelled = Entry {
        labels: folded.labels.clone(),
        ..bottom.clone()
    };
    let second = row()
        .gap(8.0)
        .items_center()
        .child(quiet(look, author))
        .child(quiet(look, bottom.repository.clone()))
        .child(quiet(look, bottom.head_branch.clone()).min_w(0.0))
        .children(crate::pull_list_rest_view::labels(look, &labelled, wide))
        .child(col().grow(1.0))
        .child(quiet(look, ago(&folded.updated_at, now)));
    let words = format!(
        "Stack of {} from #{}",
        pull_stack::counted(layers.len(), term),
        bottom.number
    );
    let toggled = key.to_owned();
    row()
        .key(format!("pull-stack-fold:{key}"))
        .role("button")
        .focusable(true)
        .label(words)
        .expanded(open)
        .px(10.0)
        .py(8.0)
        .gap(10.0)
        .radius(8.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| act(app, |main| main.fold_pull_stack(&toggled, !open)))
        .child(el().pt(2.0).child(icon(&icons::LAYERS, 16.0).color(tone)))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(first)
                .child(second),
        )
}

/// A folded stack, and its layers while it is open.
pub(crate) fn group(
    look: &Look,
    main: &Main,
    key: &str,
    layers: &[&Entry],
    now: i64,
    wide: f32,
    across: f32,
) -> El {
    let chosen = main.pulls.chosen();
    let holds = chosen.is_some_and(|chosen| layers.iter().any(|one| chosen.is(one)));
    let open = main.pull_stack_unfolded(key, holds);
    let mut group = col()
        .key(format!("pull-stack-group:{key}"))
        .child(summary(look, layers, key, open, now, wide));
    if open {
        let rows = layers.iter().enumerate().map(|(at, one)| {
            let last = at + 1 == layers.len();
            entry_row(
                look,
                main,
                one,
                now,
                wide,
                across,
                Some(rail(look, one, last)),
            )
        });
        group = group
            .radius(8.0)
            .border(1.0, look.line)
            .child(el().key("pull-stack-rule").h(1.0).w_full().fill(look.line))
            .children(rows);
    }
    group
}

fn layer_list(look: &Look, popover: &Popover, now: i64) -> Vec<El> {
    let one = &popover.entry;
    let number = one.stack.map_or(0, |stack| stack.number);
    let head = |words: String| {
        row()
            .key("pull-stack-pop-head")
            .gap(8.0)
            .px(6.0)
            .py(4.0)
            .items_center()
            .child(icon(&icons::LAYERS, 14.0).color(look.text))
            .child(text("Stack").font(TINY_MEDIUM).color(look.text))
            .child(quiet(look, words))
    };
    let said = |key: &str, words: &str| {
        let words = text(words.to_owned()).font(SMALL).color(look.muted).wrap();
        words.role("status").key(key.to_owned()).px(6.0).py(4.0)
    };
    match &popover.heard {
        Heard::Loading => vec![
            head(format!("#{number}")),
            said("pull-stack-pop-loading", "Loading stack…"),
        ],
        Heard::Alone => {
            let kind = pull_review::term(&one.provider);
            let words = format!("This {kind} is no longer in a stack.");
            vec![
                head(format!("#{number}")),
                said("pull-stack-pop-alone", &words),
            ]
        }
        Heard::Failed(why) => {
            let again = Button::new("Retry stack refresh")
                .variant(ButtonVariant::Neutral)
                .on_press(|app: &mut App, _: &mut Tx| act(app, Main::read_pull_stack_popover))
                .build(&look.kit)
                .key("pull-stack-pop-retry");
            vec![
                head(format!("#{number}")),
                said("pull-stack-pop-failed", why),
                row().key("pull-stack-pop-again").child(again),
            ]
        }
        Heard::Read(stack, read) => {
            let term = pull_review::term(&one.provider);
            let mut rows = vec![head(pull_stack::counted(stack.layers.len(), term))];
            // The top one first, down to the base.
            rows.extend(stack.layers.iter().rev().map(|layer| {
                let number = layer.number;
                let here = number == one.number;
                let item = crate::pull_stack_view::layer_item(look, layer, here, &one.provider)
                    // The card beside the list may hold the same layer.
                    .key(format!("pull-stack-pop-layer:{number}"))
                    .role("menuitem")
                    .focusable(true)
                    .hover_fill(look.hover)
                    .on_press(move |app: &mut App| {
                        act(app, |main| main.choose_stack_layer(number));
                    });
                if here { item.a11y_selected(true) } else { item }
            }));
            rows.push(
                quiet(look, stack.base.clone())
                    .key("pull-stack-pop-base")
                    .px(6.0),
            );
            let synced = format!("Synced {}", scheduled::relative(*read, now));
            rows.push(quiet(look, synced).key("pull-stack-pop-synced").px(6.0));
            rows
        }
    }
}

/// The list under the open "2/3", and what closes it on a press beside it.
pub(crate) fn popover(look: &Look, main: &Main) -> Option<[El; 2]> {
    let popover = main.pull_stack_popover()?;
    let anchor = pane_view::way_back(main, &badge_key(&popover.entry));
    let scrim = el()
        .key("pull-scrim")
        .a11y_hidden()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .anchored_backdrop(anchor.clone())
        .on_press(|app: &mut App| act(app, Main::close_pull_menu));
    let rows = layer_list(look, popover, main.time_noted());
    let list = crate::pulls_view::list(look, "pull-menu", "Stack", rows)
        .w(300.0)
        .anchored(anchor, Side::Bottom, Align::End, 4.0);
    Some([scrim, list])
}
