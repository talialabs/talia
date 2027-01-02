//! One row of a thread. A row is built from its [`Row`] alone, so that `memo` can keep it: what else
//! it depends on belongs into the version in `thread.rs`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use std::collections::HashMap;
use talia_native_parts::button::{IconButton, Square, Variant};
use talia_native_parts::values;

use crate::app::html;
use crate::callouts;
use crate::html_view;
use crate::pressed_words;
use rune::{Anim, Color, El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{Markdown, MarkdownStyle};
use talia_native_client::approval_text;
use talia_native_client::attached;
use talia_native_client::background::Wake;
use talia_native_client::events::{self, Failure};
use talia_native_client::link_request;
use talia_native_client::output::{Detail, Fetch};
use talia_native_client::question_words;
use talia_native_client::quotes;
use talia_native_client::requests::Asked;
use talia_native_client::store::Machine;
use talia_native_client::thread::{Ending, Item, Kind, Older, Status, ThreadView, Tool};
use talia_native_client::time::{Millis, clock, duration};
use talia_native_client::timeline::turn_fold::{History, by_user};
use talia_native_client::timeline::{Row, Warning};
use talia_native_client::tool_sentences::Icon as OwnSign;
use talia_native_client::work::{self, Action as Did, Sign};

use crate::app::code_blocks;
use crate::app::conversation::{ErrorPlace, Loaded};
use crate::app::handoff_request;
use crate::app::link;
use crate::app::links::Said;
use crate::app::notices::Notice;
use crate::app::secrets;
use crate::app::viewer;
use crate::app::{App, Aside, Main, PaneId};
use crate::failed;
use crate::late::{self, Late, Stand, What};
use crate::look::{Look, PARAGRAPH, SMALL, SMALL_MEDIUM, TINY, TITLE, WORK, WORK_MEDIUM};
use crate::media;
use crate::read_aloud_view;
use crate::turn_fold_view;
use crate::{
    answer, approval, ask, code_blocks_view, compaction, context_handoff_view, diff_stat,
    events_view, forks_view, handoff_card, icons, link_card, links_view, mcp_sign_in_card,
    navigate_view, plan, printed, quotes_view, readable_error_view, recording_view, reply_view,
    secret_card, subagent, tables, warnings_view,
};

/// What a row needs besides itself.
pub struct Shown<'a> {
    pub look: &'a Look,
    pub open: bool,
    pub now: Millis,
    pub aside: &'a Aside,
    /// The project's directory, from which paths are told.
    pub root: Option<&'a str>,
    /// The next row is another step, so this one adds no room under itself.
    pub tight: bool,
    /// The pill over the message field says what the turn does.
    pub pill: bool,
    /// Of sent messages, by attachment.
    pub pictures: &'a HashMap<String, Loaded>,
    /// Which code blocks do not wrap.
    pub code: &'a code_blocks::State,
    /// The pictures of shown pages, and whether the window is dark.
    pub html: &'a html::State,
    pub apps: &'a crate::app::mcp_frame::State,
    pub dark: bool,
    /// Where these rows stand, which is how wide a shown page is.
    pub place: html::Place,
    /// The pane the row is in, for what a card's field says itself.
    pub pane: PaneId,
    /// The forms of the secret cards.
    pub secrets: &'a secrets::Secrets,
    /// What the hand-off cards offer.
    pub handoffs: &'a handoff_request::Handoffs,
    /// What a hand-off card reads from outside its pane.
    pub around: &'a handoff_request::Around,
    pub link_cards: &'a link::Links,
    /// The servers the app knows, by which a move names where it came from.
    pub machines: &'a [Machine],
    /// What the links of answers are read against.
    pub links: &'a Main,
    /// The side chat or subagent whose rows these are; `None` for the thread's.
    pub beside: Option<&'a str>,
    /// What this row has to do with the thread's failed run.
    pub error: ErrorPlace,
}

/// Whether the last of `down_to`, the rows of a list from its first, stands before the first
/// message of a list that has earlier ones: the row that loads them, and the headings of a turn
/// whose start they hold. The list holds none of these still as a page comes before it, or the
/// reader would be left at the top and ask for every page in turn.
pub(crate) fn heads<'a>(mut down_to: impl Iterator<Item = &'a Row>) -> bool {
    let message = |row: &Row| {
        matches!(
            row,
            Row::Item(_) | Row::Answer(_) | Row::Member(_) | Row::Card { .. }
        )
    };
    matches!(down_to.next(), Some(Row::Older(_))) && down_to.all(|row| !message(row))
}

pub fn view(row: &Row, shown: &Shown) -> El {
    let look = shown.look;
    match row {
        Row::Older(older) => {
            let stand = older_stand(shown.links.thread(), shown.links.is_away());
            let words = ["Load earlier messages", "Loading earlier messages…"];
            earlier(look, What::Earlier, *older, &stand, words, |main| {
                main.load_older();
            })
        }
        Row::Viewed { pictures, .. } => media::strip(look, pictures, shown.links, shown.beside),
        // Wrapped as a group's member is, so that a step keeps its place when its group goes.
        Row::Item(item) if is_step(item) => {
            let row = match &item.kind {
                Kind::Tool(tool) => tool_row(item, tool, shown, true),
                _ => item_row(item, shown),
            };
            apart(row, shown.tight)
        }
        Row::Item(item) => item_row(item, shown),
        Row::Member(item) => col().pl(16.0).pb(4.0).child(item_row(item, shown)),
        Row::Group {
            key,
            words,
            sign,
            failed,
            at,
            ..
        } => {
            let line = Line {
                icon: sign_icon(*sign),
                words,
                failed: *failed,
            };
            let end = End {
                at: at.map(|at| clock(at, shown.now)),
                ..End::default()
            };
            let head = opens(ended(look, head(look, &line), &end), key, shown.open);
            let label = match failed {
                true => format!("{words}, tool call failed"),
                false => words.clone(),
            };
            let head = head.label(label).hover_group().hover_fill(look.hover);
            apart(line_under(None, head), shown.tight || shown.open)
        }
        Row::Live {
            key, item, thought, ..
        } => {
            // The pill over the message field says which step it is; here the steps open.
            if shown.pill && !work::failed(item) {
                let button = disclosure(look, key, "Activity", shown.open);
                return apart(rune::row().child(button), shown.tight);
            }
            let over = thought.as_ref().filter(|_| !shown.open);
            let over = over.and_then(|thought| match &thought.kind {
                Kind::Reasoning { text, .. } => Some((thought, work::thought_line(text))),
                _ => None,
            });
            // The thought is all there is to say: the line only says that it is one.
            let itself = over
                .as_ref()
                .is_some_and(|(thought, _)| Arc::ptr_eq(thought, item));
            let words = match itself {
                true => thought_word(item).to_owned(),
                false => {
                    let named = shown.aside.reads.clone();
                    named.unwrap_or_else(|| work::live_line(item, shown.root))
                }
            };
            let line = Line {
                icon: sign_icon(work::sign(item)),
                words: &words,
                failed: work::failed(item),
            };
            let head = step(look, &line, key, shown.open)
                .label(read_as(&words, None, line.failed))
                .hover_fill(look.hover);
            let over = over.map(|(_, over)| thought_over(look, over, key));
            apart(line_under(over, head), shown.tight)
        }
        Row::Answer(item) => answer(item, shown),
        Row::Meta { item, .. } => match &item.kind {
            Kind::Assistant { text, .. } => col().pt(2.0).pb(16.0).child(meta(
                item,
                text,
                item.ending != Some(Ending::Interrupted),
                shown,
            )),
            _ => col(),
        },
        Row::Card { item, .. } => events_view::created(look, item, true, shown.aside.events.opens),
        Row::Fold {
            key,
            label,
            open,
            diff,
            turn: None,
        } => fold(look, key, label, *open, *diff),
        Row::Fold {
            key,
            label,
            open,
            diff,
            turn: Some(turn),
        } => turn_fold_view::view(shown, key, label, *open, *diff, turn),
        Row::Thinking { on_subagents } => {
            let words = match on_subagents {
                true => "Waiting on subagents",
                false => "Thinking",
            };
            let line = Line {
                icon: sign_icon(Sign::Thought),
                words,
                failed: false,
            };
            apart(head(look, &line).role("status"), shown.tight)
        }
        Row::More { key, count, open } => subagent::more(look, key, *count, *open),
        Row::Working {
            preview,
            since,
            paused,
            compacting,
            warnings,
            history,
        } => {
            // Whole seconds: a tenth would ask for ten frames a second.
            let took = |from: Millis, to: Millis| {
                let seconds = (to - from).max(0) / 1_000;
                duration(seconds.max(1) * 1_000)
            };
            let words = match (since, paused) {
                (Some(since), Some(paused)) => format!("Paused at {}", took(*since, *paused)),
                (None, Some(_)) => "Paused".to_owned(),
                (Some(since), None) if *compacting => {
                    format!("Compacting for {}", took(*since, shown.now))
                }
                (Some(since), None) => format!("Working for {}", took(*since, shown.now)),
                (None, None) if *compacting => "Compacting\u{2026}".to_owned(),
                (None, None) => "Working".to_owned(),
            };
            // The pill says that it works, and for how long.
            let words = (!shown.pill).then_some(words);
            working(shown, words, preview.as_deref(), warnings, history.as_ref())
        }
    }
}

