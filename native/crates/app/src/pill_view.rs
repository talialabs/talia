//! The pill over the message field (refurnish's `ComposerActivityPill`): one line that says what
//! the thread does, which opens upward to what there is of it. What it says is decided in
//! [`crate::app::pill`]; the box that glides is [`talia_native_parts::surface`].

use std::cell::RefCell;

use rune::{Cx, El, Icon, ScrollSpec, Shadow, TextStyle, Tx, col, el, icon, row, text};
use talia_native_client::background::{Line, elapsed_seconds};
use talia_native_client::doing::{Changed, Step};
use talia_native_client::thread::Kind;
use talia_native_client::thread::agent::State;
use talia_native_client::thread::panel::Line as Helper;
use talia_native_client::time::Millis;
use talia_native_client::work::seen_from;

use crate::app::pill::{About, Face};
use crate::app::pill_notices::Over;
use crate::app::right::Surface;
use crate::app::{App, Main};
use crate::look::{Look, TINY, TINY_MEDIUM, mixed};
use crate::notices_over_view::{self, Said};
use crate::{
    action_view, approval, ask, background_view, diff_stat, icons, link_card, navigate_view,
    secret_card, task_line_view,
};

/// What draws the window, for the parts of a pane that ask where they lie.
pub(crate) type Frame<'a> = RefCell<&'a mut Cx<App>>;

/// How high the closed pill is, and how far it stands over the message field.
const HIGH: f32 = 32.0;
const OVER: f32 = 8.0;
/// What is over the field's card in its own part, where nothing stands over it.
const LANE: f32 = 6.0;
/// What the conversation leaves free at its end while a pill stands there. It is as high as the line
/// under an answer (`rows::meta` with its room), which takes its place when the turn ends: the end
/// of a long conversation stays where it is.
pub(crate) const ROOM: f32 = 36.0;

/// The same for a pill, or its line, that is so high.
pub(crate) fn room_for(high: f32) -> f32 {
    ROOM - HIGH + high.max(HIGH)
}

/// How wide it opens: with a command or something in the background, and without.
const WIDE: f32 = 352.0;
const NARROW: f32 = 308.0;
/// Something that the user has to do.
const WIDEST: f32 = 460.0;

/// In a pane with less room than this over the field, what does not wait for an answer scrolls with
/// the words.
const LOW: f32 = 280.0;
/// What stays of the words however much stands under them.
const WORDS: f32 = 56.0;
/// How high what is pressed and what steps back are taken for, until they have been laid out.
const FOOT: f32 = 84.0;
const BEHIND: f32 = 35.0;

/// It is never lower than this, whatever the pane's height.
const LEAST: f32 = 96.0;

/// The notice of a lost connection comes over what is asked where there is so much room for it. It
/// scrolls in what there is, so its own size never moves it from there.
const AWAY: f32 = 100.0;

/// Over the heading of a new thread it has this much room: its line with three buttons is 94 high in
/// a narrow pane. Where there is less it stands over the field and the page makes room.
const OVER_HEADING: f32 = 120.0;
/// So much of what is opened can be seen over that heading at least.
const LITTLE: f32 = 24.0;
/// How far it stands over that heading.
const OFF_HEADING: f32 = 10.0;

/// A name longer than this is cut.
const LONGEST: f32 = 280.0;

/// What the user has to do is cut there, and is not said where the field is narrower than this.
const SENTENCE: f32 = 360.0;
const TOLD_FROM: f32 = 380.0;

/// More subagents than this are listed in their panel.
const HELPERS: usize = 4;

const COMMAND: TextStyle = TextStyle::new(11.0, 400.0).mono();

