//! The rows that tell what happened besides the agent's work (`TimelineUserMessageRow`,
//! `TimelineWakeRow`, `V2LifecycleRow`): who sent a message and what it took along, what woke
//! the agent, the threads it made, a new session and a move.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use rune::{Cycle, El, Span, Tx, col, el, icon, row, text};
use serde_json::Value;
use talia_native_client::attached::{self, Attached};
use talia_native_client::background::{PullNews, Wake};
use talia_native_client::events::{self, Author, Opens};
use talia_native_client::file_link;
use talia_native_client::model_switch;
use talia_native_client::reply;
use talia_native_client::sent;
use talia_native_client::thread::{Ending, Item, Kind, Status, Steer};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::conversation::Loaded;
use crate::app::links::Said;
use crate::app::notices::Notice;
use crate::app::viewer::{self, Origin};
use crate::app::{App, Main, PaneId};
use crate::failed;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, WORK};
use crate::rows::{self, Shown};
use crate::tables;
use crate::{
    agent_sign, annotation_card, code_blocks_view, context_handoff_view, diff_comments, file_icons,
    icons, links_view, media, navigate_view, quotes_view, recording_view, reply_view,
};

/// What these rows draw that is not in their item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Told {
    /// The name of the thread a message is from.
    pub sender: Option<String>,
    /// The name of the scheduled task a message is from, when the server's list has it.
    pub task: Option<String>,
    /// The thread a row can open is one of this server.
    pub opens: bool,
    /// What a message took along is shown under it.
    pub held: bool,
    /// What the agent gets of its annotations is unfolded.
    pub told: bool,
    /// All of a message's files are shown, not only the first of them.
    pub files: bool,
    /// Of the skills shown there: their name, what they are for, and their file.
    pub skills: Vec<(String, Option<String>, Option<String>)>,
    /// The skills the words themselves name, shown there too: what each is called, and its name.
    pub named: Vec<(String, String)>,
    /// This server's name, for a move.
    pub here: String,
    /// The run whose workspace can be prepared again, and whether that was asked for.
    pub retry: Option<(String, bool)>,
    /// The agents of a context handoff, the one it went to last.
    pub ends: Vec<context_handoff_view::Named>,
}

impl Main {
    /// `beside` is the side chat the item is in, whose provider's skills count.
    pub(crate) fn told_events(&self, item: &Item, beside: Option<&str>) -> Told {
        let known = |thread: &str| self.view.shell.thread(thread);
        let mut told = Told::default();
        match &item.kind {
            Kind::Question(_) => told.files = self.open.contains(&media::files_key(&item.id)),
            Kind::User { author, .. } => {
                told.held = self.open.contains(&held_key(&item.id));
                told.told = self.open.contains(&annotation_card::fold_key(&item.id));
                told.files = self.open.contains(&media::files_key(&item.id));
                // Its skills are chips once the provider's are known, so its row is drawn anew then.
                if let (false, Kind::User { text, .. }) = (told.held, &item.kind) {
                    let names = sent::named(text);
                    told.named = names
                        .filter_map(|name| Some((self.called(beside, name)?, name.to_owned())))
                        .collect();
                }
                if let (true, Kind::User { text, context, .. }) = (told.held, &item.kind) {
                    let skill = |name: &str| self.called(beside, name);
                    let known = sent::Known {
                        cwd: "",
                        skill: &skill,
                    };
                    let words = sent::sent(text, context, &[], known, |_| false);
                    told.named = (words.skills.into_iter())
                        .filter_map(|name| Some((self.called(beside, &name)?, name)))
                        .collect();
                    let held = events::held(context).into_iter();
                    let names = held.filter_map(|held| held.skill);
                    let named = told.named.iter().map(|(_, name)| name.clone());
                    told.skills = self.skill_abouts(beside, names.chain(named));
                }
                match author {
                    Author::Agent(sender) => {
                        let here = &self.quotes.environment;
                        let local = sender.environment.as_ref().is_none_or(|from| from == here);
                        let thread = sender.thread.as_deref().filter(|_| local);
                        let thread = thread.and_then(known);
                        told.opens = thread.is_some();
                        let title = thread.map(|thread| thread.title.trim().to_owned());
                        told.sender = { title.filter(|title| !title.is_empty()) }
                            .or_else(|| sender.title.clone());
                    }
                    Author::Automation(Some(task)) => {
                        let task = self.scheduled_task(task);
                        told.task = task.map(|task| task.title.clone());
                    }
                    Author::Moved(_) => told.here.clone_from(&self.environment),
                    _ => {}
                }
            }
            Kind::Assistant { text, .. } | Kind::SentMessage(text) => {
                let skill = |name: &str| self.called(beside, name);
                let (_, names) = sent::answered(text, &skill);
                told.named = (names.into_iter())
                    .filter_map(|name| Some((self.called(beside, &name)?, name)))
                    .collect();
                if !told.named.is_empty() && self.open.contains(&held_key(&item.id)) {
                    told.held = true;
                    told.skills =
                        self.skill_abouts(beside, told.named.iter().map(|(_, name)| name.clone()));
                }
            }
            Kind::Created { thread, .. } => told.opens = known(thread).is_some(),
            Kind::Error(_) | Kind::Stopped(_) => {
                let run = item.run.as_deref();
                let run = run.filter(|run| self.can_prepare_again(run));
                told.retry = run.map(|run| (run.to_owned(), self.is_preparing_again(run)));
            }
            Kind::Wake(wake) => told.opens = wake.child.as_deref().and_then(known).is_some(),
            Kind::ContextHandoff(line) => told.ends = self.handoff_ends(line),
            _ => {}
        }
        told
    }