/// The line of several steps, with what stands over it. Its holder is always there: the line stays
/// the same control when a thought comes or goes, and when its turn ends.
fn line_under(over: Option<El>, head: El) -> El {
    col().children(over).child(head)
}

/// The latest thought of a turn over the line of its step under way.
fn thought_over(look: &Look, words: String, key: &str) -> El {
    let toggles = key.to_owned();
    let sign = icon(&icons::BRAIN, 16.0).color(look.muted);
    row()
        .key("thought")
        .gap(6.0)
        .items_start()
        .child(row().w(24.0).h(24.0).center().child(sign))
        .child(
            text(words)
                .font(WORK)
                .color(look.muted)
                .py(2.0)
                .grow(1.0)
                .min_w(0.0)
                .wrap()
                .max_lines(4),
        )
        .on_press(move |app: &mut App, tx: &mut Tx| toggle(app, tx, &toggles))
}

/// The line at the head of a running turn, with what the turn warns of at its end. Without words it
/// is there only for the rest it has.
fn working(
    shown: &Shown,
    words: Option<String>,
    preview: Option<&str>,
    warnings: &[Warning],
    history: Option<&History>,
) -> El {
    let folds = |one: &History| one.foldable || one.trouble.is_some() || one.diff.is_some();
    let bare = preview.is_none() && warnings.is_empty() && !history.is_some_and(folds);
    if words.is_none() && bare {
        return el();
    }
    let (look, open) = (shown.look, shown.open);
    let list = match open {
        true => warnings_view::list(look, shown.links, shown.beside, warnings),
        false => Vec::new(),
    };
    let mut head = row().h(24.0).px(4.0).gap(8.0).items_center();
    // The web app has this line, with the rule under it, only where there is no message field.
    let no_field = (shown.links.thread_row()).is_some_and(|row| row.runs_under.is_some());
    if no_field && shown.beside.is_none() {
        head = head
            .h(33.0)
            .pb(8.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line);
    }
    let line = col().pt(20.0).pb(6.0).role("status").child(
        head.children(turn_fold_view::working(look, words, history))
            .children(preview.map(|line| {
                text(line)
                    .key("answer-preview")
                    .font(SMALL)
                    .color(look.faint)
                    .truncate()
                    .min_w(0.0)
            }))
            .child(el().grow(1.0))
            .children(warnings_view::chip(
                look,
                shown.links,
                shown.beside,
                warnings,
                open,
            ))
            .children(history.and_then(|history| turn_fold_view::status(look, history))),
    );
    line.children(list)
}

/// Loads the page before what is there, or says why it did not come. Without a connection it is
/// asked for on the next one while this row is in sight.
pub(crate) fn earlier(
    look: &Look,
    what: What<'static>,
    older: Older,
    stand: &Stand,
    words: [&'static str; 2],
    load: impl Fn(&mut Main) + 'static,
) -> El {
    let told = late::told(what, stand);
    let button = match &told {
        Some(told) => told
            .retry
            .map(|asked| late::retry(look.paint(), what, asked, load)),
        None => {
            let [more, loading] = words;
            let words = match older {
                Older::Loading => loading,
                _ => more,
            };
            let button = pressed_words::act(words)
                .busy(older == Older::Loading)
                .build(look.paint())
                .press_on_return()
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        load(main);
                    }
                });
            Some(button)
        }
    };
    // With this key in this place the button that is pressed is the one that loads and the one that
    // failed: it keeps the keyboard.
    row()
        .min_h(44.0)
        .px(12.0)
        .gap(8.0)
        .center()
        .children(told.map(|told| {
            let said = late::words(look, &told).key("earlier-why");
            said.role("status")
        }))
        .children(button.map(|button| button.key("earlier")))
}

/// How it stands with the page before `thread`'s items.
pub(crate) fn older_stand(thread: Option<&ThreadView>, away: bool) -> Stand {
    Stand {
        why: thread.and_then(|thread| thread.older_why.as_deref().cloned()),
        asked: thread.is_some_and(|thread| thread.older == Older::Loading),
        away,
    }
}

/// Words that open and close what stands under them (`WorkDisclosure`).
fn disclosure(look: &Look, key: &str, label: &str, open: bool) -> El {
    let toggles = key.to_owned();
    let quiet = look.muted.alpha(0.85);
    row()
        .key("fold")
        .h(24.0)
        .px(4.0)
        .gap(4.0)
        .items_center()
        .radius(6.0)
        .hover_group()
        .hover_fill(look.text.alpha(0.05))
        .role("button")
        .label(label)
        .expanded(open)
        .focusable(true)
        .press_on_return()
        .keyboard_focus_only()
        .on_press(move |app: &mut App, tx: &mut Tx| toggle(app, tx, &toggles))
        .child(
            text(label)
                .font(WORK)
                .color(quiet)
                .group_color(look.text)
                .font_features([(*b"tnum", 1)]),
        )
        .child(chevron(look, open).color(quiet).group_color(look.text))
}