/// The pill of the pane, to be put right above the part with the message field. It takes no room there.
pub(crate) fn view(app: &App, cx: &Frame, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    (main.pill.surface).belongs_to(main.thread_id().unwrap_or_default());
    let face = main.pill_face(app.now);
    let open = face
        .as_ref()
        .is_some_and(|face| main.pill_is_open(face.about));
    let mut cx = cx.borrow_mut();
    let sizes = Sizes::of(main, &cx);
    let content = face.as_ref().map(|face| {
        let mut front = match face.about {
            About::Notice(over) => notices_over_view::said(app, look, main, over),
            _ => None,
        };
        let named = match (face.about, &front) {
            // Its words take the place of what was done, and do not come into an empty pill.
            (About::Notice(Over::Stop), Some(said)) if !said.alert => name(main, About::Work),
            // The same notice of another thread, or one that goes on, has other buttons.
            (About::Notice(over), Some(said)) => format!(
                "notice:{over:?}:{}:{}",
                main.thread_id().unwrap_or_default(),
                said.title.replace('/', " ")
            ),
            _ => name(main, face.about),
        };
        // What it says beside this one.
        let many = main.over_notices(app.now).len() > 1
            || main.pill_ask().is_some()
            || main.work_face(app.now).is_some();
        // Asked before its body goes into the opened pill, which can be closed again too.
        let turns = open || many || front.as_ref().is_some_and(Said::has_more);
        let more = open.then(|| {
            let whole = front.as_mut().and_then(|said| said.whole(look));
            more(app, look, main, face, whole, (room(look, main), sizes))
        });
        let more = match cx.is_reduced_motion() {
            true => more,
            false => main.pill.surface.opens(more),
        };
        let content = measured(col(), main, face.about, false)
            .items_center()
            .children(more)
            .child(match (face.about, &mut front) {
                (About::Notice(_), Some(said)) => {
                    notice(look, main, said, face, open, turns, app.now)
                }
                _ => {
                    let unseen = open && asks(face.about) && !away_over(main, sizes);
                    let away = main.connection_banner().filter(|_| unseen);
                    let away = away.map(|said| said.title);
                    closed(look, main, face, open, away, app.now)
                }
            });
        (named, content)
    });
    let frame = dressed(look, col().role("group").label("Activity"), open);
    let corner = if open { OPEN_ROUND } else { HIGH / 2.0 };
    let (name, content) = content.unzip();
    let content = name.as_deref().zip(content);
    let pill = main
        .pill
        .surface
        .draw(*cx, &main.pill_key(), frame, corner, content);
    let told = { main.over_notices(app.now).into_iter() }
        .filter_map(|over| notices_over_view::said(app, look, main, over))
        .map(|said| said.told());
    col().w_full().h(0.0).children(told).child(
        col()
            .key("pill-place")
            .pin(Some(0.0), None, Some(0.0), Some(OVER - LANE))
            // As wide as the message field at most: beside it lies the details' card.
            .pl(main.lane_pad())
            .pr(main.lane_pad() + 8.0)
            .items_center()
            .child(col().w_full().max_w(look.column).child(pill)),
    )
}

/// The pill, or its `line`, says how high it is: the conversation leaves as much room at its end.
fn measured(part: El, main: &Main, about: About, line: bool) -> El {
    let pane = main.pane();
    part.on_layout_tx(
        move |app: &mut App, [_, _, _, high]: [f32; 4], tx: &mut Tx| {
            let now = app.now;
            let other = { app.main_with_mut(pane) }.and_then(|main| {
                main.in_pane(pane, |main| main.pill_is_high(about, line, high, now, tx))
            });
            if other != Some(true) {
                tx.live_only();
            }
        },
    )
}

/// The corner of the opened pill.
const OPEN_ROUND: f32 = 18.0;

/// The ground of the pill, its line and its shadow.
fn dressed(look: &Look, pill: El, open: bool) -> El {
    let shadow = |y, blur, dense| Shadow {
        y,
        blur,
        color: rune::Color::BLACK.alpha(dense),
        ..Shadow::default()
    };
    pill.fill(mixed(look.panel, look.text, 0.046))
        .border(1.0, look.text.alpha(0.1))
        .box_shadow(match open {
            true => shadow(4.0, 18.0, 0.13),
            false => shadow(2.0, 8.0, 0.07),
        })
}

/// A card that looks as the opened pill does, where there is none.
pub(crate) fn as_opened(look: &Look, card: El) -> El {
    dressed(look, card, true).radius(OPEN_ROUND)
}

fn name(main: &Main, about: About) -> String {
    match about {
        // Another question is another content, which stands still before it takes an answer.
        About::Asked => main.asks().map_or_else(
            || "asked".to_owned(),
            |(asked, ask, _)| format!("asked:{}", ask::named(asked, ask.index)),
        ),
        About::Approval => match main.pill_ask() {
            Some(shown) => format!("approval:{}", shown.waits.request),
            None => "approval".to_owned(),
        },
        About::Card => match main.pill_card() {
            Some(item) => format!("card:{}", item.id),
            None => "card".to_owned(),
        },
        About::Answered => "answered".to_owned(),
        About::Notice(over) => format!("notice:{over:?}"),
        About::ForUser => match main.to_do_in_pill() {
            Some((request, need)) => action_view::named(&request, &need),
            None => "for-user".to_owned(),
        },
        About::Work => "work".to_owned(),
        About::Changed => "changed".to_owned(),
    }
}

/// How long the pill has to stand still before a press of the pointer answers in it, in seconds:
/// what came under a hand on its way was not meant.
const STILL_FOR: f64 = 0.5;

