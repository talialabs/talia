//! On a pull request's page: the stack it is in, what can be done with the whole of it, the
//! question before that and what became of each layer (`PullRequestStackMenu`,
//! `PullRequestStackLayers`).

use rune::{Color, El, Icon, Tx, col, el, icon, row, text};
use talia_native_client::commits::pulls::{self, Detail};
use talia_native_client::pull_review;
use talia_native_client::pull_stack::{self, Act, Layer, Stack};
use talia_native_client::scheduled;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::commits::pulls::{Page, Stack as Membership};
use crate::app::pull_stack::Drawn;
use crate::app::{App, Main};
use crate::git_actions::pull::{card as framed, heading, quiet};
use crate::icons;
use crate::keys;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn line(look: &Look, words: &str) -> El {
    text(words.to_owned()).font(SMALL).color(look.text).wrap()
}

fn warning(look: &Look, words: &str) -> El {
    let words = text(words.to_owned()).font(SMALL).color(look.waiting);
    words.wrap().role("status")
}

/// Why nothing may be written to this one, where its stack keeps it so.
pub(crate) fn held(look: &Look, main: &Main) -> Option<El> {
    main.pull_stack_held().then(|| {
        let words = "A stack action that covers this pull request is under way, or it is not \
                     known how it ended. It is not merged, closed or moved from here until then.";
        warning(look, words).key("pull-stack-held")
    })
}

/// The stack of the shown page's pull request.
pub(crate) fn card(look: &Look, main: &Main, page: &Page, detail: &Detail) -> Option<El> {
    let report = report(look, main);
    // The host said it is in none.
    let stack = main
        .pull_stack()
        .filter(|_| page.stack != Membership::Alone);
    if stack.is_none() && report.is_none() {
        return (page.stack == Membership::Failed && detail.may_be_stacked()).then(|| {
            retry(
                look,
                "Couldn't check stack membership",
                "Retry stack lookup",
            )
        });
    }
    let mut card = framed(look);
    if let Some(stack) = stack {
        card = listed(look, main, page, detail, stack, card);
    }
    Some(card.children(report).key("pull-stack"))
}

fn retry(look: &Look, words: &str, again: &str) -> El {
    let button = Button::new(again)
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::refresh_pull))
        .key("pull-stack-retry");
    col()
        .key("pull-stack-unread")
        .gap(6.0)
        .child(warning(look, words))
        .child(row().child(button))
}

fn listed(look: &Look, main: &Main, page: &Page, detail: &Detail, stack: &Stack, card: El) -> El {
    let term = pull_review::term(&detail.provider);
    let size = stack.layers.len();
    let head = row()
        .gap(8.0)
        .items_center()
        .child(heading(look, "Stack"))
        .child(quiet(look, pull_stack::counted(size, term)));
    let number = main.shown_pull().map_or(0, |shown| shown.number);
    // The top one first, down to the base.
    let layers = { stack.layers.iter().rev() }
        .map(|layer| row_of(look, main, layer, number, &detail.provider));
    let mut card = card
        .child(head)
        .child(col().key("pull-stack-layers").children(layers))
        .child(quiet(look, stack.base.clone()).key("pull-stack-base"))
        .children(main.pull_stack_synced().map(|(read, now)| {
            let words = format!("Synced {}", scheduled::relative(read, now));
            quiet(look, words).key("pull-stack-synced")
        }));
    card = match page.stack {
        Membership::Failed => card.child(retry(
            look,
            "Stack data may be stale. We couldn’t refresh it.",
            "Retry stack refresh",
        )),
        Membership::Unknown => card.child(warning(look, "Refreshing stack… Showing saved data.")),
        _ => card,
    };
    card.children(actions(look, main, stack, number))
}

/// The sign of a layer's state, with the rail down to the one below.
fn state_sign(look: &Look, layer: &Layer) -> El {
    let (sign, color): (&'static Icon, Color) = match layer.state.as_str() {
        "merged" => (&icons::MERGE, look.project(13)),
        "closed" => (&icons::PULL_REQUEST, look.failed),
        _ if layer.is_draft == Some(true) => (&icons::PULL_REQUEST, look.muted),
        _ => (&icons::PULL_REQUEST, look.done),
    };
    let mark = el()
        .role("img")
        .label(layer.state_words())
        .child(icon(sign, 14.0).color(color));
    col()
        .items_center()
        .gap(2.0)
        .child(mark)
        .child(el().w(1.0).h(10.0).fill(look.line))
}