    /// Of each of these skills the provider has: its name, what it is for, and its file.
    fn skill_abouts(
        &self,
        beside: Option<&str>,
        names: impl Iterator<Item = String>,
    ) -> Vec<(String, Option<String>, Option<String>)> {
        names
            .filter_map(|name| self.skill_of(self.row_or_beside(beside)?, &name))
            .map(|skill| {
                let about = [&skill.description, &skill.short].into_iter().flatten();
                let about = { about.map(|about| about.trim()) }.find(|about| !about.is_empty());
                // `providerSkillHasFile`: not an address of something else.
                let file = !skill.path.is_empty() && !skill.path.contains("://");
                (
                    skill.name.clone(),
                    about.map(str::to_owned),
                    file.then(|| skill.path.clone()),
                )
            })
            .collect()
    }

    /// What the skill of this name is called, if the thread's provider has it.
    fn called(&self, beside: Option<&str>, name: &str) -> Option<String> {
        let skill = self.skill_of(self.row_or_beside(beside)?, name)?;
        Some(skill.label().to_owned())
    }
}

/// The row, with the button that prepares its run's workspace again.
pub fn retriable(look: &Look, row: El, retry: Option<&(String, bool)>, pane: PaneId) -> El {
    let Some((run, asked)) = retry else {
        return row;
    };
    let button = Button::new("Retry")
        .variant(Variant::Secondary)
        .size(Size::Micro)
        .disabled(*asked)
        .build(look.paint())
        .key("prepare-again")
        .label("Retry");
    let again = run.clone();
    let button = match asked {
        true => button,
        false => failed::presses(button.press_on_return(), run, pane, move |main| {
            main.prepare_again(&again);
        }),
    };
    // Inside the row's own room below, so that it stands under the words.
    row.child(rune::row().pl(30.0).pt(4.0).child(button))
}

fn held_key(item: &str) -> String {
    format!("held:{item}")
}

/// A line that only tells something: a sign, what happened and to what.
fn line(look: &Look, sign: &'static rune::Icon, words: &str, detail: &str) -> El {
    rows::work_line(sign, look.muted)
        .key("event")
        .child(text(words).font(WORK).color(look.muted))
        .children((!detail.is_empty()).then(|| {
            text(detail)
                .font(WORK)
                .color(look.text)
                .min_w(0.0)
                .truncate()
        }))
}

fn link_button(look: &Look, key: &str, words: &str, label: String) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(label)
        .h(24.0)
        .px(6.0)
        .radius(6.0)
        .items_center()
        .hover_fill(look.hover)
        .child(text(words).font(SMALL).color(look.link))
}

/// A message of the user's side of the conversation, whoever wrote it.
pub fn user(item: &Item, shown: &Shown) -> El {
    let look = shown.look;
    let Kind::User {
        text: words,
        attachments,
        context,
        author,
        fresh,
        ..
    } = &item.kind
    else {
        return col();
    };
    let new = fresh.then(|| {
        col()
            .pt(16.0)
            .child(line(look, &icons::ERASER, "New session", ""))
    });
    // The script of a workflow's own thread is shown as its plan, whoever sent it.
    if let Some(opening) = &shown.aside.opening {
        let block = crate::workflows_view::opening::block(shown, &item.id, words, opening);
        let block = navigate_view::found(shown.look, block, &item.id, shown);
        return noted(shown, block);
    }
    let message = match author {
        Author::Moved(from) => noted(shown, moved(shown, from.as_deref())),
        Author::Agent(_) | Author::Automation(_) => folded(item, shown, words, context, author),
        _ => {
            let attached = attached::attached(attachments);
            own(item, shown, words, context, author, &attached)
        }
    };
    match new {
        Some(new) => col().child(new).child(message),
        None => message,
    }
}

/// The line that says to which model, account or effort a message went over (`SwitchNote`).
fn switched(shown: &Shown) -> Option<El> {
    let (look, note) = (shown.look, shown.aside.switch.as_ref()?);
    let main = shown.links;
    let end = |end: &model_switch::End| {
        let sign = note.accounts.then(|| {
            let driver = agent_sign::driver(main, &end.instance);
            let sign = agent_sign::of_agent(look, main, Some(&end.instance), driver, 12.0);
            let account = agent_sign::account(main, &end.instance);
            agent_sign::beside(look, sign, account, look.window)
        });
        let words = (!end.words.is_empty()).then(|| {
            let words = text(end.words.clone()).font(TINY).color(look.muted);
            words.truncate().shrink().min_w(0.0)
        });
        row()
            .gap(4.0)
            .items_center()
            .shrink()
            .min_w(0.0)
            .children(sign)
            .children(words)
    };
    let line = row()
        .key("model-switch")
        .role("note")
        .label(note.detail.clone())
        .help(format!("Model switch\n{}", note.detail))
        .min_w(0.0)
        .shrink()
        .pr(4.0)
        .gap(4.0)
        .items_center();
    let arrow = icon(&icons::ARROW_RIGHT, 12.0).color(look.muted);
    Some(
        line.child(end(&note.from))
            .child(arrow)
            .child(end(&note.to)),
    )
}