/// Whether the pill of this pane has stood still for that long.
pub(crate) fn is_still(main: &Main, clock: f64) -> bool {
    let since = main.pill.surface.still_since(clock);
    since.is_some_and(|since| clock - since >= STILL_FOR)
}

/// [`once_still`] for what also stands elsewhere, where nothing moves it under a hand.
pub(crate) fn still_where(
    in_pill: bool,
    act: impl Fn(&mut App, &mut Tx) + Clone + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    let still = once_still(act.clone());
    move |app, tx| match in_pill {
        true => still(app, tx),
        false => act(app, tx),
    }
}

/// What answers in the pill, once it has stood still for a moment.
pub(crate) fn once_still(
    act: impl Fn(&mut App, &mut Tx) + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app, tx| {
        let clock = tx.clock();
        let still = app.main().is_some_and(|main| is_still(main, clock));
        // A key, or what reads the screen aloud, presses at no place; a key has its own time.
        if still || tx.press_point().is_none() {
            act(app, tx);
        }
    }
}

/// How wide the message field is, as far as it has been laid out. The line of the pill is as wide, and
/// is read in the drawing itself: the conversation's size is heard a frame later, and the pill would be
/// made for a pane that is no more.
pub(crate) fn room(look: &Look, main: &Main) -> f32 {
    let line = rune::memo::layout_size(&format!("{}-place", main.pill_key()));
    if let Some([wide, _]) = line.filter(|[wide, _]| *wide > 0.0) {
        return wide.clamp(1.0, look.column);
    }
    match main.navigate.size.0 {
        wide if wide > 0.0 => (wide - 2.0 * main.lane_pad() - 8.0).clamp(1.0, look.column),
        _ => look.column,
    }
}

/// Its one line, which opens and closes it. `away`: there is no connection, and no room to say so
/// above. Its sign says it then, as anything beside the words would move them.
fn closed(
    look: &Look,
    main: &Main,
    face: &Face,
    open: bool,
    away: Option<String>,
    now: Millis,
) -> El {
    let about = face.about;
    let sign = match about {
        _ if away.is_some() => Some(icon(&icons::CLOUD, 14.0).color(look.waiting)),
        About::Approval => Some(icon(&icons::GUARDED, 14.0).color(look.waiting)),
        About::Asked => Some(icon(&icons::QUESTION, 14.0).color(look.working)),
        About::Card => Some(
            icon(
                match main.pill_card().map(|item| &item.kind) {
                    Some(Kind::Link(_)) => &icons::LINK,
                    _ => &icons::KEY,
                },
                14.0,
            )
            .color(look.waiting),
        ),
        About::ForUser => Some(icon(&icons::WARNING, 14.0).color(look.waiting)),
        About::Changed => Some(
            icon(
                match main.changed_now() {
                    Some(_) => &icons::DIFF,
                    None => &icons::AGENT,
                },
                14.0,
            )
            .color(look.muted),
        ),
        _ if face.rests => None,
        _ => Some(look.resting_spinner(15.0, look.muted)),
    };
    let time = { face.since }.map(|since| elapsed_seconds(main.counted_at(now) - since));
    let told = (about == About::Work && main.fresh_armed()).then_some("Starts fresh next");
    let changed = { main.changed_now() }.filter(|_| about == About::Changed);
    // What the user has to do and what else runs stand in full in the opened pill.
    let told_more = !open && room(look, main) >= TOLD_FROM;
    let detail = face.detail.as_deref();
    let beside = (face.beside > 0).then(|| format!("+{} running", face.beside));
    let label = { Some(face.words.as_str()).into_iter() }
        .chain(detail)
        .chain(time.as_deref())
        .chain(beside.as_deref())
        .collect::<Vec<_>>()
        .join(if detail.is_some() { ", " } else { " " });
    let time = time.filter(|_| open || told_more || detail.is_none());
    let beside = beside.filter(|_| told_more);
    let detail = detail.filter(|_| told_more).map(|detail| {
        text(detail)
            .font(TINY)
            .color(look.muted)
            .min_w(0.0)
            .max_w(SENTENCE)
            .truncate()
    });
    let line = match about {
        // It says so for a moment, and there is nothing in it to open.
        About::Answered => row().role("status").label(label),
        _ => row()
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(label)
            .expanded(open)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.turn_pill(about);
                }
            }),
    };
    let line = match away {
        Some(away) => line.help(away),
        None => line,
    };
    let line = line
        .key("pill-line")
        .h(HIGH)
        .pl(if sign.is_some() { 15.0 } else { 13.0 })
        .pr(13.0)
        .gap(8.0)
        .items_center()
        .min_w(0.0)
        .children(sign)
        .child(
            text(face.words.clone())
                .font(TINY_MEDIUM)
                .color(look.text)
                .min_w(0.0)
                .max_w(LONGEST)
                .shrink_by(if detail.is_some() { 0.0 } else { 1.0 })
                .truncate(),
        )
        .children(detail)
        .children(time.map(|time| counted(look, time)))
        .children(beside.map(|beside| text(beside).font(TINY).color(look.faint).shrink_by(0.0)))
        // A fact that needs nothing rides along at the end.
        .children(told.map(|told| {
            text(format!("\u{b7} {told}"))
                .font(TINY)
                .color(look.muted)
                .min_w(0.0)
                .max_w(150.0)
                .truncate()
                .help(told)
        }))
        .children(changed.and_then(|changed| lines(look, &changed)))
        .children(open.then(|| icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted)));
    foot(look, main, about, line)
}