fn fold(look: &Look, key: &str, label: &str, open: bool, diff: Option<(u64, u64)>) -> El {
    let button = disclosure(look, key, label, open);
    col()
        .pt(16.0)
        .pb(4.0)
        .child(
            row()
                .items_center()
                .child(button)
                .children(diff.map(|(added, removed)| {
                    row()
                        .grow(1.0)
                        .justify_end()
                        .child(diff_stat::view(look, added, removed))
                })),
        )
}

pub(crate) fn chevron(look: &Look, open: bool) -> El {
    let way = if open {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    icon(way, 14.0).color(look.muted)
}

/// The pane's rows stay where they are, also while an answer streams.
pub fn hold(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.stops_gliding();
        tx.stop_scroll(main.scroll_key());
        tx.release_stick_bottom(main.scroll_key());
    }
}

/// The row stays where it is; what it shows comes under it.
pub fn toggle(app: &mut App, tx: &mut Tx, key: &str) {
    hold(app, tx);
    if let Some(main) = app.main_mut() {
        main.toggle(key);
    }
}

fn item_row(item: &Item, shown: &Shown) -> El {
    let look = shown.look;
    match &item.kind {
        Kind::User { .. } => events_view::user(item, shown),
        // As deep as under an answer with its copy button, which it becomes when the turn ends.
        Kind::Assistant { text, streaming } => col()
            .pb(10.0)
            .child(events_view::answered(
                shown,
                &item.id,
                text,
                said(look, &item.id, text, *streaming, true, shown),
            ))
            .children(events_view::cut_off(look, item)),
        // The find does not look in it, as the web app's does not, so its marks stay out too.
        Kind::SentMessage(text) => col().pb(10.0).child(events_view::answered(
            shown,
            &item.id,
            text,
            said(look, &item.id, text, false, false, shown),
        )),
        Kind::Plan { text, streaming } => plan::card(item, text, *streaming, shown),
        Kind::Reasoning {
            text,
            streaming,
            cut,
        } => {
            let words = match shown.open {
                true => thought_word(item).to_owned(),
                false => work::line(item, shown.root),
            };
            let line = Line {
                icon: sign_icon(Sign::Thought),
                words: &words,
                failed: false,
            };
            let detail = (!text.is_empty()).then(|| {
                // Built only for an open row.
                if !shown.open {
                    return el();
                }
                // Of a long thought that is over the server sends only the beginning. What was
                // fetched while it was thought is behind what has come since.
                let detail = shown.aside.details.first().and_then(Option::as_deref);
                let whole = detail.map(|detail| detail.output.text.as_str());
                let whole = whole.filter(|whole| whole.len() > text.len());
                let late = (*cut && whole.is_none()).then(|| rest_of(detail, item, shown));
                col()
                    .gap(6.0)
                    .child(thought(&item.id, whole.unwrap_or(text), *streaming, shown))
                    .children(late.flatten())
            });
            worked(item, shown, &line, detail)
        }
        Kind::Tool(tool) => tool_row(item, tool, shown, false),
        Kind::Agent(agent) => subagent::line(item, agent, shown),
        // Answered in the pill, where there is one.
        Kind::Approval(approval)
            if approval.waiting.pending && shown.beside.is_none() && shown.links.has_pill() =>
        {
            approval::waits(approval, shown)
        }
        Kind::Approval(approval) if approval.waiting.pending => approval::card(approval, shown),
        // When it was asked for shows under the pointer, as with any step.
        Kind::Approval(approval) => {
            let line = approval::answered(approval, item.status == Status::Done, look);
            let at = item.started.or(item.completed);
            let end = End {
                at: at.map(|at| clock(at, shown.now)),
                ..End::default()
            };
            ended(look, line, &end).hover_group()
        }
        // Answered above the message field, where there is one.
        Kind::Secret(asked)
            if asked.open() && shown.secrets.form(&item.id).is_some() && has_above(shown) =>
        {
            let words = approval_text::named(&asked.label);
            card_waits(item, &icons::KEY, "Secret needed", words, shown)
        }
        Kind::Link(asked)
            if asked.state == link_request::State::Pending
                && shown.link_cards.card(&item.id).is_some()
                && has_above(shown) =>
        {
            let words = approval_text::line(&asked.reason, 120);
            card_waits(item, &icons::LINK, "Link requested", words, shown)
        }
        Kind::Secret(asked) => secret_card::view(item, asked, shown),
        Kind::Handoff(asked) => handoff_card::view(item, asked, shown),
        Kind::Link(asked) => link_card::view(item, asked, shown),
        Kind::McpSignIn(asked) => {
            mcp_sign_in_card::view(item, asked, shown.aside.mcp.as_ref(), look)
        }
        // It is answered in the pill, which this opens, or beside another thread in the card of that side.
        Kind::Question(asked) if asked.waiting.pending => {
            let first = asked.questions.first();
            let words = first.map_or_else(String::new, |one| question_words::line(&one.question));
            let said = |words: &str, ink| text(words.to_owned()).font(WORK).color(ink);
            let line = work_line(&icons::QUESTION, look.working)
                .key("question-waits")
                .role("button")
                .focusable(true)
                .label(format!("Question waiting: {words}"))
                .hover_fill(look.hover)
                .on_press({
                    let request = asked.request.clone();
                    let beside = shown.beside.map(str::to_owned);
                    move |app: &mut App, tx: &mut Tx| {
                        if let Some(main) = app.main_mut() {
                            ask::go_to(main, &request, beside.as_deref(), tx);
                        }
                    }
                })
                .child(said("Question waiting", look.text))
                // It has no field: the thread above it asks.
                .children(
                    (!shown.links.has_pill())
                        .then(|| said("answered in the thread above", look.muted).shrink_by(0.0)),
                )
                .child(said(&words, look.muted).min_w(0.0).truncate());
            apart(line, false)
        }
        Kind::Question(asked) => {
            let (question, answer) = ask::told(asked);
            let words = |words: &str, ink| text(words).font(WORK).color(ink).min_w(0.0).truncate();
            let head = work_line(&icons::QUESTION, look.muted)
                .key("work")
                .child(words(&question, look.muted));
            // While it is open its answer is said below.
            let ink = if shown.open { look.muted } else { look.text };
            let (head, label) = match answer.is_empty() {
                true => (head, question),
                false => (
                    head.child(words(&answer, ink)),
                    format!("{question}: {answer}"),
                ),
            };
            let detail = (!asked.questions.is_empty() || !asked.given.is_empty())
                .then(|| ask::history(look, asked, Some(answer_files(item, asked, shown))))
                .map(|history| navigate_view::found(look, history, &item.id, shown));
            opening(item, shown, head, label, None, detail)
        }
        Kind::Todo(steps) => todo(item, shown, steps),
        Kind::Stopped(why) => {
            let (title, words) = match by_user(why) {
                true => (&**why, ""),
                false => ("Run interrupted", &**why),
            };
            let row = notice(look, &icons::STOPPED, title, words, look.muted, None);
            events_view::retriable(look, row, shown.aside.events.retry.as_ref(), shown.pane)
        }
        Kind::Error(failed) => {
            let row = failure(item, failed, shown);
            let row = match shown.error.said {
                true => failed::heard(row, shown.pane),
                false => row,
            };
            events_view::retriable(look, row, shown.aside.events.retry.as_ref(), shown.pane)
        }
        Kind::Notice {
            words,
            info,
            count,
            asks,
            ..
        } => {
            let told = shown.aside.mcp.as_ref();
            let sign_in = asks.as_ref().zip(told).and_then(|(asked, told)| {
                mcp_sign_in_card::action(look, &item.id, asked, told, shown.pane)
            });
            warning(look, words, *info, *count, sign_in)
        }
        Kind::Created { .. } => events_view::created(look, item, false, shown.aside.events.opens),
        Kind::Unshown => unshown(look, item.status == Status::Running),
        Kind::Page(page) => {
            let spot = html::Spot {
                pane: shown.links.pane(),
                place: shown.place,
            };
            html_view::row(look, page, shown.html, spot, shown.dark)
        }
        Kind::HomeWidget => home_widget(look),
        Kind::App(app) => {
            let spot = html::Spot {
                pane: shown.links.pane(),
                place: shown.place,
            };
            let (apps, live) = (shown.apps, &shown.html.live);
            let mut app = (**app).clone();
            app.side = shown.beside.map(str::to_owned);
            crate::mcp_frame_view::row_of(look, &app, apps, live, spot, shown.dark)
        }
        Kind::Wake(wake) => match &wake.report {
            Some(report) => subagent::reported(item, report, shown),
            None => events_view::woken(item, wake, shown),
        },
        Kind::Compaction { words, failure, .. } => {
            let took = item.started.zip(item.completed).map(|(from, to)| to - from);
            compaction::line(look, words, failure.as_deref(), took)
        }
        Kind::Fork { thread, from } => forks_view::marker(look, thread, *from),
        Kind::ContextHandoff(_) => {
            let failed = item.status == Status::Failed;
            context_handoff_view::view(look, &shown.aside.events.ends, failed)
        }
    }
}