/// `message`, which has no buttons of its own, with that line under it.
fn noted(shown: &Shown, message: El) -> El {
    match switched(shown) {
        Some(note) => col()
            .child(message)
            .child(row().w_full().pt(4.0).justify_end().child(note)),
        None => message,
    }
}

/// The buttons under a message, which show while the pointer is on it, before that line, which
/// always shows.
fn under(shown: &Shown, actions: Option<El>) -> Option<El> {
    let Some(note) = switched(shown) else {
        return actions;
    };
    let line = row().max_w_frac(1.0).gap(8.0).items_center().justify_end();
    Some(line.children(actions).child(note))
}

fn moved(shown: &Shown, from: Option<&str>) -> El {
    let from = from.and_then(|from| {
        let machine = shown.machines.iter().find(|one| one.environment_id == from);
        machine.map(|machine| machine.label.as_str())
    });
    let here = &shown.aside.events.here;
    let (words, detail) = match from {
        Some(from) if !here.is_empty() && from != here => {
            ("Thread moved", format!("{from} \u{2192} {here}"))
        }
        Some(from) => ("Thread moved from", from.to_owned()),
        None => ("Thread moved", "from another machine".to_owned()),
    };
    col()
        .py(16.0)
        .child(line(shown.look, &icons::MONITOR_UP, words, &detail))
}

/// One dot's strength through a turn of 1.4 s: pale, up to full in four steps, down in four, and
/// pale again (the web app's `pending-dot`).
const BLINK: &[(f32, f32)] = &[
    (0.0, 0.4),
    (0.075, 0.4),
    (0.075, 0.55),
    (0.15, 0.55),
    (0.15, 0.7),
    (0.225, 0.7),
    (0.225, 0.85),
    (0.3, 0.85),
    (0.3, 1.0),
    (0.375, 1.0),
    (0.375, 0.85),
    (0.45, 0.85),
    (0.45, 0.7),
    (0.525, 0.7),
    (0.525, 0.55),
    (0.6, 0.55),
    (0.6, 0.4),
    (1.0, 0.4),
];

/// Where less movement is asked for, a dot stands still.
const fn blink(delay: f32) -> Cycle {
    Cycle {
        period: 1.4,
        phase: delay / 1.4,
        stops: BLINK,
        still: 0.7,
        fps: 20.0,
    }
}

/// Three dots that say a sent message takes long to arrive, or that the agent has not read it
/// (`UserMessagePendingMarker`).
pub(crate) fn pending(look: &Look, item: &Item, main: &Main) -> Option<El> {
    let unread =
        matches!(item.kind, Kind::User { steer: Some(_), .. }) && item.status == Status::Running;
    let (label, help) = if main.is_slow_to_arrive(&item.id) {
        ("Sending message", "Sending message")
    } else if unread && !main.is_on_its_way(&item.id) {
        (
            "Waiting to be read",
            "Waiting for the agent to read this. It reads new messages between steps, after a \
             running command finishes.",
        )
    } else {
        return None;
    };
    let dots = [0.0, 0.16, 0.32].map(|delay| {
        el().size(4.0, 4.0)
            .radius(2.0)
            .fill(look.muted)
            // The row says it: so Rune can step a dot without a frame.
            .a11y_hidden()
            .cycle(blink(delay))
    });
    let dots = row()
        .key("pending")
        .role("img")
        .label(label)
        .help(help)
        .gap(3.0)
        .items_center()
        .children(dots);
    Some(dots)
}

/// `bubble` at the right of its line, and `dots` in the free room at its left, level with its
/// last lines: the message does not move as they come and go.
pub(crate) fn beside(bubble: El, dots: Option<El>, high: f32) -> El {
    let dots = dots.map(|dots| col().h(high).mt(-high).mr(8.0).justify_center().child(dots));
    // Keyed: what comes before a message in its column must not move what is in it.
    row()
        .key("bubble-line")
        .w_full()
        .justify_end()
        .items_end()
        .children(dots)
        .child(bubble)
}

/// The word under a message that did not come to its end (`UserMessageProjectedStatus`).
pub(crate) fn ended(look: &Look, item: &Item) -> Option<El> {
    let ending = item.ending?;
    let color = match ending {
        Ending::Failed => look.failed,
        Ending::Interrupted | Ending::Cancelled => look.faint,
    };
    let word = text(ending.label()).font(TINY).color(color);
    Some(word.key("ended").pr(4.0))
}

/// The word under a reply that a stop cut off and that has no row of its own to say it in
/// (`AssistantTimelineRow`).
pub(crate) fn cut_off(look: &Look, item: &Item) -> Option<El> {
    let word = ended(look, item).filter(|_| item.ending == Some(Ending::Interrupted))?;
    Some(word.mt(6.0))
}

/// What the time of a steer says.
pub(crate) fn steer_about(steer: Steer) -> &'static str {
    match steer {
        Steer::Sent => "Steered the active turn",
        Steer::Promoted => "Originally queued, then promoted to steer the active turn",
    }
}

/// How much of a long message a fold leaves in sight (the web app's `max-h-44`). A message is
/// folded when its words are at least twice as tall (`useTallEnoughToFold`).
const FOLDED: f32 = 176.0;