/// The way to the end, with the room beside it.
const TO_END: f32 = 26.0;
const BESIDE: f32 = 3.0;

/// The key of its line, which wraps in a narrow pane.
fn line_key(main: &Main) -> String {
    format!("{}-foot-line", main.pill_key())
}

/// The room that line takes with what is around it, as it was laid out last.
fn line_room(main: &Main) -> f32 {
    let line = rune::memo::layout_size(&line_key(main));
    ROOM - HIGH + line.map_or(HIGH, |[_, high]| high.max(HIGH))
}

/// The line, and beside it the way to the end for one who has scrolled up; an approval there says
/// so itself.
fn foot(look: &Look, main: &Main, about: About, line: El) -> El {
    let leads = main.pill_leads_to_end();
    let taken = if leads { TO_END + BESIDE } else { 0.0 };
    let to_end = row()
        .key("pill-to-end")
        .role("button")
        .focusable(true)
        .press_on_return()
        .label("Scroll to end")
        .help("Scroll to end")
        .size(TO_END, TO_END)
        .shrink_by(0.0)
        .mr(BESIDE)
        .radius(13.0)
        .center()
        .fill(look.text.alpha(0.08))
        .hover_fill(look.text.alpha(0.14))
        .child(icon(&icons::ARROW_DOWN, 14.0).color(look.text))
        .on_press(|app: &mut App, tx: &mut Tx| {
            navigate_view::then_show(app, tx, Main::go_to_end);
        });
    // The line stays the same one when a button comes beside it.
    row()
        .key("pill-foot")
        .items_center()
        .min_w(0.0)
        // It would be as wide as its words and buttons in one line, and run out of a narrow pane. The
        // width is that of a box around it: Rune takes a line that wraps at a width of its own for
        // as high as one line.
        .child(
            measured(col(), main, about, true)
                .key(line_key(main))
                .min_w(0.0)
                .max_w((room(look, main) - taken).max(1.0))
                .child(line),
        )
        .children(leads.then_some(to_end))
}

/// The line of a notice, which has buttons of its own: one of them opens the pill.
fn notice(
    look: &Look,
    main: &Main,
    said: &mut Said,
    face: &Face,
    open: bool,
    turns: bool,
    now: Millis,
) -> El {
    let about = face.about;
    let time = face
        .since
        .map(|since| counted(look, elapsed_seconds(main.counted_at(now) - since)));
    let label = if open { "Hide details" } else { "Show details" };
    let turn = turns.then(|| {
        presses(el().key("pill-line"))
            .label(label)
            .help(label)
            .expanded(open)
            .size(24.0, 24.0)
            .radius(12.0)
            .center()
            .hover_fill(look.hover)
            .child(
                icon(
                    match open {
                        true => &icons::CHEVRON_DOWN,
                        false => &icons::CHEVRON_UP,
                    },
                    12.0,
                )
                .color(look.muted),
            )
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.turn_pill(about);
                }
            })
    });
    let tail = time.into_iter().chain(turn).collect();
    let line = said.line(look, open, room(look, main), tail).min_h(HIGH);
    foot(look, main, about, line)
}

fn counted(look: &Look, time: String) -> El {
    text(time)
        .font(TINY)
        .color(look.muted)
        .font_features([(*b"tnum", 1)])
}

/// `+22 -0`, where any line is counted.
fn lines(look: &Look, changed: &Changed) -> Option<El> {
    diff_stat::any_lines(look, changed.added, changed.removed)
}

/// The keys of the parts of the opened pill: all that scrolls, what is pressed under it, and what
/// steps back under that.
fn parts(main: &Main) -> [String; 3] {
    let key = main.pill_key();
    ["all", "foot", "behind"].map(|part| format!("{key}-{part}"))
}