/// The thread of this row has a place above a message field: the pill, or a side chat's field.
fn has_above(shown: &Shown) -> bool {
    match shown.beside {
        None => shown.links.has_pill(),
        Some(thread) => shown.links.writes_beside(thread),
    }
}

/// What stands in the conversation for a card that is above the message field.
fn card_waits(item: &Item, sign: &'static Icon, title: &str, words: String, shown: &Shown) -> El {
    let look = shown.look;
    let said = |words: &str, ink| text(words.to_owned()).font(WORK).color(ink);
    let mut line = work_line(sign, look.waiting)
        .key("card-waits")
        .label(format!("{title}: {words}"))
        .child(said(title, look.text).shrink_by(0.0))
        .child(said(&words, look.muted).min_w(0.0).truncate());
    // Beside another thread the card stands in sight, over that side's field.
    if shown.beside.is_none() {
        let id = item.id.clone();
        line = line
            .role("button")
            .focusable(true)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.show_ask(&id);
                    ask::to_pill(main, tx);
                }
            });
    }
    apart(line, false)
}

/// Under a sent message, there on the pointer's arrival: what else it offers, when it was sent,
/// and what can be done. The message takes the pointer's group.
pub(crate) fn sent_actions(item: &Item, words: &str, shown: &Shown, first: Option<El>) -> El {
    let look = shown.look;
    let at = item.started.or(item.completed);
    row()
        .key("sent")
        .h(24.0)
        .gap(8.0)
        .items_center()
        .group_opacity(0.0, 1.0)
        .children(first)
        .children(at.map(|at| {
            let time = text(clock(at, shown.now))
                .font(TINY)
                .color(look.muted)
                .font_features([(*b"tnum", 1)]);
            match item.kind {
                Kind::User {
                    steer: Some(steer), ..
                } => time.help(events_view::steer_about(steer)),
                _ => time,
            }
        }))
        // A moved thread's message can come without its time.
        .child(
            row()
                .key("buttons")
                .gap(2.0)
                .children(user_buttons(item, words, shown)),
        )
}

/// The buttons under a sent message, in this order: one line for each.
fn user_buttons(item: &Item, words: &str, shown: &Shown) -> Vec<El> {
    let look = shown.look;
    let id = item.id.clone();
    let edit = shown.aside.rewind.map(|off| {
        let press = move |main: &mut Main, _: &mut Tx| main.ask_rewind(&id);
        action_button(
            look,
            "edit-from-here",
            "Edit from here",
            &icons::PENCIL,
            off,
            press,
        )
    });
    let copy =
        (!words.trim().is_empty()).then(|| copies(look, "copy-message", "Copy message", words));
    let link = crate::app::palette_rest::links(words).then(|| {
        let words = words.to_owned();
        let press = move |main: &mut Main, tx: &mut Tx| main.copy_prompt_link_of(&words, tx);
        action_button(
            look,
            "copy-message-link",
            "Copy prompt link",
            &icons::LINK,
            false,
            press,
        )
    });
    [edit, copy, link].into_iter().flatten().collect()
}

/// A small button of a row of actions; `off` shows it but takes no press.
pub fn action_button(
    look: &Look,
    key: &str,
    label: &str,
    sign: &'static Icon,
    off: bool,
    press: impl Fn(&mut Main, &mut Tx) + 'static,
) -> El {
    let button = small(label, sign)
        .help(label)
        .unavailable(off)
        .build(look.paint())
        .key(key);
    if off {
        return button;
    }
    button.on_press(move |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            press(main, tx);
        }
    })
}

