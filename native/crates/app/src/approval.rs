//! The card of an approval that waits, and the line of one that was answered (the web app's
//! `TimelinePendingApprovalRow.tsx` and `ComposerPendingApprovalActions.tsx`).

use std::ops::Range;
use std::rc::Rc;

use rune::tok::TextStyle;
use rune::{
    Color, El, Icon, Key, KeyEvent, Mods, ScrollSpec, Span, TextSelection, Tx, col, el, icon, row,
    text,
};
use rune_kit::{Button, ButtonVariant, ControlSize, ScrollBar, ScrollBarStyle};
use talia_native_client::approval_text::{self, Kept, Part, Text};
use talia_native_client::output::Fetch;
use talia_native_client::requests::{Approval, Choose, Decision, File, Reply, verdict};

use crate::app::App;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::rows::Shown;
use crate::{icons, keys, pane_view};

pub(crate) const LOST: &str = "Provider process is gone. Interrupt or restart the run to respond.";
pub(crate) const LOST_CHILD: &str =
    "Provider process is gone. Interrupt or restart the child thread to respond.";
/// The characters of a title, a label or a line that stands for more.
const LINE: usize = 300;

pub fn card(approval: &Approval, shown: &Shown) -> El {
    let look = shown.look;
    let child = shown.aside.child.as_ref();
    let (heading, label) = match child {
        Some(child) => {
            let title = approval_text::line(&child.title, LINE);
            (
                format!("Approval needed from {title}"),
                format!("Approval from {title}"),
            )
        }
        None => (approval.title().to_owned(), approval.title().to_owned()),
    };
    let open = child.map(|child| {
        let thread = child.thread.clone();
        Button::new("Open subagent")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_subagent(&thread);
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
            text(approval_text::line(&approval.app, LINE))
                .font(SMALL)
                .color(look.muted)
                .truncate()
        }))
        .children(open.map(|open| row().grow(1.0).justify_end().child(open)));
    // What the card's words stand for, so that copying them gives the characters themselves.
    let mut copies: Vec<Copy> = Vec::new();
    let well = well(approval, shown, &mut copies);
    let reason = (!approval.reason.is_empty()).then(|| {
        let style = |words: El| words.font(SMALL).color(look.muted);
        boxes(
            look,
            "approval-reason",
            &approval.reason,
            None,
            style,
            &mut copies,
        )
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
    let request = approval.request.clone();
    let gone = approval.request.clone();
    let card = col();
    let card = keys::hands_on_nothing(card, format!("approval:{}", approval.request));
    col().py(6.0).child(
        card.key("approval")
            // A card built beside what is seen, or scrolled out of sight, takes no bare key.
            .on_visible(move |app: &mut App, on: bool, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.approval_seen(&request, on.then(|| tx.clock()));
                }
            })
            .on_unmount(move |app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.approval_seen(&gone, None);
                }
            })
            .role("group")
            .label(label)
            .selection_copy(move |selection| Some(copied(&copies, selection)))
            .padding(12.0)
            .gap(10.0)
            .radius(14.0)
            .fill(look.card)
            .border(1.0, look.line)
            .child(title)
            .child(well)
            .children(reason)
            .children(lost)
            .child(actions(approval, shown))
            .children(error),
    )
}

/// A text of the card as it is drawn, and what it was made of.
struct Copy {
    key: String,
    kept: Rc<Kept>,
    /// Whether it is the end of a cut text that is drawn.
    end: bool,
}

impl Copy {
    fn parts(&self) -> &[Part] {
        let Text { parts, tail, .. } = &self.kept.text;
        if self.end { tail } else { parts }
    }
}

/// The characters themselves of what is selected, not their names.
fn copied(copies: &[Copy], selection: &TextSelection) -> String {
    let selected = selection.texts().iter().filter(|one| one.is_selected());
    let words = selected.map(|one| {
        let copy = { copies.iter() }.find(|copy| one.key() == Some(copy.key.as_str()));
        match copy {
            Some(copy) => {
                approval_text::source(&copy.kept.words, copy.parts(), one.range()).to_owned()
            }
            None => one.text().to_owned(),
        }
    });
    words.collect::<Vec<_>>().join("\n")
}