fn row_of(look: &Look, main: &Main, layer: &Layer, current: u64, provider: &str) -> El {
    let here = layer.number == current;
    let number = layer.number;
    let badge = if here {
        match pull_review::term(provider) {
            "merge request" => "This MR",
            "change request" => "This change request",
            _ => "This PR",
        }
    } else {
        match layer.state_words() {
            "Open" => "",
            other => other,
        }
    };
    let under = format!("#{number} {}", layer.head_branch);
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .child(
            text(layer.name().to_owned())
                .font(SMALL)
                .color(look.text)
                .truncate(),
        )
        .child(text(under).font(TINY).color(look.muted).truncate());
    let item = row()
        .key(format!("pull-stack-layer:{number}"))
        .label(format!(
            "#{number} {}, {}{}",
            layer.name(),
            layer.state_words(),
            if here { ", this one" } else { "" }
        ))
        .gap(8.0)
        .px(6.0)
        .py(3.0)
        .radius(7.0)
        .items_center()
        .child(state_sign(look, layer))
        .child(words)
        .children((!badge.is_empty()).then(|| text(badge).font(TINY_MEDIUM).color(look.muted)));
    // Told apart from what was there when the person last looked.
    let newer = !here
        && main
            .pull_stack()
            .is_some_and(|stack| main.pull_stack_newer(stack, number));
    let item = item.children(newer.then(|| {
        let words = "new commits you have not seen";
        text(words).font(TINY_MEDIUM).color(look.waiting)
    }));
    // Beside the list of all pull requests another layer cannot be chosen from here.
    if here {
        item.fill(look.hover)
    } else if main.page().is_some() {
        item
    } else {
        item.role("button")
            .focusable(true)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| act(app, |main| main.open_stack_layer(number)))
    }
}

/// The buttons, the way of merging, and why something is dimmed.
fn actions(look: &Look, main: &Main, stack: &Stack, number: u64) -> Option<El> {
    let page = main.pull_key()?;
    let method = main.merge_method().unwrap_or_default();
    let drawn = Drawn {
        page,
        stack: stack.clone(),
        number,
        method: method.clone(),
    };
    let running = main.pull_stack_running();
    let count = stack.touched(Act::Merge, number).len();
    let mut why: Option<String> = None;
    let mut merges = false;
    let offered = [
        (
            Act::Merge,
            "pull-stack-merge",
            format!("Merge stack ({count})"),
        ),
        (
            Act::Arm,
            "pull-stack-arm",
            format!("Auto-merge stack ({count})"),
        ),
        (Act::Rebase, "pull-stack-rebase", "Rebase stack".to_owned()),
    ];
    let mut buttons: Vec<El> = { offered.into_iter() }
        .filter_map(|(kind, key, words)| {
            let offer = main.pull_stack_offer(kind)?;
            merges |= kind != Act::Rebase;
            why = why
                .take()
                .or_else(|| offer.clone().filter(|why| !why.is_empty()));
            let drawn = drawn.clone();
            let button = Button::new(words)
                .variant(Variant::Secondary)
                .size(Size::Xs)
                .disabled(offer.is_some())
                .build(look.paint())
                .on_press(move |app: &mut App| {
                    act(app, |main| main.ask_stack_action(&drawn, kind));
                });
            Some(button.key(key))
        })
        .collect();
    buttons.extend(disarm(look, main));
    // The host cannot merge through it, so neither merging nor arming is offered.
    let conflicts = { main.pull_page().and_then(|page| page.detail.as_ref()) }
        .filter(|detail| {
            crate::app::pull_stack::OFFERED
                && detail.mergeability == "conflicting"
                && detail.capabilities.stack_actions
        })
        .map(|detail| {
            let base = &detail.base_branch;
            format!("Resolve the conflicts with {base} before merging.")
        });
    if buttons.is_empty() && running.is_none() && conflicts.is_none() {
        return None;
    }
    let methods = main.pull_page().and_then(|page| page.detail.as_ref());
    let methods = methods.map(Detail::merge_methods).unwrap_or_default();
    let radios = (merges && methods.len() > 1).then(|| {
        let chosen = method.clone();
        let choices = methods.into_iter().map(move |one| {
            let on = one == chosen;
            let one = one.to_owned();
            let words = pulls::method_words(&one);
            let choice = row()
                .key(format!("pull-stack-method:{one}"))
                .role("radio")
                .checked(on)
                .focusable(true)
                .label(words)
                .h(26.0)
                .px(10.0)
                .radius(7.0)
                .items_center()
                .border(1.0, if on { look.text } else { look.line })
                .hover_fill(look.hover)
                .child(text(words).font(TINY_MEDIUM).color(look.text));
            if running.is_some() {
                return choice.aria_disabled(true);
            }
            choice.on_press(move |app: &mut App| act(app, |main| main.choose_merge_method(&one)))
        });
        row()
            .key("pull-stack-methods")
            .role("radiogroup")
            .label("Stack merge method")
            .gap(6.0)
            .flex_wrap()
            .children(choices)
    });
    Some(
        col()
            .key("pull-stack-actions")
            .gap(8.0)
            .children(radios)
            .child(
                row()
                    .key("pull-stack-buttons")
                    .gap(8.0)
                    .flex_wrap()
                    .children(buttons),
            )
            .children(why.map(|why| warning(look, &why).key("pull-stack-why")))
            .children(conflicts.map(|words| warning(look, &words).key("pull-stack-conflicts")))
            .children(
                running.map(|kind| {
                    line(look, pull_stack::running_words(kind)).key("pull-stack-running")
                }),
            ),
    )
}