/// What a message is taken for before its words were laid out once, from its letters: the first
/// frame of a long one is folded then.
fn likely_long(words: &str) -> bool {
    // About as many letters as a line of the bubble holds.
    const WIDE: usize = 68;
    let lines = |line: &str| line.chars().count().div_ceil(WIDE).max(1);
    words.lines().map(lines).sum::<usize>() >= 16
}

/// The words of a sent message, which say how tall they are, cut down while `folded`.
fn measured(body: El, id: &str, long: bool, folded: bool) -> El {
    let id = id.to_owned();
    let words = col()
        .key("words")
        .on_layout_tx(
            move |app: &mut App, [_, _, _, height]: [f32; 4], tx: &mut Tx| {
                let tall = height >= 2.0 * FOLDED;
                if let Some(main) = app.main_mut() {
                    main.tall.insert(id.clone(), tall);
                }
                if tall == long {
                    tx.live_only();
                }
            },
        )
        .child(body);
    let held = col().child(words);
    if folded {
        held.max_h(FOLDED).clip_fade_linear(0.0, 0.0, 0.0, 28.0)
    } else {
        held
    }
}

/// How much of its row the bubble of a sent message takes at most, and its room at each side.
const BUBBLE: f32 = 0.8;
const BUBBLE_SIDE: f32 = 14.0;

fn own(
    item: &Item,
    shown: &Shown,
    words: &str,
    context: &Value,
    author: &Author,
    attached: &[Attached],
) -> El {
    let look = shown.look;
    let (above, name) = match author {
        Author::T3Code => (Some("Sent by talia".to_owned()), "talia".to_owned()),
        Author::Guest(name) => (Some(name.clone()), format!("{name} (guest)")),
        _ => (None, "You".to_owned()),
    };
    let above = above.map(|above| text(above).font(TINY).color(look.muted));
    let measure = shown.links.tall.get(&item.id).copied();
    let long = measure.unwrap_or_else(|| likely_long(words));
    // What was sent without words shows alone, without a bubble around it; so do files whose
    // names are all the words there are.
    let cards = !matches!(author, Author::Guest(_)) && events::only_files(words, context, attached);
    let bubble = (!words.trim().is_empty() && !cards).then(|| {
        let body = body(item, shown, words, context);
        let body = navigate_view::found(look, body, &item.id, shown);
        let body = measured(body, &item.id, long, long && !shown.open);
        let toggles = item.id.clone();
        let more = long.then(|| {
            let words = if shown.open {
                "Show less"
            } else {
                "Show full message"
            };
            row().mt(6.0).justify_end().child(
                link_button(look, "full", words, words.to_owned())
                    .expanded(shown.open)
                    .on_press(move |app: &mut App, tx: &mut Tx| {
                        rows::toggle(app, tx, &toggles);
                    }),
            )
        });
        look.bubble_face(
            col()
                // Files that are folded or not come before it, and it stays the same bubble.
                .key("bubble")
                .role("article")
                .label(name)
                .max_w_frac(BUBBLE)
                .px(BUBBLE_SIDE)
                .py(10.0)
                .radius(14.0),
        )
        .child(body)
        .children(more)
    });
    // Without a bubble the dots have a line of their own, under what was sent.
    let dots = pending(look, item, shown.links);
    let (bubble, bare) = match bubble {
        Some(bubble) => (Some(beside(bubble, dots, 44.0)), None),
        None => (None, dots.map(|dots| row().justify_end().child(dots))),
    };
    let (plain, _) = events::chips(words, context, attached);
    let thread = shown.beside.or_else(|| shown.links.thread_id());
    let thread = thread.unwrap_or_default();
    let mut row = col().hover_group();
    if words.contains("![") {
        let (id, of) = (item.id.clone(), shown.beside.map(str::to_owned));
        row = row.on_layout(move |app: &mut App, [_, _, wide, _]: [f32; 4]| {
            if let Some(main) = app.main_mut() {
                main.seen_mut().set_room(of.as_deref(), &id, wide);
            }
        });
    }
    row.pt(24.0)
        .gap(8.0)
        .items_end()
        .children(above)
        .children(media::above(
            look,
            attached,
            shown.pictures,
            &item.id,
            shown.aside.events.files,
            (shown.links, shown.beside),
            |file, total| recording_view::sent(look, shown.links, thread, file, total),
        ))
        .children(bubble)
        .children(bare)
        .children(held(shown, &item.id, context))
        .children(diff_comments::sent(look, context))
        .children(ended(look, item))
        .children(under(
            shown,
            Some(rows::sent_actions(item, &plain, shown, None)),
        ))
}

/// The words of a message as Markdown, with its quotes as cards and its context as chips.
fn body(item: &Item, shown: &Shown, words: &str, context: &Value) -> El {
    let look = shown.look;
    // What the find in the thread looks for, and which of this item's hits it is at.
    let find = shown.links.navigate.find.as_ref();
    let find = find.filter(|_| shown.beside.is_none());
    let finding = Finding {
        looked: find.and_then(|find| find.marked()),
        at: find
            .filter(|find| find.row.as_deref() == Some(item.id.as_str()))
            .and_then(|find| find.hit.as_ref().map(|hit| hit.occurrence)),
        seen: Cell::new(0),
    };
    let count = Cell::new(0);
    let part = |part: &str| {
        let index = count.replace(count.get() + 1);
        written(item, shown, index, part, context, &finding)
    };
    let drawn = |words: &str| quotes_view::sent(look, words, &part).unwrap_or_else(|| part(words));
    // What it replies to is a card over its words.
    let (replies, rest) = reply::sent(words, context);
    if replies.is_empty() {
        return drawn(words);
    }
    let cards = replies.into_iter().enumerate();
    let rest = rest.trim();
    col()
        .gap(10.0)
        .selection_group(true)
        .children(cards.map(|(at, record)| reply_view::card(look, at, record)))
        .children((!rest.is_empty()).then(|| drawn(rest)))
}

