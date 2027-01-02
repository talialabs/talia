//! An approval that waits, in the pill over the message field or on a card, and the line of one that
//! was answered (refurnish's `TimelinePendingApprovalRow.tsx` and
//! `ComposerPendingApprovalActions.tsx`).

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use rune::{
    Color, El, Icon, Key, KeyEvent, Mods, ScrollSpec, Span, TextSelection, Tx, col, el, icon, row,
    text,
};
use rune_kit::{Menu, MenuItem, Placement, ScrollBar, ScrollBarStyle};
use talia_native_client::approval_text::{self, Kept, Part, Text};
use talia_native_client::output::{Detail, Fetch};
use talia_native_client::requests::{Approval, Choose, Decision, File, Reply, verdict};
use talia_native_client::thread::Kind;
use talia_native_client::timeline::Row;
use talia_native_parts::button::{Button, IconButton, Size, Variant};
use talia_native_parts::values;

use crate::app::{App, Aside, Main};
use crate::late::{self, What};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE, WORK};
use crate::rows::{self, Shown};
use crate::{ask, diff_stat, icons, keys, pane_view, pill_view};

const WHY: &str = "Why am I being asked this?";
pub(crate) const LOST: &str = "Provider process is gone. Interrupt or restart the run to respond.";
pub(crate) const LOST_CHILD: &str =
    "Provider process is gone. Interrupt or restart the child thread to respond.";
/// The characters of a title, a label or a line that stands for more.
const LINE: usize = 300;

/// The room that "Approve" and "Decline" need.
const ANSWER_LEAST: f32 = 80.0;

/// What an approval is drawn with.
struct Drawn<'a> {
    look: &'a Look,
    main: &'a Main,
    aside: &'a Aside,
    /// In the pill over the message field, which has to have stood still, else on a card of the
    /// conversation.
    in_pill: bool,
    /// The side chat or subagent it is read in, beside something else.
    beside: Option<&'a str>,
}

impl Drawn<'_> {
    /// Its two answers take all of its width. Not on a card of a whole conversation, which is too
    /// wide for that.
    fn is_wide(&self) -> bool {
        self.in_pill || self.beside.is_some()
    }
}

/// The card in a conversation that has no pill: of a side chat, and of a subagent that takes no
/// messages.
pub fn card(approval: &Approval, shown: &Shown) -> El {
    let drawn = Drawn {
        look: shown.look,
        main: shown.links,
        aside: shown.aside,
        in_pill: false,
        beside: shown.beside,
    };
    let look = drawn.look;
    let title = row()
        .gap(8.0)
        .items_center()
        .child(icon(&icons::GUARDED, 16.0).color(look.waiting))
        .child(
            text(heading(approval, &drawn))
                .font(TITLE)
                .color(look.text)
                .truncate(),
        )
        .children(about(approval, look));
    let body = asked(approval, &drawn, Some(title));
    col().py(6.0).child(
        body.padding(12.0)
            .gap(10.0)
            .radius(14.0)
            .fill(look.card)
            .border(1.0, look.line),
    )
}

/// The approval in the pill, whose line under it says what it is.
pub(crate) fn in_pill(look: &Look, main: &Main) -> Option<El> {
    let (at, item) = main.pill_approval()?;
    let Kind::Approval(approval) = &item.kind else {
        return None;
    };
    let aside = main.aside(&Row::Item(Arc::clone(item)));
    let drawn = Drawn {
        look,
        main,
        aside: &aside,
        in_pill: true,
        beside: None,
    };
    let whose = ask::whose(look, main, &at);
    let head = (approval.why().is_some() || !approval.app.is_empty()).then(|| {
        row()
            .gap(8.0)
            .items_center()
            .children(about(approval, look))
            .child(el().grow(1.0))
            .children(approval.why().map(|why| {
                ask::reached(row().key("approval-why"))
                    .role("note")
                    .label(WHY)
                    .help(why)
                    .radius(6.0)
                    .px(4.0)
                    .hover_fill(look.hover)
                    .child(text(WHY).font(TINY).color(look.muted))
            }))
    });
    let head = col().gap(4.0).children(whose).children(head);
    Some(
        asked(approval, &drawn, Some(head))
            .px(10.0)
            .pt(8.0)
            .pb(8.0)
            .gap(8.0),
    )
}