/// How high those parts were as they were laid out last.
#[derive(Clone, Copy)]
struct Sizes {
    all: Option<f32>,
    foot: f32,
    behind: f32,
}

impl Sizes {
    fn of(main: &Main, cx: &Cx<App>) -> Self {
        let [all, foot, behind] = parts(main).map(|part| cx.layout_size(&part));
        let high = |size: Option<[f32; 2]>| size.map(|[_, high]| high);
        Self {
            all: high(all),
            foot: high(foot).unwrap_or(FOOT),
            behind: high(behind).unwrap_or(BEHIND),
        }
    }
}

/// What stands above the line while the pill is open.
fn more(
    app: &App,
    look: &Look,
    main: &Main,
    face: &Face,
    whole: Option<El>,
    (room, sizes): (f32, Sizes),
) -> El {
    let now = app.now;
    // The notices that do not stand in front, each with its buttons.
    let others = { main.over_notices(now).into_iter() }
        .filter(|over| face.about != About::Notice(*over))
        .filter_map(|over| Some((over, notices_over_view::said(app, look, main, over)?)))
        .map(|(over, said)| (over, said.below(look, room)));
    // What is asked stays where it is when the connection goes: the notice of that comes over it, or
    // in a low pane to the end of what scrolls.
    let (away, others): (Vec<_>, Vec<_>) =
        others.partition(|(over, _)| *over == Over::Away && asks(face.about));
    let bare = |parts: Vec<(Over, El)>| parts.into_iter().map(|(_, part)| part);
    let (away, others) = (named("away", bare(away)), named("other", bare(others)));
    let (away, sizes) = (away.into_iter().next(), (away_over(main, sizes), sizes));
    let whole = whole.map(|whole| ("whole".to_owned(), whole));
    if face.about == About::Approval {
        let approval = approval::in_pill(look, main);
        return opened(
            look,
            main,
            WIDEST.min(room),
            (away, sizes),
            named("approval", approval).into_iter().chain(others),
        );
    }
    if face.about == About::Asked {
        let compact = main
            .asks()
            .is_some_and(|(.., question)| ask::is_compact(question));
        let wide = if compact { NARROW } else { WIDEST };
        let question = ask::in_pill(look, main, app.in_field);
        return opened(
            look,
            main,
            wide.min(room),
            (away, sizes),
            named("question", question).into_iter().chain(others),
        );
    }
    if face.about == About::Card {
        let card = main.pill_card().and_then(|item| {
            let card = secret_card::above(main, item, look, true)
                .or_else(|| link_card::above(app, main, item, look, true))?;
            Some((item.id.as_str(), card))
        });
        let whose = main
            .pill_ask()
            .and_then(|shown| ask::whose(look, main, &shown));
        // By its item, so that the next card is a new one: the keyboard does not pass to it.
        let card = card.map(|(item, card)| {
            // Keyed: the line that says which of how many it is comes and goes above it.
            let card = col()
                .px(12.0)
                .py(2.0)
                .children(whose)
                .child(card.key("card"));
            (format!("card:{item}"), card)
        });
        let sections = card.into_iter().chain(others);
        return opened(look, main, WIDEST.min(room), (away, sizes), sections);
    }
    if face.about == About::ForUser {
        let (user, own) = main.background_lines();
        let rows = match main.work_unfolded() {
            true => { task_line_view::view(look, main).into_iter() }
                .chain(turn_rows(look, main, now, own.as_ref(), None))
                .collect(),
            false => Vec::new(),
        };
        let work = user.map(|user| {
            let work = action_view::work(look, main, now, (&user, own.as_ref()), rows);
            ("work".to_owned(), work)
        });
        let behind = others.into_iter().chain(work).collect();
        let to_do = action_view::in_pill(look, main);
        return standing(look, main, WIDEST.min(room), to_do, (away, behind), sizes);
    }
    // What the user left for later, behind the news.
    let later = main.to_do_in_pill().map(|(request, need)| {
        let words = format!("Waiting for you: {}", need.words);
        let row = presses(entry(
            look,
            "pill-later".to_owned(),
            &icons::WARNING,
            &words,
        ))
        .label(words)
        .hover_fill(look.hover)
        .on_press(once_still(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.show_ask(&request);
            }
        }));
        ("later".to_owned(), col().px(10.0).py(6.0).child(row))
    });
    let work = main.work_face(now);
    // A notice goes before the turn, which is then the last thing in the list. Where nobody knows
    // what still runs, nothing is said of it. A turn that does not run yet has no step to tell of.
    let alone = face.about == About::Work && main.waits_for_run();
    let behind = work.filter(|_| alone || matches!(face.about, About::Notice(_)));
    if matches!(face.about, About::Notice(_)) && behind.is_none() {
        let sections = whole.into_iter().chain(others).chain(later);
        return opened(look, main, WIDEST.min(room), (None, sizes), sections);
    }
    let (_, own) = main.background_lines();
    let commands = main.doing().is_some_and(|doing| !doing.commands.is_empty());
    let wide = match face.about {
        About::Notice(_) => WIDEST,
        _ if !others.is_empty() => WIDEST,
        _ if commands || own.is_some() => WIDE,
        _ => NARROW,
    };
    let counted_at = main.counted_at(now);
    let rows = turn_rows(look, main, counted_at, None, behind);
    let background = own.map(|own| {
        let line = background_view::line(look, main, counted_at, &own);
        ("background".to_owned(), line)
    });
    let sections = [
        task_line_view::view(look, main).map(|tasks| ("tasks".to_owned(), tasks.pb(4.0))),
        (!rows.is_empty()).then(|| ("rows".to_owned(), col().px(10.0).py(6.0).children(rows))),
    ];
    let sections = { whole.into_iter().chain(others) }
        .chain(later)
        .chain(background)
        .chain(sections.into_iter().flatten());
    opened(look, main, wide.min(room), (None, sizes), sections)
}