/// Takes the stack's auto-merge back. There is nothing to ask: nothing gets merged by it.
fn disarm(look: &Look, main: &Main) -> Option<El> {
    let page = main.pull_page()?;
    let detail = page.detail.as_ref()?;
    if !main.pull_stack_armed() {
        return None;
    }
    let drawn = crate::app::pull_branch::Drawn {
        page: main.pull_key()?,
        head: page.seen_head().map(str::to_owned),
    };
    let busy = !page.fresh
        || page.merging
        || page.stack != Membership::Stacked
        || detail.merge_queue.is_some()
        || main.pull_branch_running().is_some()
        || main.pull_stack_held();
    let button = Button::new("Cancel stack auto-merge")
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .disabled(busy)
        .build(look.paint())
        .on_press(move |app: &mut App| act(app, |main| main.disarm_stack(&drawn)));
    Some(button.key("pull-stack-disarm"))
}

/// What became of each layer of the last request.
fn report(look: &Look, main: &Main) -> Option<El> {
    let (stack, report) = main.pull_stack_report()?;
    let stack = stack.to_owned();
    let title = match report.sent.act {
        Act::Merge => "Last stack merge",
        Act::Arm => "Last stack auto-merge",
        Act::Rebase => "Last stack rebase",
    };
    let lines = pull_stack::report(
        &report.sent,
        &report.outcome,
        report.now.as_ref(),
        report.failed,
    );
    // Why it stopped stands beside the layer it names, else under them all.
    let stopped = report.why.as_deref().and_then(pull_stack::stopped_at);
    let stopped = stopped.and_then(|number| {
        let mut layers = report.sent.layers.iter();
        layers.position(|layer| layer.0 == number)
    });
    let why = |at: Option<usize>| {
        let words = report.why.as_deref().filter(|_| at == stopped);
        words.map(|words| warning(look, words).key("pull-stack-stop"))
    };
    let dismiss = Button::new("Dismiss")
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App| act(app, |main| main.dismiss_stack_report(&stack)))
        .key("pull-stack-dismiss");
    Some(
        col()
            .key("pull-stack-report")
            .gap(4.0)
            .role("status")
            .child(text(title).font(SMALL_MEDIUM).color(look.title))
            .children(lines.iter().enumerate().map(|(at, said)| {
                col()
                    .key(format!("pull-stack-result:{at}"))
                    .child(line(look, said))
                    .children(why(Some(at)))
            }))
            .children(why(None))
            .child(row().key("pull-stack-report-end").child(dismiss)),
    )
}

/// "#44: 1 of 2 checks failing.", where one of the page's pull request has not passed.
fn checks_line(detail: &Detail, number: u64) -> Option<String> {
    let count = |statuses: &[&str]| {
        { detail.checks.iter() }
            .filter(|check| statuses.contains(&check.status.as_str()))
            .count()
    };
    let failed = count(&["failure", "cancelled"]);
    let (count, what) = if failed > 0 {
        (failed, "failing")
    } else {
        (count(&["pending", "action-required"]), "running")
    };
    let all = detail.checks.len();
    (count > 0).then(|| format!("#{number}: {count} of {all} checks {what}."))
}