/// What the agent said, with a button under each table that copies it, as in the web app.
/// `searched` tells whether the find in the thread looks in it.
pub fn said(
    look: &Look,
    id: &str,
    words: &str,
    streaming: bool,
    searched: bool,
    shown: &Shown,
) -> El {
    let (main, beside) = (shown.links, shown.beside);
    let words = &*main.relabelled(words);
    // Codex's citations and follow-ups are written out first.
    let mut written = talia_native_client::directives::drawn(words);
    // Footnotes are written as numbers, and their notes after the words.
    let mut notes = None;
    if let Some(footnoted) = talia_native_client::footnotes::footnoted(&written) {
        notes = Some(footnoted.notes).filter(|notes| !notes.is_empty());
        written = footnoted.words.into();
    }
    let code = &main.code_blocks;
    let count = answer::texts(&written).len();
    // What the find in the thread looks for, and which of this item's hits it is at.
    // A side chat has a find of its own.
    let find = main.find_of(beside).filter(|_| searched);
    let looked = find.and_then(|find| find.marked());
    let at = find
        .filter(|find| find.row.as_deref() == Some(id))
        .and_then(|find| find.hit.as_ref().map(|hit| hit.occurrence));
    let seen = Cell::new(0);
    // What is being said aloud, unless the find marks its own words.
    let said = main
        .said_in(id)
        .filter(|_| beside.is_none() && looked.is_none());
    let heard = Cell::new(0);
    let stands = Said {
        item: Some(id),
        beside,
    };
    let folder = main.picture_folder(beside);
    let folder = folder.as_deref();
    // A piece of the words: a whole part, or what stands between two quotes in it.
    let draw = |key: String,
                words: &str,
                last: bool,
                part: &tables::Part,
                small: Option<&MarkdownStyle>| {
        let (words, signs) = events_view::chipped(shown, words);
        let words = &*words;
        // Those that stand in a line of the words, as in a table's cell.
        let lined = {
            let room = main.seen().room(beside, id);
            media::lined::lined(look, words, main, id, beside, folder, room)
        };
        let marked = lined.as_ref().map_or(words, |lined| &lined.words);
        let labelled = part.table.is_some();
        let mut written = markdown(look, key.clone(), marked, streaming && last, labelled);
        if let Some(small) = small {
            written = written.style(small.clone());
        }
        if part.callout.is_some() {
            written = written.style(callouts::style(look));
        }
        let written = match looked {
            Some(mark) => {
                let mut before = seen.get();
                let marked = navigate_view::marked(look, written, words, mark, at, &mut before);
                seen.set(before);
                marked
            }
            None => written,
        };
        let written = match said {
            Some(mark) => {
                let mut before = heard.get();
                let marked = read_aloud_view::marked(look, written, words, mark, &mut before);
                heard.set(before);
                marked
            }
            None => written,
        };
        let text = if signs.is_empty() {
            links_view::wire(look, main, stands, words, written)
        } else {
            let chips = events_view::chips_of(id, &signs);
            let open = events_view::opened;
            links_view::wire_with(look, main, stands, words, written, chips, signs, open)
        };
        let text = media::inline(
            look,
            text,
            id,
            (words, &key, lined.as_ref()),
            main,
            beside,
            folder,
        );
        let text = match lined {
            Some(lined) => lined.written(look, text, &key, main, id, beside),
            None => text,
        };
        code_blocks_view::answer_frames(text, look, &key, words, streaming && last, code)
            .build(&look.kit)
            // It makes itself a group, and a selection would end with the message.
            .selection_group(false)
    };
    let write = |index: usize, part: &tables::Part, small: Option<&MarkdownStyle>| {
        let key = if index == 0 {
            format!("text:{id}")
        } else {
            format!("text:{id}:{index}")
        };
        let last = index + 1 == count;
        // A link that quotes an answer is a card, as in a sent message.
        let quoted = quotes::linked(part.words);
        let text = if quoted.is_empty() {
            draw(key, part.words, last, part, small)
        } else {
            let pieces = Cell::new(0);
            let drawn = |words: &str| {
                let piece = pieces.replace(pieces.get() + 1);
                let after = part.words.trim_end().ends_with(words.trim_end());
                draw(format!("{key}/{piece}"), words, last && after, part, small)
            };
            quotes_view::carded(look, part.words, quoted, &drawn)
        };
        let copy = part.table.map(|table| {
            let key = format!("table:{id}:{index}");
            let button = code_blocks_view::table_button(look, &key, table, code);
            let cut = tables::left_out(table).map(|words| {
                rune::text(words)
                    .font(TINY)
                    .color(look.muted)
                    .wrap()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
            });
            // The button stands a little past the table's edge.
            let under = row().mt(2.0).mr(-4.0).justify_end().items_center().gap(8.0);
            under.children(cut).child(button)
        });
        let text = match part.callout {
            Some(callout) => callouts::boxed(callout, look, text),
            None => text,
        };
        // The next words keep the distance a paragraph has.
        col()
            .key(format!("part-{index}"))
            .pt(if index > 0 { PARAGRAPH } else { 0.0 })
            .child(text)
            .children(copy)
    };
    let text = |index: usize, part: &tables::Part| write(index, part, None);
    let folds = answer::Folds {
        look,
        id,
        toggled: main.details.get(id).copied().unwrap_or_default(),
        // What was found may be in a part that is closed.
        all: main.found_row() == Some(id) || at.is_some(),
    };
    let answer = col()
        .py(2.0)
        .role("article")
        .label("Answer")
        .children(answer::parts(&written, &folds, &text))
        .children(notes.map(|notes| {
            // As the web app's `section[data-footnotes]`: under a line, small and muted.
            let small = look.markdown.clone();
            let small = small.text(look.muted).body_font(TINY.lh(19.5));
            let part = tables::Part::plain(&notes);
            col()
                .key("footnotes")
                .role("group")
                .label("Footnotes")
                .mt(20.0)
                .child(el().h(1.0).w_full().fill(look.line))
                .child(col().pt(12.0).child(write(count, &part, Some(&small))))
        }));
    // What it names is got when it is on screen, as a page's pictures are.
    if !words.contains("![") {
        return answer;
    }
    let (again, of) = (id.to_owned(), beside.map(str::to_owned));
    let (item, shown_beside) = (id.to_owned(), of.clone());
    // Its players are there as they are said, so where they play from is asked at once.
    if streaming {
        return answer.on_layout(move |app: &mut App, [_, _, wide, _]: [f32; 4]| {
            if let Some(main) = app.main_mut() {
                let seen = main.seen_mut();
                seen.set_room(shown_beside.as_deref(), &item, wide);
                main.want_players_of(shown_beside.as_deref(), &item);
            }
        });
    }
    let name = viewer::kept(beside, &format!("answer:{id}"));
    let (laid, laid_beside, laid_name) = (item.clone(), of.clone(), name.clone());
    let answer = answer
        .on_mount(move |app: &mut App, _| {
            if let Some(main) = app.main_mut() {
                main.retry_answer_media(of.as_deref(), &again);
            }
        })
        .on_layout(move |app: &mut App, [_, _, wide, _]: [f32; 4]| {
            if let Some(main) = app.main_mut() {
                let seen = main.seen_mut();
                seen.set_room(laid_beside.as_deref(), &laid, wide);
                // It may name others than it did when it came onto the screen.
                if seen.sees(&laid_name) {
                    main.want_answer_media_of(laid_beside.as_deref(), &laid);
                }
            }
        });
    let (near_of, near) = (shown_beside.clone(), item.clone());
    let want = move |main: &mut Main| main.want_answer_media_of(shown_beside.as_deref(), &item);
    // Beyond the screen its pictures only.
    let answer = viewer::when_near(main, answer, name.clone(), move |main| {
        main.want_answer_pictures_of(near_of.as_deref(), &near);
    });
    media::in_sight(main, answer, vec![name], want)
}

