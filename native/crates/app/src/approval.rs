//! The card of an approval that waits, and the line of one that was answered (the web app's
//! `TimelinePendingApprovalRow.tsx` and `ComposerPendingApprovalActions.tsx`).

use std::ops::Range;

use rune::tok::TextStyle;
use rune::{Color, El, Icon, ScrollSpec, Span, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};
use talia_native_client::output::{Detail, Fetch};
use talia_native_client::requests::{Approval, Choose, Decision, File, Reply, verdict};

use crate::app::App;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::rows::Shown;

const LOST: &str = "Provider process is gone. Interrupt or restart the run to respond.";
const LOST_CHILD: &str =
    "Provider process is gone. Interrupt or restart the child thread to respond.";

pub fn card(approval: &Approval, shown: &Shown) -> El {
    let look = shown.look;
    let child = shown.aside.child.as_ref();
    let (heading, label) = match child {
        Some(child) => (
            format!("Approval needed from {}", child.title),
            format!("Approval from {}", child.title),
        ),
        None => (approval.title().to_owned(), approval.title().to_owned()),
    };
    let open = child.map(|child| {
        let thread = child.thread.clone();
        Button::new("Open subagent")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_related(&thread);
                }
            })
            .build(&look.kit)
            .key("open-child")
    });
    let title = row()
        .gap(8.0)
        .items_center()
        .child(icon(&icons::GUARDED, 16.0).color(look.waiting))
        .child(text(heading).font(TITLE).color(look.text).truncate())
        .children((!approval.app.is_empty()).then(|| {
            text(approval.app.as_str())
                .font(SMALL)
                .color(look.muted)
                .truncate()
        }))
        .children(open.map(|open| row().grow(1.0).justify_end().child(open)));
    let reason = (!approval.reason.is_empty()).then(|| {
        text(approval.reason.as_str())
            .font(SMALL)
            .color(look.muted)
            .wrap_anywhere()
            .selectable(true)
    });
    let lost = (approval.waiting.reply == Reply::Lost).then(|| {
        let words = if child.is_some() { LOST_CHILD } else { LOST };
        text(words).font(SMALL).color(look.waiting).wrap()
    });
    let error = shown.aside.card.error.as_ref().map(|error| {
        col()
            .role("alert")
            .child(text(error.as_str()).font(SMALL).color(look.failed).wrap())
    });
    col().py(6.0).child(
        col()
            .key("approval")
            .role("group")
            .label(label)
            .padding(12.0)
            .gap(10.0)
            .radius(14.0)
            .fill(look.card)
            .border(1.0, look.line)
            .child(title)
            .child(well(approval, shown))
            .children(reason)
            .children(lost)
            .child(actions(approval, shown))
            .children(error),
    )
}