/// The question, over the window.
pub(crate) fn dialog(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(question) = main.pull_stack_question() else {
        return;
    };
    let Some(detail) = main.pull_page().and_then(|page| page.detail.as_ref()) else {
        return;
    };
    let look = &app.look(dark);
    let stack = &question.stack;
    let kind = question.act;
    let touched = stack.touched(kind, question.number);
    let term = pull_review::term(&detail.provider);
    let title = pull_stack::title(kind, touched.len(), term);
    let said = pull_stack::description(
        kind,
        question.number,
        &stack.base,
        &question.method,
        pull_stack::host_words(&detail.provider),
    );
    // Each with the commit that is sent for it.
    let listed = touched.iter().map(|layer| {
        let sha = layer.head_sha.as_deref().map_or("", pull_stack::short);
        let state = layer.state_words();
        col()
            .key(format!("stack-ask:{}", layer.number))
            .px(10.0)
            .py(4.0)
            .radius(7.0)
            .fill(look.hover)
            .child(line(look, &format!("#{} {}", layer.number, layer.name())))
            .child(quiet(look, format!("{state} · at {sha}")))
            .children(
                (layer.number != question.number && main.pull_stack_newer(stack, layer.number))
                    .then(|| warning(look, "new commits you have not seen")),
            )
    });
    let left = stack.left_out(kind, question.number);
    // A question drawn anew is a new card: it is said to have come up again.
    let name = if question.changed > 0 {
        format!("stack-question:{}", question.changed)
    } else {
        "stack-question".to_owned()
    };
    // Said as the single merge says them; only this pull request's checks were read.
    let merges = kind != Act::Rebase;
    let checks = merges
        .then(|| checks_line(detail, question.number))
        .flatten();
    let unread = (merges && touched.len() > 1)
        .then(|| "The checks of the other layers were not read.".to_owned());
    let later = (kind == Act::Arm)
        .then(|| "Commits pushed to these layers later are merged too.".to_owned());
    // Its yes is dimmed while the pull request is read.
    let reading = main.pull_page().is_some_and(|page| page.reading);
    let yes = Button::new(pull_stack::yes_words(kind))
        .variant(Variant::Default)
        .size(Size::Xs)
        .disabled(reading || main.pull_stack_offer(kind) != Some(None))
        .build(look.paint())
        .on_press(keys::meant(|app: &mut App, tx: &mut Tx| {
            let (clock, double) = (tx.clock(), tx.double_click_interval());
            let now = app.time();
            act(app, |main| {
                if main.stack_takes_answer(clock, double) {
                    main.confirm_stack_action(now);
                }
            });
        }))
        .key("stack-confirm")
        .press_on_return();
    let no = Button::new("Cancel")
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| {
            let (clock, double) = (tx.clock(), tx.double_click_interval());
            act(app, |main| {
                if main.stack_takes_answer(clock, double) {
                    main.keep_stack();
                }
            });
        })
        .key("stack-cancel")
        .press_on_return()
        // It has the keyboard when the question opens, so that Return says no.
        .autofocus();
    let what = if question.checks_changed {
        "A check of this pull request changed while you were asked. Look again."
    } else {
        "The stack changed while you were asked. Look again."
    };
    let changed = (question.changed > 0).then(|| warning(look, what));
    let card = col()
        .key(name)
        .role("alertdialog")
        .label(title.as_str())
        .w(460.0)
        .max_w_full()
        .max_h(560.0)
        .padding(20.0)
        .gap(10.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .on_mount(|app: &mut App, tx: &mut Tx| {
            let clock = tx.clock();
            act(app, |main| main.stack_question_shown(clock));
        })
        .modal(false, |app: &mut App| act(app, Main::keep_stack))
        .child(text(title).font(TITLE).color(look.text).wrap())
        .children(changed)
        .child(text(said).font(SMALL.lh(18.0)).color(look.muted).wrap())
        .child(
            col()
                .key("stack-ask-layers")
                .gap(4.0)
                .max_h(240.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .children(listed),
        )
        .children(left.map(|left| line(look, &left).key("stack-ask-left")))
        .children(checks.map(|words| warning(look, &words).key("stack-ask-checks")))
        .children(unread.map(|words| quiet(look, words).key("stack-ask-unread")))
        .children(later.map(|words| warning(look, &words).key("stack-ask-later")))
        .child(
            row()
                // What stands above it comes and goes.
                .key("stack-ask-answers")
                .gap(8.0)
                .pt(6.0)
                .child(el().grow(1.0))
                .child(no)
                .child(yes),
        );
    layer.push(
        col()
            .key("stack-question-veil")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .px(16.0)
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    );
}