/// The last answer of a turn: under it a row to copy it and the time it was said, there on the
/// pointer's arrival.
fn answer(item: &Item, shown: &Shown) -> El {
    let look = shown.look;
    let Kind::Assistant { text: words, .. } = &item.kind else {
        return item_row(item, shown);
    };
    let meta = meta(item, words, true, shown)
        .mt(6.0)
        .group_opacity(0.0, 1.0);
    col()
        .hover_group()
        .pb(16.0)
        .child(events_view::answered(
            shown,
            &item.id,
            words,
            said(look, &item.id, words, false, true, shown),
        ))
        .child(meta)
}

/// What can be done with an answer, and when it was said. `ended`: also how it was cut off.
fn meta(item: &Item, words: &str, ended: bool, shown: &Shown) -> El {
    let look = shown.look;
    let at = item.completed.or(item.started);
    row()
        .key("meta")
        .h(24.0)
        .gap(8.0)
        .items_center()
        .children(events_view::ended(look, item).filter(|_| ended))
        .children(
            shown
                .aside
                .reading
                .map(|state| read_aloud_view::button(look, &item.id, words, state)),
        )
        .child(copies(
            look,
            "copy-answer",
            "Copy answer",
            &talia_native_client::directives::shown(words),
        ))
        .children((shown.aside.reply).then(|| reply_view::button(look, &item.id)))
        .children((shown.aside.fork).map(|busy| forks_view::button(look, &item.id, busy)))
        .children(at.map(|at| {
            text(clock(at, shown.now))
                .font(TINY)
                .color(look.muted)
                .font_features([(*b"tnum", 1)])
        }))
}

/// One of the small buttons under a message.
pub(crate) fn small(label: &str, sign: &'static Icon) -> IconButton {
    IconButton::new(sign, label)
        .size(Square::Xs)
        .variant(Variant::GhostMuted)
        .icon_size(12.0)
}

/// The one of them that copies.
pub(crate) fn copies(look: &Look, key: &str, label: &str, words: &str) -> El {
    let words: Rc<str> = words.into();
    small(label, &icons::COPY)
        .build(look.paint())
        .key(key)
        .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(words.to_string()))
}

/// The same where only the colours are at hand, and not the whole look.
pub fn copy_button(ink: Color, hover: Color, key: &str, label: &str, copies: &str) -> El {
    let copies: Rc<str> = copies.into();
    el().key(key)
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .hover_fill(hover)
        .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(copies.to_string()))
        .child(icon(&icons::COPY, 12.0).color(ink))
}

fn markdown(look: &Look, key: String, words: &str, streaming: bool, labelled: bool) -> Markdown {
    let markdown = tables::markdown(words, labelled)
        .key(key)
        .style(look.markdown.clone())
        .streaming(streaming)
        .selectable(true);
    look.typeset(markdown, words)
}

/// Whether the row is one step among the agent's work.
pub fn is_step(item: &Item) -> bool {
    match &item.kind {
        Kind::Tool(_)
        | Kind::Agent(_)
        | Kind::Reasoning { .. }
        | Kind::Todo(_)
        | Kind::Question(_) => true,
        Kind::Approval(approval) => !approval.waiting.pending,
        _ => false,
    }
}

/// What a finished piece of work was (`workEntryIconName`).
pub(crate) fn wake_icon(wake: &Wake) -> &'static Icon {
    match wake.source.as_str() {
        _ if wake.failed => &icons::ERROR,
        "subagent" | "delegated_task" => &icons::AGENT,
        "command" => &icons::TERMINAL,
        "monitor" => &icons::EYE,
        "system" => &icons::NOTICE,
        _ => &icons::TOOL,
    }
}

fn sign_icon(sign: Sign) -> &'static Icon {
    match sign {
        Sign::Thought => &icons::BRAIN,
        Sign::One(Did::Command) => &icons::TERMINAL,
        Sign::One(Did::Edit) => &icons::SQUARE_PEN,
        Sign::One(Did::Read) => &icons::EYE,
        Sign::One(Did::Search | Did::Files) => &icons::SEARCH,
        Sign::One(Did::Web) => &icons::GLOBE,
        Sign::One(Did::Other) => &icons::TOOL,
        Sign::One(Did::Own(OwnSign::Own)) => &icons::OWN_TOOL,
        Sign::One(Did::Own(OwnSign::Browser)) => &icons::APP_WINDOW,
        Sign::One(Did::Own(OwnSign::Device)) => &icons::PHONE,
        Sign::One(Did::Own(OwnSign::PullRequest)) => &icons::PULL_REQUEST,
        Sign::Mixed => &icons::HAMMER,
    }
}

struct Line<'a> {
    icon: &'static Icon,
    words: &'a str,
    failed: bool,
}

/// The frame of a line of work: a sign in its place, and beside it what the caller says
/// (`WorkLogLine`).
pub(crate) fn work_line(sign: &'static Icon, ink: Color) -> El {
    row()
        .h(24.0)
        .gap(6.0)
        .pr(2.0)
        .items_center()
        .radius(6.0)
        .child(row().w(24.0).center().child(icon(sign, 16.0).color(ink)))
}

/// A lone line stands apart from what follows it; lines of one run of work stand together.
pub(crate) fn apart(line: El, more_follows: bool) -> El {
    let room = if more_follows { 0.0 } else { 8.0 };
    col().pt(2.0).pb(2.0 + room).child(line)
}

/// The line itself: a sign and words.
fn head(look: &Look, line: &Line) -> El {
    let ink = if line.failed {
        look.failed.alpha(0.45)
    } else {
        look.muted
    };
    work_line(line.icon, ink).key("work").child(
        text(line.words)
            .font(WORK)
            .color(look.muted)
            .min_w(0.0)
            .truncate(),
    )
}

/// The pictures and files somebody answered a question with.
fn answer_files(item: &Item, asked: &Asked, shown: &Shown) -> Vec<El> {
    if !shown.open || asked.files.is_empty() {
        return Vec::new();
    }
    let look = shown.look;
    let thread = shown.beside.or_else(|| shown.links.thread_id());
    let thread = thread.unwrap_or_default();
    media::above(
        look,
        &attached::attached(&asked.files),
        shown.pictures,
        &item.id,
        shown.aside.events.files,
        (shown.links, shown.beside),
        |file, total| recording_view::sent(look, shown.links, thread, file, total),
    )
}

/// A line that opens what is under it.
fn step(look: &Look, line: &Line, key: &str, open: bool) -> El {
    opens(head(look, line), key, open)
}

fn opens(head: El, key: &str, open: bool) -> El {
    let key = key.to_owned();
    head.role("button")
        .focusable(true)
        .expanded(open)
        .on_press(move |app: &mut App, tx: &mut Tx| toggle(app, tx, &key))
}

/// What stands at the end of a line of work.
#[derive(Default)]
struct End {
    /// The lines a step added and removed.
    lines: Option<(i64, i64)>,
    /// When it began (`TimelineRowTimestamp`).
    at: Option<String>,
    /// Whether the line is open, if it can be.
    open: Option<bool>,
}