struct Finding<'a> {
    looked: Option<&'a str>,
    at: Option<u64>,
    /// The hits of the parts that went before.
    seen: Cell<u64>,
}

/// The pictures and files the message of this row has.
fn carried(item: &Item) -> Vec<Attached> {
    match &item.kind {
        Kind::User { attachments, .. } => attached::attached(attachments),
        _ => Vec::new(),
    }
}

/// One stretch of a message's words: what it says between its quotes.
fn written(
    item: &Item,
    shown: &Shown,
    index: usize,
    words: &str,
    context: &Value,
    finding: &Finding,
) -> El {
    let (look, main, beside) = (shown.look, shown.links, shown.beside);
    let words = &*main.relabelled(words);
    let attached = carried(item);
    let pictures = shown.pictures;
    let cwd = main.folder_of(beside).unwrap_or_default();
    let skill = |name: &str| main.called(beside, name);
    let known = sent::Known {
        cwd: &cwd,
        skill: &skill,
    };
    let sent = sent::sent(words, context, &attached, known, |opens| {
        target(item, opens, &attached, pictures).is_some()
    });
    // The chips' signs: of the file, or of a skill.
    let mut signs: BTreeMap<String, &'static rune::Icon> = (sent.files.iter())
        .filter_map(|url| {
            let target = file_link::target(url, &cwd)?;
            Some((url.clone(), file_icons::sign_of(&target.path)?))
        })
        .collect();
    for (url, opens) in &sent.chips {
        let sign = match opens {
            Opens::File(path) => file_icons::sign_of(path),
            Opens::Picture(_) => Some(&icons::PICTURE),
            Opens::Attachment(id) => {
                let file = attached.iter().find(|one| one.id == *id);
                file.map(|file| file_icons::sign_of(&file.name).unwrap_or(&icons::FILE))
            }
            _ => url.starts_with(sent::SKILL).then_some(&icons::TOOL),
        };
        signs.extend(sign.map(|sign| (url.clone(), sign)));
    }
    let chips: BTreeMap<String, String> = (sent.chips.iter())
        .filter_map(|(url, opens)| {
            let target = target(item, opens, &attached, pictures)?;
            Some((url.clone(), target))
        })
        .collect();
    let key = format!("sent:{}:{index}", item.id);
    let room = main.seen().room(beside, &item.id) * BUBBLE - 2.0 * BUBBLE_SIDE;
    let folder = main.picture_folder(beside);
    let folder = folder.as_deref();
    let lined = media::lined::lined(look, &sent.markdown, main, &item.id, beside, folder, room);
    let marked = lined.as_ref().map_or(&*sent.markdown, |lined| &lined.words);
    let written = tables::markdown(marked, false)
        .key(key.clone())
        .style(look.markdown.clone())
        .selectable(true)
        // As typed: a new line is a new line, and a tag is its letters.
        .hard_breaks(true)
        .html_as_text(true)
        .wrap_anywhere(true);
    let written = look
        .typeset(written, &sent.markdown)
        // The web app reads no math in a user's words.
        .math_renderer(|_, _| None)
        .inline_math_renderer(|_, _| None);
    let written = match finding.looked {
        Some(looked) => {
            let mut before = finding.seen.get();
            let at = finding.at;
            let marked =
                navigate_view::marked(look, written, &sent.markdown, looked, at, &mut before);
            finding.seen.set(before);
            marked
        }
        None => written,
    };
    let chips = Rc::new(chips);
    let stands = Said {
        item: Some(&item.id),
        beside: shown.beside,
    };
    let written = links_view::wire_with(look, main, stands, words, written, chips, signs, opened);
    let markdown = &sent.markdown;
    let written = media::inline(look, written, &item.id, markdown, main, beside, folder);
    let written = match lined {
        Some(lined) => lined.written(look, written, main.seen(), &item.id, beside, folder),
        None => written,
    };
    let written = code_blocks_view::frames(
        written,
        look,
        &key,
        &sent.markdown,
        false,
        &main.code_blocks,
    )
    .build(&look.kit)
    // It makes itself a group, and a selection would end with the message.
    .selection_group(false);
    let mut part = col().key(format!("sent-{index}")).child(written);
    // It may name a skill that only the folder's own list has.
    let names = sent::named(words).next().is_some();
    if !sent.markdown.contains("![") {
        if names {
            let of = beside.map(str::to_owned);
            part = part.on_mount(move |app: &mut App, _| {
                let now = app.now;
                if let Some(main) = app.main_mut() {
                    main.want_skills(of.as_deref(), now);
                }
            });
        }
        return part;
    }
    // What it names is got when it is on screen, as an answer's pictures are.
    let (again, of) = (item.id.clone(), beside.map(str::to_owned));
    let (id, shown_beside) = (item.id.clone(), of.clone());
    let name = viewer::kept(beside, &format!("sent:{id}:{index}"));
    let (laid, laid_beside, laid_name) = (id.clone(), of.clone(), name.clone());
    let part = part
        .on_mount(move |app: &mut App, _| {
            let now = app.now;
            if let Some(main) = app.main_mut() {
                main.retry_answer_media(of.as_deref(), &again);
                if names {
                    main.want_skills(of.as_deref(), now);
                }
            }
        })
        .on_layout(move |app: &mut App, _| {
            if let Some(main) = app.main_mut()
                && main.seen().sees(&laid_name)
            {
                main.want_answer_media_of(laid_beside.as_deref(), &laid);
            }
        });
    let (near_of, near) = (shown_beside.clone(), id.clone());
    let want = move |main: &mut Main| main.want_answer_media_of(shown_beside.as_deref(), &id);
    // Beyond the screen its pictures only.
    let part = viewer::when_near(main, part, name.clone(), move |main| {
        main.want_answer_pictures_of(near_of.as_deref(), &near);
    });
    media::in_sight(main, part, vec![name], want)
}