/// What a conversation with a pill has of an approval that waits: a line that opens it there.
pub(crate) fn waits(approval: &Approval, shown: &Shown) -> El {
    let look = shown.look;
    let words = match approval.prompt.is_empty() {
        true => approval.title().to_owned(),
        false => approval_text::line(&approval.prompt, LINE),
    };
    let title = match &shown.aside.child {
        Some(child) => format!(
            "{} waits for your approval",
            approval_text::line(&child.title, LINE)
        ),
        None => "Waits for your approval".to_owned(),
    };
    let request = approval.request.clone();
    let said = |words: &str, ink| text(words.to_owned()).font(WORK).color(ink);
    let line = rows::work_line(&icons::GUARDED, look.waiting)
        .key("approval-waits")
        .role("button")
        .focusable(true)
        .label(format!("{title}: {words}"))
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.show_ask(&request);
                ask::to_pill(main, tx);
            }
        })
        .child(said(&title, look.text).max_w(320.0).truncate())
        .child(said(&words, look.muted).min_w(0.0).truncate());
    rows::apart(line, false)
}

fn heading(approval: &Approval, drawn: &Drawn) -> String {
    match &drawn.aside.child {
        Some(child) => format!("Approval from {}", approval_text::line(&child.title, LINE)),
        None => approval.title().to_owned(),
    }
}

/// The app that asks.
fn about(approval: &Approval, look: &Look) -> Option<El> {
    (!approval.app.is_empty()).then(|| {
        text(approval_text::line(&approval.app, LINE))
            .font(SMALL)
            .color(look.muted)
            .truncate()
    })
}

/// All of it, from `head` to its buttons.
fn asked(approval: &Approval, drawn: &Drawn, head: Option<El>) -> El {
    let look = drawn.look;
    // What the card's words stand for, so that copying them gives the characters themselves.
    let mut copies: Vec<Copy> = Vec::new();
    let well = well(approval, drawn, &mut copies);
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
        let words = match drawn.aside.child {
            Some(_) => LOST_CHILD,
            None => LOST,
        };
        text(words).font(SMALL).color(look.waiting).wrap()
    });
    let error = drawn.aside.card.error.as_ref().map(|error| {
        col()
            .role("alert")
            .child(text(error.as_str()).font(SMALL).color(look.failed).wrap())
    });
    let request = approval.request.clone();
    let gone = approval.request.clone();
    let name = format!("approval:{}", approval.request);
    let beside = drawn.beside.map(|thread| (thread.to_owned(), name.clone()));
    keys::hands_on_nothing(col(), name)
        .key("approval")
        // A card built beside what is seen, or scrolled out of sight, takes no bare key.
        .on_visible(move |app: &mut App, on: bool, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.approval_seen(&request, on.then(|| tx.clock()));
            }
        })
        .on_unmount(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.approval_seen(&gone, None);
            }
            if let Some((thread, name)) = &beside {
                ask::gone_beside(app, thread, name, tx);
            }
        })
        .role("group")
        .label(heading(approval, drawn))
        .selection_copy(move |selection| Some(copied(&copies, selection)))
        .children(head)
        .child(well)
        .children(reason)
        .children(lost)
        .child(actions(approval, drawn))
        .children(error)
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
fn well(approval: &Approval, drawn: &Drawn, copies: &mut Vec<Copy>) -> El {
    let look = drawn.look;
    // Keyed all the way down to the boxes: files that come later must not move them.
    let well = col()
        .key("approval-well")
        .radius(values::CONTROL)
        .fill(look.code);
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
    let diffs = { drawn.aside.card.diff }.then(|| diffs(approval, drawn, copies));
    well.children(detail).child(files).children(diffs)
}