/// A line of work with its end. The time shows, and takes room from the words, only while the
/// pointer or the keyboard is on the line: so the line is there twice, one over the other. The
/// caller makes it a hover group.
fn ended(look: &Look, head: El, end: &End) -> El {
    let part = |hovered: bool| {
        let lines = { end.lines.into_iter() }.map(|(added, removed)| {
            diff_stat::lines(look, added.unsigned_abs(), removed.unsigned_abs())
        });
        let at = end.at.as_deref().filter(|_| hovered).map(|at| {
            text(at)
                .font(TINY)
                .color(look.muted)
                .font_features([(*b"tnum", 1)])
        });
        // That the line opens shows when the pointer is on it, and while it is open.
        let way = end.open.map(|open| {
            let way = if open {
                &icons::CHEVRON_DOWN
            } else {
                &icons::CHEVRON
            };
            let way = icon(way, 12.0).color(look.muted.alpha(0.7));
            match open || hovered {
                true => way,
                false => way.group_opacity(0.0, 1.0),
            }
        });
        row()
            .grow(1.0)
            .shrink_by(0.0)
            .gap(6.0)
            .items_center()
            .justify_end()
            .children(lines.chain(at).chain(way))
    };
    if end.at.is_none() {
        return head.child(part(false));
    }
    let at_once = |line: El, rest: f32, hovered: f32| {
        line.w_full()
            .group_opacity(rest, hovered)
            .group_motion(Anim::INSTANT, Anim::INSTANT)
    };
    let rest = at_once(head.clone().child(part(false)), 1.0, 0.0).key("rest");
    let hovered = at_once(head.child(part(true)), 0.0, 1.0).key("hovered");
    el().key("work")
        .w_full()
        .h(24.0)
        .radius(6.0)
        .child(rest.a11y_hidden())
        .child(hovered.absolute(0.0, 0.0))
}

/// One thing the agent did: a line, and under it on request what came of it.
fn worked(item: &Item, shown: &Shown, line: &Line, detail: Option<El>) -> El {
    let label = line.words.to_owned();
    opening(item, shown, head(shown.look, line), label, None, detail)
}

/// [`worked`], with a line that says it in another way, read as `label`.
fn opening(
    item: &Item,
    shown: &Shown,
    head: El,
    label: String,
    lines: Option<(i64, i64)>,
    detail: Option<El>,
) -> El {
    let at = item.started.or(item.completed);
    let end = End {
        lines,
        at: at.map(|at| clock(at, shown.now)),
        open: detail.is_some().then_some(shown.open),
    };
    let head = ended(shown.look, head, &end).hover_group();
    let Some(detail) = detail else {
        return col().child(head);
    };
    let detail = shown
        .open
        .then(|| col().pl(30.0).pt(2.0).pb(14.0).child(detail));
    let head = opens(head, &item.id, shown.open).label(label);
    col().child(head).children(detail)
}

/// What the line of a step says.
fn line_of(item: &Item, shown: &Shown, alone: bool) -> String {
    let named = shown.aside.reads.clone();
    named.unwrap_or_else(|| work::row_line(item, shown.root, alone))
}

/// The name of a step that opens. A named button is read by its name alone, so the name says too
/// what the line shows beside its words.
fn read_as(words: &str, lines: Option<(i64, i64)>, failed: bool) -> String {
    let lines = lines.map(|(added, removed)| format!(", {added} additions, {removed} deletions"));
    let failed = if failed { ", tool call failed" } else { "" };
    format!("{words}{}{failed}", lines.unwrap_or_default())
}

/// `alone`: it stands for itself, and not under the line of several.
fn tool_row(item: &Item, tool: &Tool, shown: &Shown, alone: bool) -> El {
    let look = shown.look;
    let words = line_of(item, shown, alone);
    let line = Line {
        icon: sign_icon(work::sign(item)),
        words: &words,
        failed: work::failed(item),
    };
    let detail = printed::opens(tool)
        .then(|| {
            shown.open.then(|| {
                let body = printed::body(
                    look,
                    item,
                    tool,
                    &words,
                    shown.root,
                    shown.aside,
                    shown.beside,
                );
                let fetched = shown.aside.details.first().and_then(Option::as_deref);
                let count = fetched.map_or(0, |detail| detail.pictures);
                if tool.pictures.max(count) == 0 && tool.viewed.is_none() {
                    return body;
                }
                let entries = viewer::tool_entries(item, tool, count);
                col().child(body).child(media::of_tool(
                    look,
                    &item.id,
                    entries,
                    shown.links,
                    shown.beside,
                ))
            })
        })
        .map(|body| body.unwrap_or_else(el));
    let lines = tool.lines.filter(|lines| *lines != (0, 0));
    let head = head(look, &line);
    let label = read_as(&words, lines, line.failed);
    opening(item, shown, head, label, lines, detail)
}

pub(crate) fn prose(look: &Look, words: &str) -> El {
    text(words)
        .font(SMALL.lh(20.0))
        .color(look.muted)
        .wrap()
        .selectable(true)
}

/// What an opened thought is called, whose words stand under it.
fn thought_word(item: &Item) -> &'static str {
    let thinks = matches!(
        item.kind,
        Kind::Reasoning {
            streaming: true,
            ..
        }
    );
    match thinks || item.status == Status::Running {
        true => "Thinking",
        false => "Thought",
    }
}

/// Why the rest of a thought is not there. Nothing while it is on its way: its beginning stands there.
fn rest_of(detail: Option<&Detail>, item: &Item, shown: &Shown) -> Option<El> {
    if detail.is_some_and(|detail| detail.fetch == Fetch::Gone) {
        let words = "The rest of this thought is no longer available.";
        let words = text(words).font(TINY.italic()).color(shown.look.muted);
        return Some(words.wrap());
    }
    let late = Late {
        item: &item.id,
        beside: shown.beside,
        away: shown.aside.away,
    };
    late::said(shown.look, What::Thought, detail, late)
}

/// All of a thought, written out as an answer is (`ReasoningTraceContent`).
fn thought(id: &str, words: &str, streaming: bool, shown: &Shown) -> El {
    let (look, main) = (shown.look, shown.links);
    let key = format!("text:{id}");
    let written = markdown(look, key.clone(), words, streaming, false);
    let stands = Said {
        item: Some(id),
        beside: shown.beside,
    };
    let written = links_view::wire(look, main, stands, words, written);
    code_blocks_view::answer_frames(written, look, &key, words, streaming, &main.code_blocks)
        .build(&look.kit)
        .selection_group(false)
}