/// A text that a person approves, all of it: what a screen would not draw by its name, and
/// copied as the characters themselves.
pub(crate) fn exact(look: &Look, words: &str) -> El {
    let parts = approval_text::whole(words);
    let drawn = marked(look, &parts);
    let words = words.to_owned();
    drawn.selection_copy(move |selection| {
        let one = selection.texts().iter().find(|one| one.is_selected())?;
        Some(approval_text::source(&words, &parts, one.range()).to_owned())
    })
}

/// Words with what a screen would not draw by its name, the names marked.
fn marked(look: &Look, parts: &[Part]) -> El {
    let mut words = String::new();
    let mut spans = Vec::new();
    for part in parts {
        let start = words.len();
        words.push_str(&part.text);
        if part.named {
            let span = Span::new(start, words.len()).color(look.waiting);
            spans.push(span.bg(look.waiting.alpha(0.16), 1.0));
        }
    }
    text(words).spans(spans).wrap_anywhere().selectable(true)
}

/// Whether words run past the edge of their box, at the narrowest window and erring on the
/// small side.
fn runs_past(parts: &[Part]) -> bool {
    let words = parts
        .iter()
        .flat_map(|part| part.text.split_inclusive('\n'));
    let mut rows = 0;
    words.into_iter().any(|line| {
        rows += line.chars().map(cells).sum::<usize>().div_ceil(60).max(1);
        rows > 7
    })
}

/// The room a character takes: two for those of East Asian writing and for emoji.
fn cells(one: char) -> usize {
    match one {
        '\u{1100}'..='\u{115F}'
        | '\u{2E80}'..='\u{A4CF}'
        | '\u{AC00}'..='\u{D7A3}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FE30}'..='\u{FE4F}'
        | '\u{FF00}'..='\u{FF60}'
        | '\u{FFE0}'..='\u{FFE6}'
        | '\u{1F300}'..='\u{1FAFF}'
        | '\u{20000}'..='\u{3FFFD}' => 2,
        _ => 1,
    }
}

/// A box that scrolls, with its scroll bar always there to say that there is more.
fn scrolled(look: &Look, key: &str, from_end: bool, name: &'static str, words: El) -> El {
    col()
        .key(format!("{key}-box"))
        // It takes the keyboard to be scrolled with it, so it has to have a name.
        .role("group")
        .label(name)
        .max_h(160.0)
        // The end of a cut text is what its box is for.
        .scroll(ScrollSpec {
            stick_bottom: from_end,
        })
        .focusable(true)
        .child(words)
        .scroll_bar_styled(
            ScrollBarStyle::native(look.muted, look.text)
                .inside()
                .always_visible(),
        )
}

/// A text that a person approves: all of it, or of a very long one its beginning and its end
/// (the web app's `ApprovalText`).
fn boxes(
    look: &Look,
    key: &str,
    words: &str,
    label: Option<&'static str>,
    style: impl Fn(El) -> El,
    copies: &mut Vec<Copy>,
) -> El {
    let kept = approval_text::kept(words);
    let Text {
        parts,
        tail,
        hidden,
        ..
    } = &kept.text;
    let hidden = *hidden;
    let mut past = runs_past(parts);
    let mut one = |key: String, parts: &[Part], end: bool| {
        let drawn = style(marked(look, parts)).key(key.clone());
        let drawn = match label {
            Some(label) if !end => drawn.role("note").label(label),
            _ => drawn,
        };
        let name = match label {
            _ if end => "The end of what is asked",
            Some(label) => label,
            None => "What is asked",
        };
        let boxed = scrolled(look, &key, end, name, drawn);
        copies.push(Copy {
            key,
            kept: Rc::clone(&kept),
            end,
        });
        boxed
    };
    let note = |words: String| row().child(text(words).font(TINY).color(look.waiting).wrap());
    let head = one(key.to_owned(), parts, false);
    let column = col().key(format!("{key}-column")).gap(4.0).min_w(0.0);
    let column = column.child(head);
    if hidden == 0 {
        let more = past.then(|| note("Scroll to read all of it.".to_owned()));
        return column.children(more);
    }
    past |= runs_past(tail);
    let between = note(approval_text::hidden_words(hidden));
    let end = one(format!("{key}-end"), tail, true);
    let more = past.then(|| note("Scroll each part to read all of it.".to_owned()));
    column.child(between).child(end).children(more)
}