/// What the turn does, a row for each thing. `listed`: the work whose list stands over these rows,
/// and that needs no row again. `behind`: the turn itself, where a notice stands before it or it
/// does not run yet.
fn turn_rows(
    look: &Look,
    main: &Main,
    now: Millis,
    listed: Option<&Line>,
    behind: Option<Face>,
) -> Vec<El> {
    let doing = main.doing().unwrap_or_default();
    let mut helpers = main.helpers();
    let is_listed = |thread: &str| {
        let mut tasks = { listed.iter() }.flat_map(|line| &line.tasks);
        tasks.any(|shown| shown.child.as_deref() == Some(thread))
    };
    helpers.retain(|line| !line.thread.as_deref().is_some_and(is_listed));
    let step = doing.step.as_ref().map(|step| {
        let key = format!("pill-step:{}", step.item);
        entry(look, key, &icons::BRAIN, &step.words).children(took(look, step, now))
    });
    let commands = doing.commands.iter().map(|command| {
        entry_of(
            look,
            format!("pill-command:{}", command.item),
            icon(&icons::TERMINAL, 14.0).color(look.muted),
            text(first_line(&command.words)).font(COMMAND),
        )
        .help(command.words.as_str())
        .children(took(look, command, now))
    });
    let changed = main
        .changed_now()
        .map(|changed| files(look, main, &changed));
    let count = helpers.len();
    let shown = if count > HELPERS { HELPERS - 1 } else { count };
    let agents = { helpers.iter().take(shown) }.map(|line| helper(look, line, now));
    let all = (count > shown).then(|| {
        presses(entry(
            look,
            "pill-helpers".to_owned(),
            &icons::AGENT,
            &format!("View all {count} subagents"),
        ))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_surface(Surface::Subagents);
            }
        })
    });
    // Where a row below says the same, there is none for the turn itself.
    let told = step.is_some() || changed.is_some();
    let turn = behind.filter(|_| !told).map(|work| {
        let sign = match work.rests {
            true => icon(&icons::BRAIN, 14.0).color(look.muted),
            false => look.resting_spinner(14.0, look.muted),
        };
        let words = text(work.words).font(TINY);
        let time = work.since.map(|since| elapsed_seconds(now - since));
        entry_of(look, "pill-turn".to_owned(), sign, words)
            .children(time.map(|time| counted(look, time)))
    });
    { turn.into_iter() }
        .chain(step)
        .chain(commands)
        .chain(changed)
        .chain(agents)
        .chain(all)
        .collect()
}

/// A part of what the opened pill holds, by its name: one that comes or goes moves no other.
pub(crate) type Part = (String, El);

fn named(name: &str, parts: impl IntoIterator<Item = El>) -> Vec<Part> {
    let parts = parts.into_iter().enumerate();
    parts
        .map(|(at, part)| (format!("{name}:{at}"), part))
        .collect()
}

/// The line between two parts.
fn line(look: &Look) -> El {
    el().h(1.0).mx(10.0).fill(look.text.alpha(0.09))
}

/// Something is asked of the user, whose buttons stay under the hand.
fn asks(about: About) -> bool {
    matches!(
        about,
        About::Approval | About::Asked | About::Card | About::ForUser
    )
}