/// The agent's list of what it means to do: the step it is at, or when all is done how much that
/// was, and on request the list.
fn todo(item: &Item, shown: &Shown, steps: &[(String, Status)]) -> El {
    let look = shown.look;
    let done = { steps.iter() }.filter(|(_, status)| *status == Status::Done);
    // One that is still to come is kept as cancelled.
    let of = |wanted: Status| { steps.iter() }.find(|(_, status)| *status == wanted);
    let at = of(Status::Running).or_else(|| of(Status::Cancelled));
    let at = at
        .map(|(words, _)| words.trim())
        .filter(|words| !words.is_empty());
    let count = format!("Tasks {}/{}", done.count(), steps.len());
    let words = match at {
        Some(at) => format!("{count} \u{b7} {at}"),
        None => count,
    };
    let line = Line {
        icon: &icons::TODO,
        words: &words,
        failed: false,
    };
    let list = shown.open.then(|| {
        col().gap(3.0).children(steps.iter().map(|(words, status)| {
            let (mark, ink) = match status {
                Status::Done => ("✓", look.muted),
                Status::Running => ("→", look.text),
                Status::Failed | Status::Cancelled => ("·", look.muted),
            };
            row()
                .gap(8.0)
                .child(text(mark).font(SMALL).color(ink).w(12.0))
                .child(text(words.as_str()).font(SMALL).color(ink).grow(1.0).wrap())
        }))
    });
    worked(item, shown, &line, Some(list.unwrap_or_else(el)))
}

/// A run that could not go on, as the web app says it (`providerErrorPresentation`).
fn failure(item: &Item, failed: &Failure, shown: &Shown) -> El {
    let look = shown.look;
    // A provider that tries again, or has recovered, is one line among the work.
    if !failed.failed {
        let line = Line {
            icon: match failed.limit {
                true => &icons::ERROR,
                false => &icons::TOOL,
            },
            words: &failed.label,
            failed: false,
        };
        let detail = shown.open.then(|| prose(look, &failed.detail));
        return worked(item, shown, &line, Some(detail.unwrap_or_else(el)));
    }
    let (words, ink) = match failed.limit {
        true => (
            events::limit_words(failed.reset_at, shown.now),
            look.waiting,
        ),
        false => (failed.label.clone(), look.failed),
    };
    let at = item.started.or(item.completed);
    // The sign and the time stand on the first line of the title, however many it takes.
    const FIRST: f32 = 22.75;
    let time = at.map(|at| {
        let time = text(clock(at, shown.now))
            .font(TINY)
            .color(look.muted)
            .font_features([(*b"tnum", 1)]);
        row().h(FIRST).items_center().child(time)
    });
    let sign = icon(&icons::ERROR, 16.0).color(ink);
    let title = row()
        .grow(1.0)
        // With less room than this the time goes under the words.
        .flex_basis(260.0)
        .min_w(0.0)
        .max_w_full()
        .gap(6.0)
        .items_start()
        .child(
            row()
                .key("error-sign")
                .w(24.0)
                .h(FIRST)
                .center()
                .child(sign),
        )
        .child(
            text(words)
                .font(TITLE.lh(FIRST))
                .color(ink)
                .min_w(0.0)
                .shrink()
                .wrap(),
        );
    let head = row()
        .min_h(24.0)
        .gaps(0.0, 6.0)
        .items_start()
        .justify_end()
        .flex_wrap()
        .child(title)
        .children(time);
    let detail = (!failed.limit).then(|| {
        let words = readable_error_view::plain(look, &failed.detail);
        col().pl(30.0).py(4.0).child(words)
    });
    let verify = failed.verify.clone().map(|url| {
        let button = pressed_words::act("Verify Google account")
            .build(look.paint())
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if tx.open_url(&url).is_err()
                    && let Some(main) = app.main_mut()
                {
                    main.notify(Notice::error("Unable to open link").text(url.clone()));
                }
            })
            .key("verify");
        row().pl(30.0).pt(4.0).child(button)
    });
    let again = (shown.error.retry.as_ref()).map(|(run, asked)| {
        row()
            .pl(30.0)
            .pt(4.0)
            .child(failed::button(look, run, *asked, shown.pane))
    });
    col()
        .pt(2.0)
        .pb(10.0)
        .role("article")
        .label("Error")
        .child(head)
        .children(detail)
        .children(verify)
        .children(again)
}

/// A widget an agent saved for a phone (`HomeWidgetTimelineRow`): nothing here can place it.
fn home_widget(look: &Look) -> El {
    row()
        .mx(4.0)
        .px(12.0)
        .py(10.0)
        .gap(12.0)
        .items_center()
        .radius(values::CARD)
        .border(1.0, look.line)
        .fill(look.card)
        .child(icon(&icons::LAYOUT, 16.0).color(look.muted))
        .child(
            col()
                .min_w(0.0)
                .grow(1.0)
                .child(
                    text("Home Screen widget")
                        .font(SMALL_MEDIUM)
                        .color(look.text),
                )
                .child(
                    text(
                        "Home Screen widgets aren't supported on this platform. The next version \
                         of the phone app can add this widget.",
                    )
                    .font(TINY)
                    .color(look.muted)
                    .wrap(),
                ),
        )
}

/// A notice of the server: what it warns of, or only tells, and under it what one can do.
fn warning(look: &Look, words: &str, info: bool, count: u32, action: Option<El>) -> El {
    let (sign, ink) = match info {
        true => (&icons::ZAP, look.muted),
        false => (&icons::ERROR, look.waiting),
    };
    let repeats = (count > 1).then(|| {
        text(format!("\u{d7}{count}"))
            .font(TINY)
            .color(look.faint)
            .label(format!("Repeated {count} times"))
    });
    let line = notice(look, sign, "", words, ink, repeats);
    let line = match action {
        // Level with the words.
        Some(action) => line.child(action.pl(30.0).pt(2.0)),
        None => line,
    };
    line.role("article").label(match info {
        true => "Notice",
        false => "Warning",
    })
}

/// What stands where the app has nothing to show, so that nobody waits for an agent that waits.
fn unshown(look: &Look, waits: bool) -> El {
    let (words, ink) = match waits {
        true => (
            "The agent asks for something this app cannot show yet. Answer it in the web app.",
            look.waiting,
        ),
        false => ("Something this app cannot show yet.", look.muted),
    };
    notice(look, &icons::NOTICE, "", words, ink, None)
}

/// `after` stands beside the words, level with their first line.
fn notice(
    look: &Look,
    sign: &'static Icon,
    title: &str,
    words: &str,
    ink: Color,
    after: Option<El>,
) -> El {
    let title = (!title.is_empty()).then(|| text(title).font(WORK_MEDIUM).color(ink));
    let words = (!words.is_empty()).then(|| {
        text(words)
            .font(WORK)
            .color(look.muted)
            .grow(1.0)
            .min_w(0.0)
            .wrap_anywhere()
            .selectable(true)
    });
    let sign = icon(sign, 16.0).color(ink);
    let line = row()
        .min_h(24.0)
        .gap(6.0)
        .items_start()
        .child(row().w(24.0).h(19.5).center().child(sign))
        .children(title)
        .children(words)
        .children(after.map(|after| row().h(19.5).items_center().child(after)));
    col().pt(2.0).pb(10.0).child(line)
}