/// What is asked for: the command, the files, or the words of the request.
fn well(approval: &Approval, shown: &Shown, copies: &mut Vec<Copy>) -> El {
    let look = shown.look;
    // Keyed all the way down to the boxes: files that come later must not move them.
    let well = col().key("approval-well").radius(8.0).fill(look.code);
    let held = || col().key("approval-asked");
    if approval.files.is_empty() {
        let words = if approval.prompt.is_empty() {
            approval.title()
        } else {
            &approval.prompt
        };
        let command = approval.what == "command";
        let style = |words: El| match command {
            true => words.font(TINY_MEDIUM.mono().lh(18.0)).color(look.text),
            false => words.font(SMALL).color(look.muted),
        };
        let label = Some(approval.detail_label());
        let words = boxes(look, "approval-words", words, label, style, copies);
        return well.child(held().px(12.0).py(10.0).child(words));
    }
    let detail = (!approval.prompt.is_empty()).then(|| {
        let style = |words: El| words.font(SMALL).color(look.muted);
        let words = boxes(
            look,
            "approval-words",
            &approval.prompt,
            None,
            style,
            copies,
        );
        held().px(10.0).pt(8.0).child(words)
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
    let diffs = shown
        .aside
        .card
        .diff
        .then(|| diffs(approval, shown, copies));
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
            text(path(&file.path))
                .font(SMALL)
                .color(look.text)
                .truncate()
                .grow(1.0)
                .help(path(&file.path)),
        )
        .children(counts)
}

/// A file's name on one line, nothing of it unseen.
fn path(words: &str) -> String {
    approval_text::named(words)
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

/// The changes, file by file, as far as the server has sent them.
fn diffs(approval: &Approval, shown: &Shown, copies: &mut Vec<Copy>) -> El {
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
                Some(detail) if !detail.diff().is_empty() => {
                    file_diff(look, index, detail.diff(), copies)
                }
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
                    .child(text(path(&file.path)).font(TINY).color(look.muted))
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

/// One file's diff: all of it, or of a very long one its beginning and its end.
fn file_diff(look: &Look, index: usize, words: &str, copies: &mut Vec<Copy>) -> El {
    let kept = approval_text::kept(words);
    let mut one = |key: String, parts: &[Part], end: bool| {
        let drawn: String = parts.iter().map(|part| part.text.as_str()).collect();
        copies.push(Copy {
            key: key.clone(),
            kept: Rc::clone(&kept),
            end,
        });
        diff(look, &drawn).key(key)
    };
    let Text {
        parts,
        tail,
        hidden,
        ..
    } = &kept.text;
    let head = one(format!("approval-diff-{index}"), parts, false);
    if *hidden == 0 {
        return head;
    }
    let between = approval_text::hidden_words(*hidden);
    let end = one(format!("approval-diff-{index}-end"), tail, true);
    col()
        .gap(4.0)
        .child(head)
        .child(text(between).font(TINY).color(look.waiting).wrap())
        .child(end)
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

/// Whether a button's words may be cut off: more than the card's buttons say of their own.
fn long(label: &str) -> bool {
    label.chars().count() > "Always allow in this project".len()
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
        let label = approval_text::line(&one.label, LINE);
        let button = Button::new(label.as_str())
            .label_with(cut(label.clone()))
            .variant(variant)
            .control_size(ControlSize::Large)
            .disabled(off)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                // Asked now: what answers may run after this press is over.
                let by_key = tx
                    .by_keys()
                    .then(|| (tx.clock(), tx.double_click_interval()));
                let request = request.clone();
                keys::answers(move |app| decide(app, &request, decision, by_key))(app, tx);
            });
        match &one.warning {
            Some(warning) => {
                let warning = approval_text::named(warning);
                let said = match long(&label) {
                    true => format!("{label}\n{warning}"),
                    false => warning,
                };
                button
                    .help(said)
                    .leading(icon(&icons::WARNING, 13.0).color(look.waiting))
            }
            None if long(&label) => button.help(label.clone()),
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
            .press_on_return()
    });
    // Names this card's "More" alone: another approval can wait above it.
    let trigger = format!("more:{request}");
    let main = shown.links;
    let comes = |button: El, what: &str| keys::comes(button, format!("{request}:{what}"));
    let more = (card.more && !buttons.more.is_empty()).then(|| {
        let options = buttons.more.iter().map(|one| {
            let button = answers(one, ButtonVariant::Ghost).build(&kit);
            let button = button.key(format!("option:{}", one.decision.wire()));
            comes(button, one.decision.wire())
                .press_on_return()
                .shrink()
                .min_w(0.0)
        });
        let options = row()
            .role("group")
            .label("More approval options")
            .flex_wrap()
            .justify_end()
            .gap(8.0)
            .children(options);
        // The web app's is a menu, which Escape closes and nothing else. Once one is chosen, or
        // nobody hears an answer any more, that menu is gone and Escape stops the turn.
        if off {
            return options;
        }
        let fold = changes(request, |card| card.more = false);
        options
            .on_escape(move |app: &mut App, _: &mut Tx| fold(app))
            .escape_band(keys::MORE)
            .focus_return(pane_view::way_back(main, &trigger))
    });

    let session = buttons.session.as_ref().map(|one| {
        let label = approval_text::line(&one.label, LINE);
        // Approve allows more while it is on, so that is plain to see: the kit draws a neutral
        // button that is on like one that is off.
        let sign = match card.always {
            true => icon(&icons::CHECK, 13.0).color(look.text).key("always-on"),
            false => icon(&icons::GUARDED, 13.0).color(look.muted),
        };
        let button = Button::new(label.as_str())
            .label_with(cut(label.clone()))
            .control_size(ControlSize::Large)
            .pressed(card.always)
            .disabled(off)
            .leading(sign)
            .on_press(keys::answers(changes(request, |card| {
                card.always = !card.always;
            })));
        let button = match long(&label) {
            true => button.help(label.clone()),
            false => button,
        };
        let button = button.build(&kit).key("session").press_on_return();
        let button = comes(button, "session").shrink().min_w(0.0);
        match card.always {
            true => button.border(1.0, look.text),
            false => button,
        }
    });
    let others = (!buttons.more.is_empty()).then(|| {
        let button = Button::new("More")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Large)
            .expanded(card.more)
            .disabled(off)
            .on_press(changes(request, |card| card.more = !card.more))
            .build(&kit)
            .key("more")
            .press_on_return();
        row().key(pane_view::way_back(main, &trigger)).child(button)
    });
    let decline = buttons.decline.as_ref().map(|one| {
        let button = answers(one, ButtonVariant::Neutral).build(&kit);
        let button = button.key("decline").press_on_return();
        comes(button, "decline").shrink().min_w(0.0)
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
        let button = button.build(&kit).key("approve").press_on_return();
        comes(button, "approve").shrink().min_w(0.0)
    });

    // Left and Right go from one of these to the next, and round (`onActionsKeyDown` of the web
    // app); switched off, none of them takes the keyboard.
    let mut stops = Vec::new();
    if !off {
        let there = [
            ("session", session.is_some()),
            ("more", others.is_some()),
            ("decline", decline.is_some()),
            ("approve", primary.is_some()),
        ];
        stops.extend(there.iter().filter(|one| one.1).map(|one| one.0));
    }
    // Names this card alone: the same buttons can stand in another pane, or on a card above.
    let around = pane_view::way_back(main, &format!("answers:{request}"));
    let scope = around.clone();
    let arrows = move |_: &mut App, event: &KeyEvent, tx: &mut Tx| {
        let to = tx.focused().and_then(|here| beside(&stops, here, event));
        if let Some(to) = to {
            tx.focus_in(scope.as_str(), to, true);
        }
        to.is_some()
    };

    col().key("decide").gap(8.0).children(more).child(
        row()
            .key(around)
            .on_key(arrows)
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

/// The button that Left or Right goes to from the one with the keyboard.
fn beside(stops: &[&'static str], here: &str, event: &KeyEvent) -> Option<&'static str> {
    let by = match event.key {
        Key::Right => 1,
        Key::Left => stops.len().checked_sub(1)?,
        _ => return None,
    };
    let at = stops.iter().position(|one| *one == here)?;
    let to = stops.get((at + by) % stops.len()).copied();
    to.filter(|_| event.mods == Mods::NONE && stops.len() > 1)
}

/// `by_key` is when a key pressed the button and how far apart the presses of a double click are.
fn decide(app: &mut App, request: &str, decision: Decision, by_key: Option<(f64, f64)>) {
    if let Some(main) = app.main_mut() {
        main.answer_from_card(request, decision, by_key);
    }
}

/// An approval that was answered, as one line among the work.
pub fn answered(approval: &Approval, completed: bool, look: &Look) -> El {
    let (verb, approved) = verdict(approval.waiting.decision, completed);
    let target = approval_text::line(&approval.prompt, LINE);
    let target = if target.is_empty() {
        approval_text::line(&approval.app, LINE)
    } else {
        target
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