/// How high what is asked is as it was laid out last, without the notice of a lost connection.
fn asked_high(main: &Main, sizes: Sizes) -> Option<f32> {
    let all = sizes.all?;
    Some(match main.to_do_in_pill() {
        Some(_) => all + sizes.foot + sizes.behind,
        None => all,
    })
}

/// Whether the notice of a lost connection has room over what is asked.
fn away_over(main: &Main, sizes: Sizes) -> bool {
    asked_high(main, sizes).is_none_or(|high| highest(main) - high >= AWAY)
}

/// That notice over what is asked, in the room there is.
fn over_asked(look: &Look, main: &Main, (name, away): Part, sizes: Sizes) -> El {
    let taken = asked_high(main, sizes).unwrap_or(0.0);
    scrolls("pill-away", (highest(main) - taken).max(AWAY))
        .child(col().key(name).shrink_by(0.0).child(away).child(line(look)))
}

/// What is above the line, each part with a line under it. `away`: the notice of a lost connection,
/// and whether it has room over them. Without that it is found at their end, and what scrolls gets
/// no higher for it.
fn opened(
    look: &Look,
    main: &Main,
    wide: f32,
    (away, (over, sizes)): (Option<Part>, (bool, Sizes)),
    sections: impl Iterator<Item = Part>,
) -> El {
    let part = |(name, section): Part| col().key(name).child(section).child(line(look));
    let [all, ..] = parts(main);
    let (above, under) = if over { (away, None) } else { (None, away) };
    let high = match (&under, sizes.all) {
        (Some(_), Some(all)) => highest(main).min(all),
        _ => highest(main),
    };
    let rest = scrolls("pill-more", high)
        .child(col().key(all).shrink_by(0.0).children(sections.map(part)))
        .children(under.map(part).map(|under| under.shrink_by(0.0)));
    col()
        .w(wide)
        .children(above.map(|away| over_asked(look, main, away, sizes)))
        .child(rest)
}

fn scrolls(key: impl Into<String>, high: f32) -> El {
    col().key(key.into()).max_h(high).scroll(ScrollSpec {
        stick_bottom: false,
    })
}

/// The same for what the user has to do: its words, and under them what is pressed and written,
/// which stays where it is while the words scroll in a low window. `behind` steps back under both,
/// and `away` is as in [`opened`].
/// The parts stand where they are whatever fits, so that the field keeps the caret.
fn standing(
    look: &Look,
    main: &Main,
    wide: f32,
    to_do: Option<(El, El)>,
    (away, behind): (Option<Part>, Vec<Part>),
    (over, sizes): (bool, Sizes),
) -> El {
    let part = |(name, section): Part| col().key(name).child(section).child(line(look));
    let [all, foot, under] = parts(main);
    let (words, answer) = to_do.unzip();
    let high = highest(main);
    let low = high < LOW;
    let (scrolled, apart): (Vec<Part>, Vec<Part>) = behind.into_iter().partition(|_| low);
    let aside = if apart.is_empty() { 0.0 } else { sizes.behind };
    let room = (high - sizes.foot - aside).max(WORDS);
    // What scrolls ends at a line.
    let (above, more) = if over { (away, None) } else { (None, away) };
    let cut = more.is_some() || sizes.all.is_some_and(|all| all > room + 0.5);
    let room = match (&more, sizes.all) {
        (Some(_), Some(all)) => room.min(all),
        _ => room,
    };
    let rest = scrolls("pill-more", room)
        .child(
            col()
                .key(all)
                .shrink_by(0.0)
                .children(words)
                .children(scrolled.into_iter().map(part)),
        )
        .children(more.map(part).map(|more| more.shrink_by(0.0)));
    let answer = col()
        .key(foot)
        .shrink_by(0.0)
        .child(line(look).opacity(if cut { 1.0 } else { 0.0 }))
        .children(answer)
        .child(line(look));
    let apart = (!apart.is_empty()).then(|| {
        scrolls(under, (high * 0.4).max(WORDS))
            .shrink_by(0.0)
            .child(col().shrink_by(0.0).children(apart.into_iter().map(part)))
    });
    col()
        .w(wide)
        .children(above.map(|away| over_asked(look, main, away, sizes)))
        .child(rest)
        .child(answer)
        .children(apart)
}

/// The key of what stands over the field of a new thread, which the pill stands over.
pub(crate) fn heading_key(main: &Main) -> String {
    format!("{}-heading", main.pill_key())
}

/// The room over the heading of a new thread, where that is enough for the pill. There it moves
/// nothing when it comes and goes: between the heading and the field it would part the two.
fn over_heading(main: &Main) -> Option<f32> {
    main.draft_page()?;
    let [_, heading] = rune::memo::layout_size(&heading_key(main))?;
    let free = main.navigate.size.1 - heading;
    (free >= OVER_HEADING).then_some(free)
}