/// What a chip opens, as [`opened`] reads it; none when a press would do nothing.
fn target(
    item: &Item,
    opens: &Opens,
    attached: &[Attached],
    pictures: &HashMap<String, Loaded>,
) -> Option<String> {
    Some(match opens {
        Opens::Nothing | Opens::Gone => return None,
        Opens::File(path) => format!("file {path}"),
        Opens::Thread(id) => format!("thread {id}"),
        Opens::Page(url) => format!("page {url}"),
        // It opens once its pixels are here.
        Opens::Picture(id) => match pictures.get(id) {
            Some(Loaded::Ready(_)) => format!("picture {id}"),
            _ => return None,
        },
        Opens::Details => format!("held {}", item.id),
        Opens::Attachment(id) => {
            // The name is the tab's; an id has no space.
            let one = attached.iter().find(|one| one.id == *id)?;
            format!("attachment {id} {}", one.name)
        }
    })
}

/// A press on a chip of a sent message.
pub(crate) fn opened(app: &mut App, target: &str, tx: &mut Tx) {
    let Some(main) = app.main_mut() else {
        return;
    };
    match target.split_once(' ') {
        Some(("file", path)) => {
            if !main.open_link(path) {
                main.notify(Notice::error("Unable to open link").text(path.to_owned()));
            }
        }
        Some(("thread", id)) if main.view.shell.thread(id).is_some() => {
            crate::composer::follow(main, tx, |main| main.open_thread(id));
        }
        Some(("thread", _)) => {
            main.notify(Notice::error("Thread not found"));
        }
        Some(("page", url)) => {
            if tx.open_url(url).is_err() {
                main.notify(Notice::error("Unable to open link").text(url.to_owned()));
            }
        }
        Some(("picture", id)) => main.open_picture(&Origin::Attachment(id.to_owned())),
        Some(("held", item)) => main.toggle(&held_key(item)),
        Some(("attachment", which)) => {
            if let Some((id, name)) = which.split_once(' ') {
                main.open_attachment(id, name);
            }
        }
        _ => {}
    }
}

/// An answer's words with the names of skills as chips, and what a press on one needs.
pub(crate) fn chipped<'a>(
    shown: &Shown,
    words: &'a str,
) -> (Cow<'a, str>, BTreeMap<String, &'static rune::Icon>) {
    let named = &shown.aside.events.named;
    let title = |wanted: &str| {
        let one = named.iter().find(|(_, name)| name == wanted);
        one.map(|(title, _)| title.clone())
    };
    if named.is_empty() {
        return (Cow::Borrowed(words), BTreeMap::new());
    }
    let (words, names) = sent::answered(words, &title);
    let signs = names
        .into_iter()
        .map(|name| (format!("{}{name}", sent::SKILL), &icons::TOOL))
        .collect();
    (words, signs)
}

/// A press on a skill's chip of this item's words shows what the skills are for.
pub(crate) fn chips_of(
    item: &str,
    signs: &BTreeMap<String, &'static rune::Icon>,
) -> Rc<BTreeMap<String, String>> {
    let target = format!("held {item}");
    let chips = signs.keys().map(|url| (url.clone(), target.clone()));
    Rc::new(chips.collect())
}

/// An answer, and under it the skills it names once one of their chips is pressed.
pub(crate) fn answered(shown: &Shown, item: &str, words: &str, answer: El) -> El {
    // The skills of the folder are asked for where words may name one.
    if !words.contains('$') {
        return answer;
    }
    let beside = shown.beside.map(str::to_owned);
    col()
        .child(answer)
        .children(held(shown, item, &Value::Null))
        .on_mount(move |app: &mut App, _| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.want_skills(beside.as_deref(), now);
            }
        })
}