/// What is asked for: the command, the files, or the words of the request.
fn well(approval: &Approval, shown: &Shown) -> El {
    let look = shown.look;
    let well = col().radius(8.0).fill(look.code);
    if approval.files.is_empty() {
        let words = if approval.prompt.is_empty() {
            approval.title()
        } else {
            &approval.prompt
        };
        let words = text(words)
            .role("note")
            .label(approval.detail_label())
            .wrap_anywhere()
            .selectable(true);
        let words = match approval.what.as_str() {
            "command" => words.font(TINY_MEDIUM.mono().lh(18.0)).color(look.text),
            _ => words.font(SMALL).color(look.muted),
        };
        return well.px(12.0).py(10.0).child(words);
    }
    let detail = (!approval.prompt.is_empty()).then(|| {
        row().px(10.0).pt(8.0).child(
            text(approval.prompt.as_str())
                .font(SMALL)
                .color(look.muted)
                .wrap_anywhere()
                .selectable(true),
        )
    });
    let files = col()
        .key("files")
        .role("list")
        .label("Files to change")
        .max_h(160.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(10.0)
        .py(8.0)
        .gap(4.0)
        .children(approval.files.iter().map(|one| file(look, one)));
    let diffs = shown.aside.card.diff.then(|| diffs(approval, shown));
    well.children(detail).child(files).children(diffs)
}

fn file(look: &Look, file: &File) -> El {
    let (sign, ink): (&'static Icon, Color) = match file.operation.to_lowercase().as_str() {
        "add" | "create" | "added" => (&icons::FILE, look.done),
        "delete" | "remove" | "deleted" => (&icons::FILE, look.failed),
        _ => (&icons::PENCIL, look.working),
    };
    let counts = (file.added.is_some() || file.removed.is_some()).then(|| {
        row()
            .gap(6.0)
            .child(
                text(format!("+{}", file.added.unwrap_or_default()))
                    .font(TINY)
                    .color(look.done),
            )
            .child(
                text(format!("−{}", file.removed.unwrap_or_default()))
                    .font(TINY)
                    .color(look.failed),
            )
    });
    row()
        .role("listitem")
        .gap(8.0)
        .items_center()
        .child(icon(sign, 13.0).color(ink))
        .child(
            text(file.path.as_str())
                .font(SMALL)
                .color(look.text)
                .truncate()
                .grow(1.0)
                .help(file.path.clone()),
        )
        .children(counts)
}

/// The changes, file by file, as far as the server has sent them.
fn diffs(approval: &Approval, shown: &Shown) -> El {
    let look = shown.look;
    let mut seen: Vec<&str> = Vec::new();
    let parts = approval
        .files
        .iter()
        .enumerate()
        .filter_map(|(index, file)| {
            if seen.contains(&file.item.as_str()) {
                return None;
            }
            seen.push(&file.item);
            let detail = shown.aside.details.get(index).and_then(Option::as_deref);
            let body = match detail {
                Some(Detail { output, .. }) if !output.text.is_empty() => diff(look, &output.text),
                detail => {
                    let words = match detail.map(|detail| &detail.fetch) {
                        None | Some(Fetch::Loading) => "Loading diff…",
                        Some(Fetch::Failed(_)) => "Could not load diff.",
                        Some(Fetch::Ready | Fetch::Gone) => "Diff is unavailable.",
                    };
                    text(words).font(TINY).color(look.muted)
                }
            };
            Some(
                col()
                    .gap(4.0)
                    .child(text(file.path.as_str()).font(TINY).color(look.muted))
                    .child(body),
            )
        });
    col()
        .key("diff")
        .role("group")
        .label("Proposed diff")
        .max_h(240.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .padding(10.0)
        .gap(8.0)
        .children(parts)
}

/// Added lines green, removed ones red.
pub fn diff(look: &Look, words: &str) -> El {
    let mut spans = Vec::new();
    let mut at = 0;
    for line in words.split_inclusive('\n') {
        let range: Range<usize> = at..at + line.len();
        at = range.end;
        let ink = if line.starts_with('+') && !line.starts_with("+++") {
            look.done
        } else if line.starts_with('-') && !line.starts_with("---") {
            look.failed
        } else if line.starts_with("@@") {
            look.working
        } else {
            continue;
        };
        spans.push(Span::new(range.start, range.end).color(ink));
    }
    text(words)
        .spans(spans)
        .font(TINY.mono().lh(18.0))
        .color(look.muted)
        .wrap_anywhere()
        .selectable(true)
}

/// The words of a button, cut off where the card has no room for them.
fn cut(words: String) -> impl FnOnce(TextStyle, Color) -> El + 'static {
    move |font, ink| {
        let words = text(words).font(font).color(ink);
        words.truncate().shrink().min_w(0.0)
    }
}

fn actions(approval: &Approval, shown: &Shown) -> El {
    let look = shown.look;
    let card = &shown.aside.card;
    let live = approval.waiting.reply != Reply::Lost;
    let off = card.responding || !live;
    let buttons = approval.buttons();
    let request = &approval.request;
    // The web sets the card's buttons a point larger than the kit does.
    let mut kit = look.kit.clone();
    kit.ty.ui_medium = TITLE;
    let answers = |one: &Choose, variant: ButtonVariant| {
        let (request, decision) = (request.clone(), one.decision);
        let button = Button::new(one.label.as_str())
            .label_with(cut(one.label.clone()))
            .variant(variant)
            .control_size(ControlSize::Large)
            .disabled(off)
            .on_press(move |app: &mut App| decide(app, &request, decision));
        match &one.warning {
            Some(warning) => button
                .help(warning.clone())
                .leading(icon(&icons::WARNING, 13.0).color(look.waiting)),
            None => button,
        }
    };
    let changes = |request: &str, change: fn(&mut crate::app::Card)| {
        let request = request.to_owned();
        move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.card(&request, change);
            }
        }
    };

    let review = (live && !approval.files.is_empty()).then(|| {
        let request = request.clone();
        let words = if card.diff {
            "Hide diff"
        } else {
            "Review diff"
        };
        Button::new(words)
            .control_size(ControlSize::Large)
            .pressed(card.diff)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.review(&request);
                }
            })
            .build(&kit)
            .key("review")
    });
    let more = (card.more && !buttons.more.is_empty()).then(|| {
        let options = buttons.more.iter().map(|one| {
            let button = answers(one, ButtonVariant::Ghost).build(&kit);
            let button = button.key(format!("option:{}", one.decision.wire()));
            button.shrink().min_w(0.0)
        });
        row()
            .role("group")
            .label("More approval options")
            .flex_wrap()
            .justify_end()
            .gap(8.0)
            .children(options)
    });

    let session = buttons.session.as_ref().map(|one| {
        Button::new(one.label.as_str())
            .label_with(cut(one.label.clone()))
            .control_size(ControlSize::Large)
            .pressed(card.always)
            .disabled(off)
            .leading(icon(&icons::GUARDED, 13.0).color(look.muted))
            .on_press(changes(request, |card| card.always = !card.always))
            .build(&kit)
            .key("session")
            .shrink()
            .min_w(0.0)
    });
    let others = (!buttons.more.is_empty()).then(|| {
        Button::new("More")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Large)
            .expanded(card.more)
            .disabled(off)
            .on_press(changes(request, |card| card.more = !card.more))
            .build(&kit)
            .key("more")
    });
    let decline = buttons.decline.as_ref().map(|one| {
        let button = answers(one, ButtonVariant::Neutral).build(&kit);
        button.key("decline").shrink().min_w(0.0)
    });
    let primary = buttons.primary.as_ref().map(|one| {
        // The switch turns it into an accept for the session.
        let mut one = one.clone();
        if card.always
            && let Some(session) = &buttons.session
        {
            one.decision = session.decision;
            one.warning.clone_from(&session.warning);
        }
        let button = answers(&one, ButtonVariant::Contrast);
        button.build(&kit).key("approve").shrink().min_w(0.0)
    });

    col().key("decide").gap(8.0).children(more).child(
        row()
            .key("answers")
            .flex_wrap()
            // In a narrow pane what does not fit goes on at the right.
            .justify_end()
            .items_center()
            .gap(8.0)
            .children(review)
            .child(el().grow(1.0))
            .children(session)
            // These stay together, as the web app's do, and go on one by one only where the card
            // is too narrow for the three.
            .child(
                row()
                    .key("answer")
                    .flex_wrap()
                    .justify_end()
                    .items_center()
                    .gap(8.0)
                    .shrink()
                    .min_w(0.0)
                    .children(others)
                    .children(decline)
                    .children(primary),
            ),
    )
}

fn decide(app: &mut App, request: &str, decision: Decision) {
    if let Some(main) = app.main_mut() {
        main.decide(request, decision);
    }
}

/// An approval that was answered, as one line among the work.
pub fn answered(approval: &Approval, completed: bool, look: &Look) -> El {
    let (verb, approved) = verdict(approval.waiting.decision, completed);
    let target = approval.prompt.split_whitespace().collect::<Vec<_>>();
    let target = if target.is_empty() {
        approval.app.clone()
    } else {
        target.join(" ")
    };
    let sign = if approved {
        &icons::CHECK
    } else {
        &icons::MINUS
    };
    row()
        .h(28.0)
        .gap(8.0)
        .items_center()
        .child(icon(sign, 16.0).color(look.muted))
        .child(text(verb).font(SMALL_MEDIUM).color(look.muted))
        .child(
            text(target)
                .font(SMALL)
                .color(look.muted)
                .truncate()
                .grow(1.0),
        )
}