/// The pill of a new thread, if it stands over the heading.
pub(crate) fn above_heading(app: &App, cx: &Frame, main: &Main, dark: bool) -> Option<El> {
    over_heading(main)?;
    Some(
        col()
            .key("over-heading")
            .pb(OFF_HEADING)
            .child(view(app, cx, main, dark)),
    )
}

/// How high it opens: in a low pane its first lines would lie over the pane's edge.
fn highest(main: &Main) -> f32 {
    let (wide, high) = main.navigate.size;
    // Not laid out yet; laid out, it can have no height at all.
    if wide <= 0.0 {
        return f32::MAX;
    }
    if let Some(free) = over_heading(main) {
        return (free - line_room(main) - OFF_HEADING - OVER).max(LITTLE);
    }
    // Over the field of a new thread the closed pill stands below what was measured.
    let closed = if main.draft_page().is_some() {
        line_room(main) - ROOM
    } else {
        line_room(main)
    };
    (high - closed - 24.0).max(LEAST)
}

fn first_line(command: &str) -> String {
    let line = command.trim().lines().next().unwrap_or_default();
    line.to_owned()
}

fn took(look: &Look, step: &Step, now: Millis) -> Option<El> {
    let since = step.since?;
    Some(counted(look, elapsed_seconds(now - since)))
}

fn entry(look: &Look, key: String, sign: &'static Icon, words: &str) -> El {
    let sign = icon(sign, 14.0).color(look.muted);
    entry_of(look, key, sign, text(words).font(TINY))
}

fn entry_of(look: &Look, key: String, sign: El, words: El) -> El {
    row()
        .key(key)
        .h(29.0)
        .px(4.0)
        .gap(9.0)
        .radius(8.0)
        .items_center()
        .child(sign)
        .child(words.color(look.text).grow(1.0).min_w(0.0).truncate())
}

fn presses(entry: El) -> El {
    entry.role("button").focusable(true).press_on_return()
}

/// The files the turn changed; pressed, it opens the diff.
fn files(look: &Look, main: &Main, changed: &Changed) -> El {
    let root = main.thread_row().map(|row| &*row.root);
    let words = match &changed.only {
        Some(path) => format!("1 file \u{2192} {}", seen_from(path, root)),
        None => format!("{} files changed", changed.count),
    };
    let row = entry(look, "pill-files".to_owned(), &icons::DIFF, &words);
    presses(row)
        .label(words)
        .hover_fill(look.hover)
        .children(lines(look, changed))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_turn_diff();
            }
        })
}

/// A subagent: how it stands, what it is for and since when; pressed, it opens.
fn helper(look: &Look, line: &Helper, now: Millis) -> El {
    let sign = match line.shown() {
        State::Completed => icon(&icons::CIRCLE_CHECK, 14.0).color(look.done),
        State::Failed => icon(&icons::WARNING, 14.0).color(look.failed),
        _ if line.active => look.resting_spinner(14.0, look.muted),
        _ => icon(&icons::AGENT, 14.0).color(look.muted),
    };
    let state = match line.shown() {
        State::Queued => "Queued",
        State::Running => "Running",
        State::Waiting => "Waiting",
        State::Idle => "Idle",
        State::Completed => "Completed",
        State::Failed => "Failed",
        State::Stopped => "Stopped",
    };
    let time = line.started.map(|since| {
        let until = if line.active { None } else { line.completed };
        elapsed_seconds(until.unwrap_or(now) - since)
    });
    let row = entry_of(
        look,
        format!("pill-helper:{}", line.key),
        sign,
        text(line.title.as_str()).font(TINY),
    );
    let label = match &time {
        Some(time) => format!("Open {}: {state}, {time}", line.title),
        None => format!("Open {}: {state}", line.title),
    };
    let row = row
        .label(label)
        .child(text(state).font(TINY).color(look.muted))
        .children(time.map(|time| counted(look, time)));
    match (line.thread.clone(), line.remote.clone()) {
        (Some(thread), _) => presses(row)
            .hover_fill(look.hover)
            .on_secondary_press(crate::small_menu_view::side(&thread))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_subagent(&thread);
                }
            }),
        // One on a linked machine is gone to, or read through this server.
        (None, Some(remote)) => {
            let title = line.title.clone();
            presses(row)
                .hover_fill(look.hover)
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    crate::subagent::open_on(app, tx, &remote, &title);
                })
        }
        (None, None) => row,
    }
}