/// The terminal's lines and the parts of pages a message took along, once its chip is pressed.
fn held(shown: &Shown, item: &str, context: &Value) -> Vec<El> {
    if !shown.aside.events.held {
        return Vec::new();
    }
    let look = shown.look;
    let named = (shown.aside.events.named.iter()).map(|(title, name)| events::Held {
        title: title.clone(),
        note: String::new(),
        code: String::new(),
        skill: Some(name.clone()),
        annotation: None,
    });
    let held = events::held(context).into_iter().chain(named).enumerate();
    let told = annotation_card::fold_key(item);
    held.map(|(index, mut held)| {
        if let Some(card) = &held.annotation {
            let attachment = card.attachment.as_ref();
            let picture = match attachment.and_then(|id| shown.pictures.get(id)) {
                Some(Loaded::Ready(picture)) => Some(picture.pixels()),
                _ => None,
            };
            let open = shown.aside.events.told;
            let drawn = col()
                .key(format!("held:{index}"))
                .role("article")
                .label(card.title.clone())
                .w(440.0)
                .max_w_frac(0.8)
                .px(12.0)
                .py(8.0)
                .gap(4.0)
                .radius(values::ROW_CARD)
                .border(1.0, look.line)
                .children(annotation_card::parts(look, card, picture, open, &told));
            let ids = attachment.into_iter().cloned().collect();
            return media::sent_in_sight(shown.links, drawn, shown.beside, ids);
        }
        let mut instructions = None;
        if let Some(name) = &held.skill {
            let skill = (shown.aside.events.skills.iter()).find(|one| one.0 == *name);
            let about = skill.and_then(|skill| skill.1.clone());
            held.note =
                about.unwrap_or_else(|| "No description is available for this skill.".to_owned());
            instructions = skill.and_then(|skill| skill.2.clone()).map(|path| {
                let button = Button::new("View instructions")
                    .variant(Variant::Secondary)
                    .size(Size::Micro)
                    .build(look.paint())
                    .on_press(move |app: &mut App| {
                        if let Some(main) = app.main_mut()
                            && !main.open_link(&path)
                        {
                            main.notify(Notice::error("Unable to open link").text(path.clone()));
                        }
                    })
                    .key(format!("instructions:{index}"))
                    .label("View instructions");
                rune::row().child(button)
            });
        }
        let note = (!held.note.is_empty())
            .then(|| text(held.note).font(SMALL).color(look.text).wrap_anywhere());
        let code = (!held.code.is_empty()).then(|| {
            text(held.code)
                .font(SMALL.mono().lh(18.0))
                .color(look.muted)
                .wrap_anywhere()
                .selectable(true)
        });
        col()
            .key(format!("held:{index}"))
            .role("article")
            .label(held.title.clone())
            .max_w_frac(0.8)
            .px(12.0)
            .py(8.0)
            .gap(4.0)
            .radius(values::ROW_CARD)
            .border(1.0, look.line)
            .child(text(held.title).font(TINY).color(look.muted))
            .children(note)
            .children(code)
            .children(instructions)
    })
    .collect()
}

/// What an agent or a scheduled task sent is one line until it is opened, so that the user's own
/// messages stay easy to find.
fn folded(item: &Item, shown: &Shown, words: &str, context: &Value, author: &Author) -> El {
    let look = shown.look;
    let (sign, name) = match author {
        Author::Automation(_) => (&icons::CLOCK, "Automation".to_owned()),
        _ => {
            let title = shown.aside.events.sender.clone();
            (
                &icons::MESSAGES,
                title.unwrap_or_else(|| "Agent".to_owned()),
            )
        }
    };
    let (plain, _) = events::chips(words, context, &carried(item));
    let first = plain.lines().map(str::trim).find(|line| !line.is_empty());
    let named = shown.aside.events.task.as_deref();
    let summary = named.or(first).unwrap_or_default().to_owned();
    let copied = plain.clone();
    let toggles = item.id.clone();
    let head = row()
        .key("fold-message")
        .role("button")
        .focusable(true)
        .label(format!("{name}: {summary}"))
        .expanded(shown.open)
        .px(14.0)
        .py(10.0)
        .gap(8.0)
        .radius(14.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| rows::toggle(app, tx, &toggles))
        .child(icon(sign, 16.0).color(look.muted))
        .child(
            text(name.clone())
                .font(SMALL)
                .color(look.muted)
                .max_w_frac(0.5)
                .truncate(),
        )
        .child(
            text(summary)
                .font(SMALL)
                .color(look.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(
            icon(
                if shown.open {
                    &icons::CHEVRON_UP
                } else {
                    &icons::CHEVRON_DOWN
                },
                14.0,
            )
            .color(look.muted),
        );
    // Open, the message takes the whole line, so the dots stand in its head.
    let dots = pending(look, item, shown.links);
    let (head, dots) = match dots {
        Some(dots) if shown.open => (head.child(dots), None),
        dots => (head, dots),
    };
    let inside = shown.open.then(|| {
        let body = body(item, shown, words, context);
        col()
            .px(14.0)
            .pb(12.0)
            .child(navigate_view::found(look, body, &item.id, shown))
    });
    // What opens where the message came from stands with the buttons under it.
    let origin = match author {
        Author::Automation(Some(task)) => {
            let task = task.clone();
            Some(
                link_button(
                    look,
                    "open-automation",
                    "Open automation",
                    "Open automation".to_owned(),
                )
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.open_task(&task);
                    }
                }),
            )
        }
        Author::Agent(sender) if shown.aside.events.opens => {
            let thread = sender.thread.clone().unwrap_or_default();
            Some(
                link_button(look, "open-sender", "Open thread", "Open thread".to_owned()).on_press(
                    move |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.open_thread(&thread);
                        }
                    },
                ),
            )
        }
        _ => None,
    };
    // A scheduled task's long prompt has them once it is open.
    let actions = (shown.open || !matches!(author, Author::Automation(_)))
        .then(|| rows::sent_actions(item, &copied, shown, origin));
    let actions = under(shown, actions);
    let bubble = look
        .bubble_face(
            col()
                // Files that are folded or not come before it, and it stays the same bubble.
                .key("bubble")
                .role("article")
                .label(name)
                // A truncated line has no width of its own: the bubble takes what it may.
                .w_frac(0.8)
                .radius(14.0),
        )
        .child(head)
        .children(inside);
    col()
        .hover_group()
        .pt(12.0)
        .pb(if actions.is_some() { 0.0 } else { 16.0 })
        .gap(8.0)
        .items_end()
        .child(beside(bubble, dots, 36.0))
        .children(ended(look, item))
        .children(held(shown, &item.id, context))
        .children(diff_comments::sent(look, context))
        .children(actions)
}