fn file(look: &Look, file: &File) -> El {
    let (sign, ink): (&'static Icon, Color) = match file.operation.to_lowercase().as_str() {
        "add" | "create" | "added" => (&icons::FILE, look.done),
        "delete" | "remove" | "deleted" => (&icons::FILE, look.failed),
        _ => (&icons::PENCIL, look.working),
    };
    let counts = (file.added.is_some() || file.removed.is_some()).then(|| {
        let [added, removed] =
            [file.added, file.removed].map(|lines| lines.unwrap_or_default().unsigned_abs());
        diff_stat::lines(look, added, removed)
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
fn diffs(approval: &Approval, drawn: &Drawn, copies: &mut Vec<Copy>) -> El {
    let look = drawn.look;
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
            let detail = drawn.aside.details.get(index).and_then(Option::as_deref);
            let body = match detail {
                Some(detail) if !detail.diff().is_empty() => {
                    file_diff(look, index, detail.diff(), copies)
                }
                detail => missing(approval, drawn, file, detail).unwrap_or_else(|| {
                    let words = match detail.map(|detail| &detail.fetch) {
                        Some(Fetch::Ready | Fetch::Gone) => "Diff is unavailable.",
                        _ => "Loading diff…",
                    };
                    text(words).font(TINY).color(look.muted)
                }),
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

/// Why this diff did not come, with "Retry".
fn missing(approval: &Approval, drawn: &Drawn, file: &File, detail: Option<&Detail>) -> Option<El> {
    let child = drawn.aside.child.as_ref().map(|child| child.thread.clone());
    let beside = drawn.beside.map(str::to_owned);
    let (of, near, step) = (child.clone(), beside.clone(), file.item.clone());
    let press = move |main: &mut Main| match &of {
        Some(thread) => main.retry_child_step(thread, &step),
        None => main.retry_detail(near.as_deref(), &step),
    };
    let step = file.item.clone();
    // What opened the diff stays. Another card can have one too.
    let opener = review_of(drawn.main, &approval.request);
    let goes = move |main: &Main, tx: &mut Tx| {
        let stays = match &child {
            Some(thread) => main.offers_child_retry(thread, &step),
            None => main.offers_retry(beside.as_deref(), &step),
        };
        if !stays && !main.beside.behind {
            tx.focus_in(opener.as_str(), "review", true);
        }
    };
    let away = drawn.aside.away;
    let what = What::Diff(&path(&file.path));
    late::said_with(drawn.look, what, detail, away, press, goes)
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

/// Whether a button's words may be cut off: as many as the longest of those the buttons say of
/// their own, or more.
fn long(label: &str) -> bool {
    label.chars().count() >= "Always allow in this project".len()
}

/// The two answers, and the menu of the others.
fn actions(approval: &Approval, drawn: &Drawn) -> El {
    let (look, main) = (drawn.look, drawn.main);
    let card = &drawn.aside.card;
    let lost = approval.waiting.reply == Reply::Lost;
    // Without a connection they keep their place, and the keyboard.
    let away = { main.no_answer_now() }.filter(|_| !lost && !drawn.aside.decided);
    let off = drawn.aside.decided || lost || away.is_some();
    // Beside a thread what was pressed keeps the keyboard until the card goes: one sees where it is.
    let stays = drawn.aside.decided && drawn.beside.is_some() || away.is_some();
    let disabled = lost || drawn.aside.decided && drawn.beside.is_none();
    let wide = drawn.is_wide();
    let buttons = approval.buttons();
    let request = &approval.request;
    let answer = |one: &Choose, key: &'static str, variant: Variant| {
        let (request, decision) = (request.clone(), one.decision);
        let label = approval_text::line(&one.label, LINE);
        let warning = one.warning.as_deref().map(approval_text::named);
        let help = match (&warning, long(&label)) {
            (Some(warning), true) => Some(format!("{label}\n{warning}")),
            (Some(warning), false) => Some(warning.clone()),
            (None, true) => Some(label.clone()),
            (None, false) => None,
        };
        let act = keys_or_pointer(move |app, by_key| decide(app, &request, decision, by_key));
        let button = Button::new(label.as_str())
            .variant(variant)
            .size(Size::Default)
            .disabled(disabled)
            .unavailable(stays);
        // On the filled one the amber could hardly be seen: there the sign is as its words.
        let button = match (&warning, variant) {
            (Some(_), Variant::Default) => button.icon(&icons::WARNING).icon_size(13.0),
            (Some(_), _) => button
                .icon(&icons::WARNING)
                .icon_size(13.0)
                .icon_color(look.waiting),
            (None, _) => button,
        };
        let button = match away.map(str::to_owned).or(help) {
            Some(help) => button.help(help),
            None => button,
        };
        let button = button.build(look.paint()).key(key);
        // Those are equally wide, and where a pane beside has no room for both words one stands over
        // the other.
        let least = if drawn.in_pill { 0.0 } else { ANSWER_LEAST };
        let button = match wide {
            true => button.grow(1.0).flex_basis(least),
            false => button.shrink(),
        };
        let button = match (wide, off, drawn.in_pill) {
            (false, ..) if away.is_some() => button,
            (false, ..) => button.on_press(act).press_on_return(),
            (true, true, _) if away.is_some() => ask::reached(button),
            (true, true, _) => button,
            (true, false, true) => ask::reached(button).on_press(pill_view::once_still(act)),
            (true, false, false) => ask::reached(button).on_press(act),
        };
        let button = button.min_w(0.0);
        keys::comes(
            button,
            format!("{request}:{key}", request = approval.request),
        )
    };
    let review = (approval.waiting.reply != Reply::Lost && !approval.files.is_empty()).then(|| {
        let request = request.clone();
        let words = if card.diff {
            "Hide diff"
        } else {
            "Review diff"
        };
        Button::new(words)
            .variant(if wide {
                Variant::Ghost
            } else {
                Variant::Secondary
            })
            .size(if wide { Size::Compact } else { Size::Default })
            // There its words alone say that the diff is open.
            .on(wide && card.diff)
            .build(look.paint())
            .checked(card.diff)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.review(&request);
                }
            })
            .key("review")
            .press_on_return()
    });
    // Names this card's menu alone: another approval can wait above it.
    let trigger = others_of(main, request);
    let others = (!buttons.more.is_empty()).then(|| {
        let words = "More approval options";
        let button = IconButton::new(&icons::DOTS, words)
            .variant(Variant::GhostMuted)
            .help(away.unwrap_or(words))
            .disabled(disabled)
            .unavailable(stays)
            .build(look.paint())
            .key("more")
            .shrink_by(0.0);
        // The same element whether it can be pressed or not, or it would lose the keyboard.
        let button = if off && away.is_none() {
            button
        } else {
            ask::reached(button)
        };
        let menu = Menu::new(trigger.clone()).trigger(button).open(card.more);
        if off {
            return menu.build_trigger(&look.kit);
        }
        let request = request.clone();
        menu.on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.card(&request, |card| card.more = !card.more);
            }
        })
        .build_trigger(&look.kit)
    });
    let decline =
        { buttons.decline.as_ref() }.map(|one| answer(one, "decline", Variant::Secondary));
    let primary = { buttons.primary.as_ref() }.map(|one| answer(one, "approve", Variant::Default));

    // Left and Right go from one of these to the next, and round (`onActionsKeyDown` of the web
    // app); switched off, none of them takes the keyboard.
    let mut stops = Vec::new();
    if !off {
        let mut there = [
            ("decline", decline.is_some()),
            ("approve", primary.is_some()),
            ("more", others.is_some()),
        ];
        if !wide {
            there.rotate_right(1);
        }
        stops.extend(there.iter().filter(|one| one.1).map(|one| one.0));
    }
    let review = review.map(|review| row().key(review_of(main, request)).child(review));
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
    let answers = row()
        .key(around)
        .on_key(arrows)
        .flex_wrap()
        .items_center()
        .gap(if wide { 6.0 } else { 8.0 });
    if wide {
        let review = review.map(|review| review.justify_end());
        let answers = match drawn.in_pill {
            true => answers.children(decline).children(primary).children(others),
            // One over the other in a very narrow pane, and the menu keeps its place.
            false => answers
                .items_end()
                .child(
                    row()
                        .key("answer")
                        .flex_wrap()
                        .gap(6.0)
                        .grow(1.0)
                        .flex_basis(0.0)
                        .min_w(0.0)
                        .children(decline)
                        .children(primary),
                )
                .children(others),
        };
        return col().key("decide").gap(6.0).children(review).child(answers);
    }
    col().key("decide").child(
        answers
            // In a narrow pane what does not fit goes on at the right.
            .justify_end()
            .children(review)
            .child(el().grow(1.0))
            // These stay together, and go on one by one only where the card is too narrow.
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

/// The key of what holds the button that opens an approval's diff.
fn review_of(main: &Main, request: &str) -> String {
    pane_view::way_back(main, &format!("review:{request}"))
}

/// The key of the menu of an approval's other answers.
fn others_of(main: &Main, request: &str) -> String {
    pane_view::way_back(main, &format!("more:{request}"))
}

/// The open menus of the other answers, over the window: the buttons stay where they are.
pub(crate) fn menus(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let look = app.look(dark);
    let close = |request: &str| {
        let request = request.to_owned();
        move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.card(&request, |card| card.more = false);
            }
        }
    };
    for approval in main.approvals_with_menu() {
        let request = &approval.request;
        let mut menu = Menu::new(others_of(main, request))
            .label("More approval options")
            .placement(Placement::TopEnd)
            .open(true)
            .on_close(close(request));
        for one in approval.buttons().more {
            let mut item = MenuItem::new(approval_text::line(&one.label, LINE))
                .key(format!("option:{}", one.decision.wire()))
                .wrap(true);
            if let Some(away) = main.no_answer_now() {
                item = item.aria_disabled(true).help(away).a11y_description(away);
            }
            if let Some(warning) = &one.warning {
                item = item
                    .icon(&icons::WARNING)
                    .description(approval_text::named(warning));
            }
            let (request, decision, close) = (request.clone(), one.decision, close(request));
            let act = in_menu(move |app, by_key| {
                close(app);
                decide(app, &request, decision, by_key);
            });
            menu = menu.item(item.on_select_tx(act));
        }
        menu.build_overlay(&look.kit, layer);
    }
}

/// When a key pressed and how far apart the presses of a double click are.
fn by_key(tx: &Tx) -> Option<(f64, f64)> {
    tx.by_keys()
        .then(|| (tx.clock(), tx.double_click_interval()))
}

/// A press that answers. Asked now whether it was a key: what answers may run after the press is
/// over.
fn keys_or_pointer(
    act: impl Fn(&mut App, Option<(f64, f64)>) + Clone + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app, tx| {
        let (act, by_key) = (act.clone(), by_key(tx));
        keys::answers(move |app| act(app, by_key))(app, tx);
    }
}

/// The same in the menu, which is itself what a key's press may not be under.
fn in_menu(
    act: impl Fn(&mut App, Option<(f64, f64)>) + Clone + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    let pointer = keys_or_pointer(act.clone());
    move |app, tx| match by_key(tx) {
        Some(key) => act(app, Some(key)),
        None => pointer(app, tx),
    }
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
        .h(24.0)
        .gap(8.0)
        .items_center()
        .child(icon(sign, 16.0).color(look.muted))
        .child(text(verb).font(SMALL_MEDIUM).color(look.muted))
        .child(
            text(target)
                .font(SMALL)
                .color(look.muted)
                .min_w(0.0)
                .truncate(),
        )
}