/// A thread the agent made: a line among its work, and after the turn a card under the answer.
pub fn created(look: &Look, item: &Item, card: bool, opens: bool) -> El {
    let Kind::Created { thread, title } = &item.kind else {
        return col();
    };
    let label = match title {
        Some(title) => format!("Open {title}"),
        None => "Open created thread".to_owned(),
    };
    let thread = thread.clone();
    let open = move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.open_thread(&thread);
        }
    };
    if !card {
        let title = title.as_deref().unwrap_or_default();
        let button = opens.then(|| {
            link_button(look, "open-chat", "Open chat", label.clone()).on_press(open.clone())
        });
        return row()
            .key("created")
            .gap(8.0)
            .items_center()
            .child(line(look, &icons::MESSAGES, "Created thread", title).min_w(0.0))
            .child(col().grow(1.0))
            .children(button);
    }
    let button = opens.then(|| {
        Button::new("Open chat")
            .variant(Variant::Secondary)
            .size(Size::Micro)
            .build(look.paint())
            .on_press(open)
            .key("open-chat")
            .label(label)
    });
    col().pb(12.0).child(
        row()
            .key("created-card")
            .padding(12.0)
            .gap(12.0)
            .items_center()
            .radius(values::CARD)
            .fill(look.raised)
            .border(1.0, look.line)
            .child(icon(&icons::MESSAGES, 16.0).color(look.muted))
            .child(
                text(title.clone().unwrap_or_else(|| "Created thread".to_owned()))
                    .font(SMALL_MEDIUM)
                    .color(look.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
            .children(button),
    )
}

/// The line a turn starts with when something other than the user started it, and what it opens
/// to.
pub fn woken(item: &Item, wake: &Wake, shown: &Shown) -> El {
    let look = shown.look;
    let sign = if wake.pulls.is_empty() {
        rows::wake_icon(wake)
    } else {
        &icons::BELL
    };
    let ink = match wake.failed {
        true => look.failed.alpha(0.45),
        false => look.muted,
    };
    let toggles = item.id.clone();
    // Several pull requests read as a count on the line; the name still lists each one.
    let spoken = match wake.pulls.len() {
        0 | 1 => wake.words.clone(),
        _ => {
            let each = wake.pulls.iter().map(pull_words);
            let each = each.collect::<Vec<_>>().join("; ");
            format!("{}; {each}", wake.words)
        }
    };
    let head = rows::work_line(sign, ink)
        .key("work")
        .grow(1.0)
        .min_w(0.0)
        .role("button")
        .focusable(true)
        .label(spoken)
        .expanded(shown.open)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| rows::toggle(app, tx, &toggles))
        .child(
            text(wake.words.as_str())
                .font(WORK)
                .color(look.muted)
                .min_w(0.0)
                .truncate(),
        );
    let child = wake.child.clone().filter(|_| shown.aside.events.opens);
    let child = child.map(|thread| {
        link_button(
            look,
            "open-subagent",
            "Open subagent",
            "Open subagent thread".to_owned(),
        )
        .on_secondary_press(crate::small_menu_view::side(&thread))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_subagent(&thread);
            }
        })
    });
    let detail = shown.open.then(|| {
        let detail = match wake.pulls.is_empty() {
            true => rows::prose(look, &wake.body),
            false => col()
                .gap(8.0)
                .children(wake.pulls.iter().map(|pull| pull_news(look, pull))),
        };
        col().pl(24.0).pt(6.0).pb(14.0).child(detail)
    });
    col()
        .child(row().gap(8.0).items_center().child(head).children(child))
        .children(detail)
}

fn pull_words(pull: &PullNews) -> String {
    let facts = pull.facts.iter().map(|(fact, _)| fact.as_str());
    format!("#{}: {}", pull.number, facts.collect::<Vec<_>>().join(", "))
}

/// One pull request in an opened row: its number, then its facts in words.
fn pull_news(look: &Look, pull: &PullNews) -> El {
    let words = pull_words(pull);
    let mut from = words.find(": ").map_or(0, |at| at + 2);
    let mut spans = Vec::new();
    for (fact, failed) in &pull.facts {
        if *failed {
            spans.push(Span::new(from, from + fact.len()).color(look.failed));
        }
        from += fact.len() + 2;
    }
    let detail = pull.detail.as_deref();
    col()
        .gap(4.0)
        .child(text(words).font(SMALL).color(look.text).wrap().spans(spans))
        .children(detail.map(|detail| rows::prose(look, detail)))
}
