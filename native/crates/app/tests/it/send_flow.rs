//! A message is sent, and every frame is looked at, from the key to the turn that runs: the words
//! stand from the first one on, once and at full height, and nothing in the thread jumps back,
//! flickers or turns grey for a moment. A new case is one more [`Case`]. The end of the turn is
//! looked at in the same way: an [`End`].

use std::collections::HashMap;
use std::sync::Arc;

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{self, App, Main};
use talia_native::composer;
use talia_native::field::Menu;
use talia_native::scenes::NOW;
use talia_native_client::changes::{Totals, Turn};
use talia_native_client::devices::component;
use talia_native_client::events::Failure;
use talia_native_client::preferences::{self, COMPOSER_CONTEXT};
use talia_native_client::send::{Outgoing, Picture};
use talia_native_client::shell::{Section, ShellFold, ThreadRow, ThreadState};
use talia_native_client::thread::{
    Item, Joins, Kind, Queued, RunStatus, RunTimes, Status, Steer, ThreadView,
};
use talia_native_client::threads::Mode;
use talia_native_client::timeline::Row;
use talia_native_client::turns::banners::RunStop;
use talia_native_client::usage::iso;
use talia_native_client::wire::ShellItem;
use talia_native_client::{Action, Beside, Call, Event, NOT_REACHED, News, Refusal, View};

use crate::forks::side_faults::{ASIDE, item, open_aside};
use crate::on_its_way::{WAYS, return_key, row_of};
use crate::server::PNG;
use crate::window::{actions, main_of};
use crate::{FRAME, SIZE, goes_on, later, scene_in, settle};

/// How far something may lie from where it was and still stand: a rounded pixel.
const STANDS: f32 = 0.75;

struct Case {
    scene: &'static str,
    size: (f32, f32),
    words: String,
    /// By the button and not by Return.
    pressed: bool,
    /// How many frames the server needs to say that the turn runs.
    answers: usize,
    /// It says a frame before that that it has the message.
    in_two: bool,
}

impl Default for Case {
    fn default() -> Self {
        Self {
            scene: "tools",
            size: SIZE,
            words: "Light the lamp".to_owned(),
            pressed: false,
            answers: 2,
            in_two: false,
        }
    }
}

/// Where the message is written, and where it then stands.
struct Place {
    /// What all of it is in.
    column: String,
    conversation: &'static str,
    field: String,
    buttons: [&'static str; 2],
}

impl Place {
    fn thread() -> Self {
        Self {
            column: "main-column".to_owned(),
            conversation: "/timeline/",
            field: "message".to_owned(),
            buttons: ["send", "stop"],
        }
    }

    fn aside() -> Self {
        Self {
            column: format!("side-pane-{ASIDE}"),
            conversation: "/side-timeline-thread-aside:",
            field: format!("side-field-{ASIDE}"),
            buttons: ["side-send", "side-stop"],
        }
    }
}

/// What one element of the thread did until now.
#[derive(Clone, Copy)]
struct Track {
    /// The frame it was last seen in.
    seen: usize,
    top: f32,
    /// Which way it went last: up is negative.
    way: f32,
}

/// Every frame of one send.
struct Film {
    place: Place,
    words: String,
    /// The row of the message, under the name the server gives it too.
    row: String,
    frame: usize,
    tracks: HashMap<String, Track>,
    first: Option<Stands>,
    /// What the tab of a new thread says, and where it stood in the first frame.
    tab: Option<(String, Option<[f32; 4]>)>,
    /// What the places in [`PLACES`] said, one after the other.
    told: [Vec<String>; 4],
}

/// Where the window says in which folder and on which branch a thread works, by key and by what it
/// is in: on the details card, and in the line under the field.
const PLACES: [(&str, &str); 4] = [
    ("workspace-row", "/block-workspace/"),
    ("branch", "/block-branch/"),
    ("context-checkout", "/context/"),
    ("context-branch", "/context/"),
];

fn placed<'a>(all: &'a [ElementInfo], (key, within): (&str, &str)) -> Vec<&'a ElementInfo> {
    { all.iter() }
        .filter(|one| one.key.as_deref() == Some(key) && one.path.contains(within))
        .filter(|one| !one.exiting && is_seen(one))
        .collect()
}

/// What is to be read at one of them now.
fn read_at(all: &[ElementInfo], place: (&str, &str)) -> String {
    let there = placed(all, place);
    let words = { all.iter() }
        .filter(|one| there.iter().any(|place| one.path.starts_with(&place.path)))
        .filter_map(|one| one.text.as_deref());
    words.collect::<Vec<_>>().join(" ")
}

/// The field with this key has the keyboard: what has it is the field's own part.
pub(crate) fn has_keyboard(all: &[ElementInfo], field: &str) -> bool {
    let within = format!("/{field}/");
    all.iter()
        .any(|one| one.focused && one.path.contains(&within))
}

/// What must not change once the message is sent.
#[derive(Clone, Copy, Debug)]
struct Stands {
    row_high: f32,
    /// Where the message lies; not in a side chat, whose "Working" is a line below it.
    row_top: Option<f32>,
    field: [f32; 4],
    button: [f32; 4],
    fill: rune::Color,
}

pub(crate) fn keyed<'a>(all: &'a [ElementInfo], key: &str) -> Vec<&'a ElementInfo> {
    { all.iter() }
        .filter(|one| one.key.as_deref() == Some(key))
        .collect()
}

fn one<'a>(all: &'a [ElementInfo], key: &str, frame: usize) -> &'a ElementInfo {
    let found = keyed(all, key);
    let [one] = found.as_slice() else {
        panic!("frame {frame}: {} of {key}", found.len());
    };
    one
}

fn is_seen(one: &ElementInfo) -> bool {
    one.opacity * one.layer_opacity > 0.0 && one.visible[2] > 0.0 && one.visible[3] > 0.0
}

impl Film {
    fn new(place: Place, words: &str, message: &Outgoing) -> Self {
        Self {
            place,
            words: words.to_owned(),
            row: format!("turn-item:message:{}", component(&message.id)),
            frame: 0,
            tracks: HashMap::new(),
            first: None,
            tab: None,
            told: Default::default(),
        }
    }

    /// The page is the thread's: nothing is left of the one it was written on, and the tab has its
    /// title and does not grow again.
    fn started(&mut self, all: &[ElementInfo]) {
        let frame = self.frame;
        let Some((title, first)) = &mut self.tab else {
            return;
        };
        let seen = |key: &str| {
            keyed(all, key)
                .into_iter()
                .filter(|one| is_seen(one))
                .count()
        };
        for old in ["draft-heading", "strip", "starting", "card-workspace"] {
            assert_eq!(seen(old), 0, "frame {frame}: {old}");
        }
        assert!(has_keyboard(all, "message"), "frame {frame}: the keyboard");
        for (place, told) in PLACES.iter().zip(&mut self.told) {
            let words = read_at(all, *place);
            if told.last() != Some(&words) {
                told.push(words);
            }
        }
        let tabs: Vec<_> = { all.iter() }
            .filter(|one| one.role == "tab" && one.label.as_deref() == Some(title.as_str()))
            .filter(|one| is_seen(one))
            .collect();
        let [tab] = tabs.as_slice() else {
            panic!("frame {frame}: {} tabs of {title}", tabs.len());
        };
        let first = *first.get_or_insert(tab.rect);
        let same = { first.iter() }
            .zip(tab.rect)
            .all(|(one, other)| (one - other).abs() < STANDS);
        assert!(same, "frame {frame}: {:?} after {first:?}", tab.rect);
    }

    /// Draws one frame and looks at it.
    fn step(&mut self, runtime: &mut Runtime<App>) {
        runtime.frame(FRAME);
        self.look(runtime);
    }

    /// Looks at the frame that was drawn last.
    fn look(&mut self, runtime: &Runtime<App>) {
        self.frame += 1;
        let frame = self.frame;
        let all = runtime.elements();
        self.message(&all);
        self.started(&all);
        let row = one(&all, &self.row, frame);
        // The card of a worktree's setup comes under the message, in the same row.
        let card = { keyed(&all, "setup").into_iter() }.find(|one| one.path.starts_with(&row.path));
        let stands = Stands {
            row_high: row.rect[3] - card.map_or(0.0, |card| card.rect[3]),
            row_top: (self.place.conversation == "/timeline/").then_some(row.rect[1]),
            field: one(&all, &self.place.field, frame).rect,
            button: self.button(&all).rect,
            fill: self.button(&all).fill,
        };
        let first = *self.first.get_or_insert(stands);
        let same = |one: f32, other: f32| (one - other).abs() < STANDS;
        assert!(same(first.row_high, stands.row_high), "{frame}: {stands:?}");
        let mut tops = first.row_top.iter().zip(&stands.row_top);
        assert!(
            tops.all(|(one, other)| same(*one, *other)),
            "frame {frame}: the message moves: {stands:?} after {first:?}"
        );
        let mut places =
            (first.field.iter().zip(stands.field)).chain(first.button.iter().zip(stands.button));
        assert!(
            places.all(|(one, other)| same(*one, other)),
            "frame {frame}: {stands:?} after {first:?}"
        );
        assert_eq!(
            first.fill, stands.fill,
            "frame {frame}: the button's colour"
        );
        self.follow(&all);
    }

    /// The words stand in the conversation once, whole and at full strength.
    fn message(&self, all: &[ElementInfo]) {
        let frame = self.frame;
        let row = one(all, &self.row, frame);
        let said: Vec<_> = { all.iter() }
            .filter(|one| one.path.contains(self.place.conversation))
            // A picture has its chip among them.
            .filter(|one| { one.text.as_deref() }.is_some_and(|text| text.contains(&self.words)))
            .collect();
        let [said] = said.as_slice() else {
            panic!("frame {frame}: the words stand {} times", said.len());
        };
        assert!(said.path.starts_with(&row.path), "frame {frame}");
        let seen = said.opacity * said.layer_opacity;
        assert!(seen > 0.99, "frame {frame}: the words at {seen}");
        assert!(
            said.visible[3] > said.rect[3] - STANDS,
            "frame {frame}: only {:?} of {:?} is to be seen",
            said.visible,
            said.rect
        );
    }

    /// Send or Stop, never both, neither, or one that fades.
    fn button<'a>(&self, all: &'a [ElementInfo]) -> &'a ElementInfo {
        let frame = self.frame;
        let there: Vec<_> = { self.place.buttons.iter() }
            .flat_map(|key| keyed(all, key))
            .filter(|one| is_seen(one))
            .collect();
        let [button] = there.as_slice() else {
            let all = there.iter().map(|one| {
                let seen = one.opacity * one.layer_opacity;
                (one.path.as_str(), seen, one.exiting)
            });
            panic!("frame {frame}: {:?}", all.collect::<Vec<_>>());
        };
        assert!(button.opacity * button.layer_opacity > 0.99, "{frame}");
        button
    }

    /// Nothing of the thread goes up and down again, or is away for a few frames.
    fn follow(&mut self, all: &[ElementInfo]) {
        let frame = self.frame;
        let column = self.place.column.clone();
        let own = |one: &&ElementInfo| one.path.contains(&column) && !one.exiting;
        for one in all.iter().filter(own).filter(|one| is_seen(one)) {
            let top = one.rect[1];
            let Some(before) = self.tracks.get(&one.path).copied() else {
                let new = Track {
                    seen: frame,
                    top,
                    way: 0.0,
                };
                self.tracks.insert(one.path.clone(), new);
                continue;
            };
            assert!(
                before.seen + 1 == frame,
                "{} was away from frame {} to {frame}",
                one.path,
                before.seen
            );
            let moved = top - before.top;
            let mut way = before.way;
            if moved.abs() > STANDS {
                assert!(
                    way * moved >= 0.0,
                    "frame {frame}: {} goes back by {moved}",
                    one.path
                );
                way = moved;
            }
            let track = Track {
                seen: frame,
                top,
                way,
            };
            self.tracks.insert(one.path.clone(), track);
        }
    }
}

/// The server says something else of the open thread and of its row in the list.
pub(crate) fn server_says(
    runtime: &mut Runtime<App>,
    say: impl FnOnce(&mut ThreadView, &mut ThreadRow),
) {
    comes(runtime, say);
    runtime.update(|app, tx| {
        app::poll(app, 0.0, tx);
    });
}

/// The same, and the next frame hears it, after what was pressed and turned.
pub(crate) fn comes(runtime: &mut Runtime<App>, say: impl FnOnce(&mut ThreadView, &mut ThreadRow)) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        say_in(&mut view, say);
        main.show_at_once(view);
        tx.request_poll();
    });
}

fn say_in(view: &mut View, say: impl FnOnce(&mut ThreadView, &mut ThreadRow)) {
    let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
    let shell = Arc::make_mut(&mut view.shell);
    let row = { shell.threads.iter_mut() }.find(|row| row.id == thread.id);
    say(&mut thread, Arc::make_mut(row.expect("its row")));
    view.thread = Some(Arc::new(thread));
}

/// The server's row of the message, which has no turn yet.
pub(crate) fn row_comes(runtime: &mut Runtime<App>, message: &Outgoing) {
    server_says(runtime, |thread, _| {
        let id = format!("turn-item:message:{}", component(&message.id));
        row_of(thread, &id, message);
    });
}

/// The server has the message, and the turn it starts runs.
pub(crate) fn turn_runs(runtime: &mut Runtime<App>, message: &Outgoing) {
    turn_runs_since(runtime, message, NOW);
}

/// [`turn_runs`], which began at this time by the server's clock.
pub(crate) fn turn_runs_since(runtime: &mut Runtime<App>, message: &Outgoing, started: i64) {
    server_says(runtime, |thread, row| {
        run_begins(thread, message, started);
        works(row, started);
    });
}

/// The conversation has the message and the turn that runs for it, or the one it went into.
pub(crate) fn run_begins(thread: &mut ThreadView, message: &Outgoing, started: i64) {
    let id = format!("turn-item:message:{}", component(&message.id));
    if !thread.items.iter().any(|item| item.id == id) {
        row_of(thread, &id, message);
    }
    let mut runs = thread.runs.to_vec();
    let steers = { runs.last() }.is_some_and(|run| run.status == RunStatus::Running);
    if !steers {
        let run = RunTimes {
            id: "sent".into(),
            status: RunStatus::Running,
            started: Some(started),
            completed: None,
            stop_asked: false,
            limited: false,
            retry_preparation: false,
            ended: false,
        };
        runs.push(run);
        thread.runs = runs.clone().into();
    }
    let mut items = thread.items.to_vec();
    if let Some(last) = items.last_mut() {
        let mut item = Item::clone(last);
        item.run = runs.last().map(|run| run.id.clone());
        if steers && let Kind::User { steer, .. } = &mut item.kind {
            *steer = Some(Steer::Sent);
            item.status = Status::Running;
        }
        *last = Arc::new(item);
    }
    thread.items = items.into();
}

/// The list has it, which comes on a way of its own.
pub(crate) fn works(row: &mut ThreadRow, started: i64) {
    row.state = ThreadState::Working;
    row.section = Section::Working;
    row.since = Some(started);
}

/// Time goes on by one frame, and the window hears what there is to hear.
pub(crate) fn time_goes_on(runtime: &mut Runtime<App>) {
    later(FRAME);
    runtime.update(|app, tx| {
        app::poll(app, 0.0, tx);
    });
}

/// The message that was sent last.
pub(crate) fn newest(runtime: &Runtime<App>) -> Outgoing {
    let sent = { actions(runtime).iter().rev() }.find_map(|action| match action {
        Action::Send { message, .. } => Some(message.clone()),
        _ => None,
    });
    sent.expect("a send")
}

fn play(case: &Case) {
    let mut runtime = scene_in(case.scene, case.size, goes_on);
    runtime.click("message");
    for letter in case.words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    // The frame that the press or the key is drawn in: a click draws it itself.
    if case.pressed {
        runtime.click("send");
    } else {
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(FRAME);
    }
    assert!(has_keyboard(&runtime.elements(), "message"));
    let message = newest(&runtime);
    let mut film = Film::new(Place::thread(), &case.words, &message);
    film.look(&runtime);
    time_goes_on(&mut runtime);
    for _ in 1..case.answers {
        film.step(&mut runtime);
        time_goes_on(&mut runtime);
    }
    if case.in_two {
        row_comes(&mut runtime, &message);
        film.step(&mut runtime);
        time_goes_on(&mut runtime);
    }
    turn_runs(&mut runtime, &message);
    for _ in 0..40 {
        film.step(&mut runtime);
        time_goes_on(&mut runtime);
    }
    assert!(main_of(&runtime).is_running());
}

#[test]
fn a_message_sent_with_return() {
    play(&Case::default());
}

#[test]
fn a_message_sent_with_the_button() {
    play(&Case {
        pressed: true,
        ..Case::default()
    });
}

#[test]
fn a_message_on_a_slow_line() {
    play(&Case {
        answers: 14,
        ..Case::default()
    });
}

#[test]
fn a_message_of_several_lines() {
    play(&Case {
        words: "Light the lamp and then look whether the signal starts at once. ".repeat(6)
            + "Say when it does.",
        answers: 6,
        ..Case::default()
    });
}

#[test]
fn a_message_in_a_narrow_window() {
    play(&Case {
        size: (400.0, 860.0),
        ..Case::default()
    });
}

#[test]
fn a_message_into_the_turn_that_runs() {
    play(&Case {
        scene: "streaming",
        ..Case::default()
    });
}

#[test]
fn a_message_whose_row_comes_before_its_turn() {
    play(&Case {
        in_two: true,
        ..Case::default()
    });
}

/// A message that is sent right after another goes into the turn of that. The server keeps it in the
/// queue until the turn is ready, and then gives it its row: here it stands where it is all along.
#[test]
fn a_message_into_a_turn_that_is_not_ready() {
    for size in [SIZE, (400.0, 860.0)] {
        let words = "And the door";
        let mut runtime = scene_in("tools", size, goes_on);
        runtime.click("message");
        type_in(&mut runtime, "Light the lamp");
        // Until the button has its colour.
        settle(&mut runtime);
        runtime.key(KeyEvent::from(Key::Enter));
        a_few_frames(&mut runtime);
        let first = newest(&runtime);
        type_in(&mut runtime, words);
        a_few_frames(&mut runtime);
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(FRAME);
        let second = newest(&runtime);
        assert_eq!(second.text, words);
        assert!(second.follows && !second.queue);

        let mut film = Film::new(Place::thread(), words, &second);
        film.look(&runtime);
        let mut goes_on = |runtime: &mut Runtime<App>, frames: usize| {
            for _ in 0..frames {
                time_goes_on(runtime);
                film.step(runtime);
                assert!(runtime.find("queue-rows").is_none());
            }
        };
        let waits = |joins: Joins| {
            vec![Queued {
                run: "second".into(),
                message: second.id.clone(),
                text: second.text.clone(),
                attachments: Vec::new(),
                editable: true,
                held: false,
                joins: Some(joins),
            }]
        };
        goes_on(&mut runtime, 4);
        server_says(&mut runtime, |thread, row| {
            run_begins(thread, &first, NOW);
            works(row, NOW);
        });
        goes_on(&mut runtime, 4);
        server_says(&mut runtime, |thread, _| {
            thread.queued = waits(Joins::Later).into();
        });
        goes_on(&mut runtime, 4);
        let answered = Event::Sent {
            thread: "t1".to_owned(),
            message: second.clone(),
            sequence: 7,
        };
        hear(&mut runtime, answered);
        // The agent takes its time to begin.
        goes_on(&mut runtime, 150);
        server_says(&mut runtime, |thread, _| {
            thread.queued = waits(Joins::Now).into();
        });
        goes_on(&mut runtime, 8);
        // It is out of the queue a moment before its row is there.
        server_says(&mut runtime, |thread, _| {
            thread.queued = Vec::new().into();
            Arc::make_mut(&mut thread.rewind).sequence = 9;
        });
        goes_on(&mut runtime, 8);
        server_says(&mut runtime, |thread, _| run_begins(thread, &second, NOW));
        goes_on(&mut runtime, 120);
    }
}

/// The server says what is in the side chat.
pub(crate) fn aside_says(runtime: &mut Runtime<App>, sequence: u64, items: &[Value], runs: &Value) {
    let rows = { items.iter() }.map(|item| {
        json!({"position": 0, "visibility": "local", "sourceThreadId": ASIDE,
            "sourceItemId": item["id"], "item": item})
    });
    let rows: Vec<Value> = rows.collect();
    let snapshot = json!({"kind": "snapshot", "snapshotSequence": sequence, "projection": {
        "runs": runs, "turnItems": items, "visibleTurnItems": rows, "runtimeRequests": [],
    }});
    let number = { actions(runtime).iter().rev() }.find_map(|action| match action {
        Action::Follow { number, follow } if follow.payload["threadId"] == ASIDE => Some(*number),
        _ => None,
    });
    let event = Event::Streamed {
        number: number.expect("the side chat is followed"),
        news: News::Values(vec![snapshot]),
    };
    runtime.update(|app, tx| {
        app.main_mut().expect("paired").heard(event);
        app::poll(app, 0.0, tx);
    });
}

#[test]
fn a_message_in_a_side_chat() {
    aside_plays(false);
}

#[test]
fn a_message_in_a_side_chat_with_the_button() {
    aside_plays(true);
}

fn aside_plays(pressed: bool) {
    let words = "Light the lamp";
    let mut runtime = scene_in("tools", SIZE, goes_on);
    open_aside(&mut runtime);
    aside_says(&mut runtime, 100, &[], &json!([]));
    settle(&mut runtime);
    let place = Place::aside();
    runtime.click(&place.field);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    if pressed {
        runtime.click("side-send");
    } else {
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(FRAME);
    }
    assert!(has_keyboard(&runtime.elements(), &place.field));
    let message = newest(&runtime);
    let mut film = Film::new(place, words, &message);
    film.look(&runtime);
    time_goes_on(&mut runtime);
    film.step(&mut runtime);
    time_goes_on(&mut runtime);
    let id = format!("turn-item:message:{}", component(&message.id));
    let more = json!({"messageId": message.id, "createdBy": "user", "inputIntent": "turn_start",
        "text": words, "attachments": [], "status": "completed"});
    let runs = json!([{"id": "run", "status": "running", "startedAt": "2026-12-21T12:00:00.000Z"}]);
    aside_says(&mut runtime, 101, &[item(&id, "user_message", more)], &runs);
    for _ in 0..40 {
        film.step(&mut runtime);
        time_goes_on(&mut runtime);
    }
    assert!(main_of(&runtime).side_running(ASIDE));
}

/// The first message of a new thread.
pub(crate) struct Start {
    pub(crate) size: (f32, f32),
    /// By the button and not by Return.
    pub(crate) pressed: bool,
    /// How many frames the server needs for each of the things it says.
    pub(crate) answers: usize,
    pub(crate) project: &'static str,
    /// In a new worktree.
    pub(crate) worktree: bool,
    pub(crate) picture: bool,
}

impl Default for Start {
    fn default() -> Self {
        Self {
            size: SIZE,
            pressed: false,
            answers: 2,
            project: "p1",
            worktree: false,
            picture: false,
        }
    }
}

pub(crate) const WORDS: &str = "Light the lamp";
/// The branch of the project's folder, as the scene has it.
const HERE: &str = "feat/fog-signal";

/// The newest call of this name.
pub(crate) fn asked(runtime: &Runtime<App>, method: &str) -> Option<(u64, Call)> {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some((*number, call.clone())),
            _ => None,
        })
}

pub(crate) fn answer(runtime: &mut Runtime<App>, method: &str, answer: Value) {
    let (number, _) = asked(runtime, method).expect(method);
    let answer = Ok(answer);
    hear(runtime, Event::Answered { number, answer });
}

/// Where the scene's list is in the server's log (`scenes.rs`), and where the launch then stands.
pub(crate) const LISTED: i64 = 40;
pub(crate) const MADE: i64 = LISTED + 1;

pub(crate) const LAUNCH: &str = "orchestration.launchThread";
const PERSIST: &str = "assets.persistChatAttachments";

impl Start {
    /// The new thread with the words in its field.
    pub(crate) fn written(&self) -> Runtime<App> {
        let mut runtime = scene_in("tools", self.size, goes_on);
        runtime.update(|app, tx| {
            let strip = preferences::setting(COMPOSER_CONTEXT).expect("the setting");
            app.set_setting(strip, true.into());
            let main = app.main_mut().expect("paired");
            main.new_thread_in(self.project);
            composer::focus(main, tx);
        });
        settle(&mut runtime);
        let refs = json!({"isRepo": true, "hasPrimaryRemote": false, "refs": [
            {"name": HERE, "current": true, "isDefault": false, "worktreePath": null},
            {"name": "main", "current": false, "isDefault": true, "worktreePath": null},
        ]});
        answer(&mut runtime, "vcs.listRefs", refs);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("paired");
            if self.worktree {
                main.choose_mode(Mode::Worktree);
            }
            if self.picture {
                main.attach(Picture::new("lamp.png", PNG.to_vec()).expect("a picture"));
            }
        });
        type_in(&mut runtime, WORDS);
        settle(&mut runtime);
        runtime
    }

    /// Sends them. The frame that is drawn then is the first with the message.
    pub(crate) fn send(&self, runtime: &mut Runtime<App>) {
        if self.pressed {
            runtime.click("send");
        } else {
            runtime.key(KeyEvent::from(Key::Enter));
            runtime.frame(FRAME);
        }
        if self.worktree {
            // First the project's own commands are looked at: it has none.
            answer(runtime, "workspace.layoutCommands", json!({"commands": []}));
            runtime.frame(FRAME);
        }
    }

    /// Everything until the turn runs, or until the worktree is made, and what was seen of it.
    fn play(&self) -> (Runtime<App>, Film) {
        let mut runtime = self.written();
        self.send(&mut runtime);
        let first = if self.picture { PERSIST } else { LAUNCH };
        let (_, call) = asked(&runtime, first).expect("the start");
        let id = { call.payload["messageId"].as_str() }
            .or(call.payload["initialMessage"]["messageId"].as_str());
        let message = Outgoing {
            id: id.expect("its id").to_owned(),
            text: WORDS.to_owned(),
            ..Outgoing::default()
        };
        let title = main_of(&runtime)
            .thread_row()
            .expect("its row")
            .title
            .clone();
        let mut film = Film::new(Place::thread(), WORDS, &message);
        film.tab = Some((title, None));
        film.look(&runtime);
        let wait = |film: &mut Film, runtime: &mut Runtime<App>, frames: usize| {
            for _ in 0..frames {
                time_goes_on(runtime);
                film.step(runtime);
            }
        };
        wait(&mut film, &mut runtime, self.answers);
        if self.picture {
            let kept = json!([{"type": "image", "id": "kept", "name": "lamp.png",
                "mimeType": "image/png", "sizeBytes": PNG.len()}]);
            answer(&mut runtime, PERSIST, json!({"attachments": kept}));
            wait(&mut film, &mut runtime, self.answers);
        }
        answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
        wait(&mut film, &mut runtime, self.answers);
        list_has_it(&mut runtime, None);
        wait(&mut film, &mut runtime, self.answers);
        thread_is_read(&mut runtime, &message);
        if self.worktree {
            wait(&mut film, &mut runtime, self.answers);
            setup_runs(&mut runtime);
            wait(&mut film, &mut runtime, 20);
        } else {
            turn_runs(&mut runtime, &message);
            wait(&mut film, &mut runtime, 40);
            assert!(main_of(&runtime).is_running());
        }
        (runtime, film)
    }
}

pub(crate) fn type_in(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
}

pub(crate) fn hear(runtime: &mut Runtime<App>, event: Event) {
    runtime.update(|app, tx| {
        app.main_mut().expect("paired").heard(event);
        app::poll(app, 0.0, tx);
    });
}

/// The list has the new thread, in the server's own words and where the server's list has it: it
/// works in the project's folder until the `worktree` it was asked for is there, which is a folder
/// and a branch.
pub(crate) fn list_has_it(runtime: &mut Runtime<App>, worktree: Option<(&str, &str)>) {
    let (_, launch) = asked(runtime, LAUNCH).expect("a launch");
    let said = launch.payload;
    // By the server's clock, for which it is the newest of its threads.
    let threads = &main_of(runtime).view.shell.threads;
    let newest = threads.iter().map(|row| row.at).max();
    let at = iso(newest.map_or(goes_on(), |newest| goes_on().max(newest + 1)));
    let own = said["workspaceStrategy"]["type"] == "root";
    // A thread in the project's folder has the branch that is checked out there (`launchBranch`).
    let branch = worktree.map(|one| one.1).or(own.then_some(HERE));
    let status = worktree.map_or("preparing", |_| "running");
    let thread = json!({
        "id": said["threadId"], "projectId": said["projectId"], "title": said["title"],
        "status": status, "activityRunStatus": status, "latestRunId": "sent",
        "modelSelection": said["modelSelection"], "runtimeMode": said["runtimeMode"],
        "interactionMode": "default", "branch": branch, "worktreePath": worktree.map(|one| one.0),
        "createdAt": at, "updatedAt": at, "latestRunRequestedAt": at, "latestUserMessageAt": at,
        "latestRunStartedAt": worktree.map(|_| at),
    });
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        let project = { view.shell.projects.iter() }.find(|one| said["projectId"] == *one.id);
        let project = project.expect("the project");
        let item = json!({"kind": "snapshot", "snapshot": {
            "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
            "projects": [{"id": project.id, "title": project.title,
                "workspaceRoot": project.workspace_root}],
            "threads": [thread],
        }});
        let mut fold = ShellFold::default();
        fold.apply(serde_json::from_value::<ShellItem>(item).expect("a snapshot"));
        let row = Arc::clone(&fold.view().threads[0]);
        let shell = Arc::make_mut(&mut view.shell);
        shell.threads.retain(|one| one.id != row.id);
        *shell = shell.with_rows(&[row]);
        shell.sequence = Some(MADE);
        main.show_at_once(view);
        app::poll(app, 0.0, tx);
    });
}

/// The server tells how far the worktree is.
pub(crate) fn setup_runs(runtime: &mut Runtime<App>) {
    setup_is(runtime, "running");
}

/// The setup is in this phase, and so is the only stage of it.
pub(crate) fn setup_is(runtime: &mut Runtime<App>, phase: &str) {
    let followed = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Follow { number, follow }
                if !follow.payload["includeProjectCheck"].is_null() =>
            {
                Some((*number, follow.payload["threadId"].clone()))
            }
            _ => None,
        });
    let (number, thread) = followed.expect("the setup is followed");
    let at = "2026-12-21T12:00:00.000Z";
    let ended = (phase != "running").then_some(at);
    let stage = if phase == "cancelled" {
        "skipped"
    } else {
        phase
    };
    let setup = json!({"threadId": thread, "phase": phase, "startedAt": at, "endedAt": ended,
        "branch": null, "baseRef": "main", "worktreePath": null, "setupScript": null,
        "stages": [{"id": "checkout", "status": stage, "startedAt": at, "endedAt": ended,
            "percent": null, "detail": null, "tail": []}],
        "error": null, "sequence": 1});
    let news = News::Values(vec![setup]);
    hear(runtime, Event::Streamed { number, news });
}

/// The thread was read, and has the message alone, as this window drew it: with the server's
/// name for a picture.
pub(crate) fn thread_is_read(runtime: &mut Runtime<App>, message: &Outgoing) {
    let own = { main_of(runtime).rows.iter() }.find_map(|entry| match &entry.row {
        Row::Item(item) if item.message.as_deref() == Some(&*message.id) => Some(Arc::clone(item)),
        _ => None,
    });
    let mut own = Item::clone(&own.expect("the message"));
    if let Kind::User {
        attachments,
        context,
        ..
    } = &mut own.kind
    {
        let ours = format!("sending:{}:0", message.id);
        for one in attachments.iter_mut().chain([context]) {
            let said = one.to_string().replace(&ours, "kept");
            *one = serde_json::from_str(&said).expect("the same words");
            if let Some(one) = one.as_object_mut() {
                one.remove("sending");
            }
        }
    }
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
        thread.id = main.thread_id().expect("the new thread").to_owned();
        thread.items = vec![Arc::new(own)].into();
        thread.runs = Arc::default();
        thread.tasks = None;
        thread.task_line = None;
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
        app::poll(app, 0.0, tx);
    });
}

/// Each place says one thing from the first frame to the last.
fn says_one_thing(film: &Film, checkout: &str, branch: &str) {
    for (at, words) in [checkout, branch, checkout, branch].into_iter().enumerate() {
        assert_eq!(film.told[at], [words], "{}", PLACES[at].0);
    }
}

#[test]
fn the_first_message_of_a_new_thread() {
    let (_, film) = Start::default().play();
    says_one_thing(&film, "Local checkout", HERE);
}

#[test]
fn the_first_message_of_a_new_thread_with_the_button() {
    let start = Start {
        pressed: true,
        ..Start::default()
    };
    start.play();
}

#[test]
fn the_first_message_of_a_new_thread_on_a_slow_line() {
    let start = Start {
        answers: 25,
        ..Start::default()
    };
    start.play();
}

#[test]
fn the_first_message_of_a_new_thread_in_a_narrow_window() {
    let start = Start {
        size: (400.0, 860.0),
        ..Start::default()
    };
    start.play();
}

#[test]
fn the_first_message_of_a_new_thread_with_a_picture() {
    let start = Start {
        picture: true,
        answers: 6,
        ..Start::default()
    };
    start.play();
}

/// While the worktree is made the list has the thread in the project's own folder, where it does
/// not work.
#[test]
fn the_first_message_of_a_new_thread_in_a_new_worktree() {
    let start = Start {
        worktree: true,
        ..Start::default()
    };
    let (mut runtime, film) = start.play();
    // The branch is a local one, and the worktree starts from its remote unless the settings say
    // otherwise. The setup tells the name alone, which changes nothing here.
    let (_, launch) = asked(&runtime, LAUNCH).expect("a launch");
    assert_eq!(launch.payload["workspaceStrategy"]["startFromOrigin"], true);
    says_one_thing(&film, "New worktree", "From main (remote)");
    let all = runtime.elements();
    let waiting = [placed(&all, PLACES[1]), placed(&all, PLACES[3])].concat();
    assert_eq!(waiting.len(), 2);
    for one in waiting {
        assert!(one.disabled && !one.focusable, "{}", one.path);
        let why = one.help.as_deref().unwrap_or_default();
        assert!(why.contains("once the worktree is there"), "{why}");
    }
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        main.open_menu(Menu::Branch);
        assert_eq!(main.menu(), None);
    });

    list_has_it(&mut runtime, Some(("/trees/lamp", "work/light-the-lamp")));
    for _ in 0..30 {
        time_goes_on(&mut runtime);
        runtime.frame(FRAME);
    }
    let all = runtime.elements();
    let said = PLACES.map(|place| read_at(&all, place));
    let branch = "work/light-the-lamp";
    assert_eq!(said, ["lamp", branch, "lamp", branch]);
    let ready = [placed(&all, PLACES[1]), placed(&all, PLACES[3])].concat();
    assert!(ready.iter().all(|one| one.focusable && !one.disabled));
}

/// Nothing is made any more: the thread is in the project's folder, whose branch can be changed.
#[test]
fn a_worktree_that_is_not_made_is_not_waited_for() {
    for phase in ["failed", "cancelled"] {
        let start = Start {
            worktree: true,
            ..Start::default()
        };
        let (mut runtime, _) = start.play();
        setup_is(&mut runtime, phase);
        a_few_frames(&mut runtime);
        let all = runtime.elements();
        for place in [PLACES[0], PLACES[2]] {
            assert_eq!(read_at(&all, place), "Local checkout", "{phase}");
        }
        runtime.update(|app, _| {
            let main = app.main_mut().expect("paired");
            main.open_menu(Menu::Branch);
            assert_eq!(main.menu(), Some(Menu::Branch), "{phase}");
        });
    }
}

/// Refused in a new worktree and sent again in the project's folder, it says nothing of the first.
#[test]
fn a_refused_worktree_is_forgotten_by_the_next_start() {
    let mut start = Start {
        worktree: true,
        ..Start::default()
    };
    let mut runtime = start.written();
    start.send(&mut runtime);
    refuse(&mut runtime);
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        main.choose_mode(Mode::Checkout);
    });
    settle(&mut runtime);
    start.worktree = false;
    start.send(&mut runtime);
    let (_, launch) = asked(&runtime, LAUNCH).expect("a launch");
    assert_eq!(launch.payload["workspaceStrategy"]["type"], "root");
    let says = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        let said = PLACES.map(|place| read_at(&all, place));
        assert_eq!(said, ["Local checkout", HERE, "Local checkout", HERE]);
    };
    says(&runtime);
    answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
    a_few_frames(&mut runtime);
    says(&runtime);
    list_has_it(&mut runtime, None);
    a_few_frames(&mut runtime);
    says(&runtime);
    let all = runtime.elements();
    let ready = [placed(&all, PLACES[1]), placed(&all, PLACES[3])].concat();
    assert!(ready.iter().all(|one| one.focusable && !one.disabled));
}

/// The field stands elsewhere from the press on; the next letter is for it all the same.
#[test]
fn a_key_right_after_the_press_is_not_lost() {
    for pressed in [false, true] {
        let mut runtime = Start::default().written();
        if pressed {
            runtime.click("send");
        } else {
            runtime.key(KeyEvent::from(Key::Enter));
        }
        for letter in ["A", "n", "d"] {
            runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
            runtime.frame(FRAME);
        }
        let (_, launch) = asked(&runtime, LAUNCH).expect("a launch");
        assert_eq!(launch.payload["initialMessage"]["text"], WORDS);
        assert_eq!(main_of(&runtime).draft_words(), "And", "button: {pressed}");
        assert!(has_keyboard(&runtime.elements(), "message"));
    }
}

fn a_few_frames(runtime: &mut Runtime<App>) {
    for _ in 0..4 {
        time_goes_on(runtime);
        runtime.frame(FRAME);
    }
}

/// Starts a thread, and sends another message before the server has it. The access is changed
/// between the two.
fn two_messages() -> (Runtime<App>, &'static str) {
    two_messages_with(|_| {})
}

/// The same, with what else is done before the second is written.
fn two_messages_with(also: impl FnOnce(&mut Main)) -> (Runtime<App>, &'static str) {
    let start = Start::default();
    let mut runtime = start.written();
    start.send(&mut runtime);
    runtime.update(|app, _| also(app.main_mut().expect("paired")));
    let access = match main_of(&runtime).access() {
        Some("full-access") => "approval-required",
        _ => "full-access",
    };
    runtime.update(|app, _| app.main_mut().expect("paired").choose_access(access));
    type_in(&mut runtime, "And the fog?");
    runtime.key(KeyEvent::from(Key::Enter));
    a_few_frames(&mut runtime);
    let main = main_of(&runtime);
    assert!(main.sending_is_held());
    assert_eq!(main.draft_words(), "And the fog?");
    (runtime, access)
}

fn sent(runtime: &Runtime<App>) -> usize {
    let sent = { actions(runtime).iter() }.filter(|one| matches!(one, Action::Send { .. }));
    sent.count()
}

#[test]
fn a_second_message_goes_once_the_thread_is_there() {
    let (mut runtime, access) = two_messages();
    answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
    a_few_frames(&mut runtime);
    assert_eq!(sent(&runtime), 0);
    assert_eq!(main_of(&runtime).access(), Some(access));
    list_has_it(&mut runtime, None);
    a_few_frames(&mut runtime);
    assert_eq!(sent(&runtime), 1);
    let second = newest(&runtime);
    assert_eq!(second.text, "And the fog?");
    assert_eq!(second.access, Some(access));
    assert!(!second.queue);
    let main = main_of(&runtime);
    assert!(!main.sending_is_held());
    assert_eq!(main.draft_words(), "");
}

/// A thread whose first message is on its way, where "Follow-up behavior" is `setting`.
fn started_where(setting: &str) -> Runtime<App> {
    let start = Start::default();
    let mut runtime = start.written();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        main.keep_preference("followUpBehavior", json!(setting));
    });
    start.send(&mut runtime);
    runtime
}

/// Writes more, and sends it with Return or with the key that does the `other`.
fn send_more(runtime: &mut Runtime<App>, words: &str, other: bool) {
    type_in(runtime, words);
    a_few_frames(runtime);
    runtime.key(return_key(other));
    a_few_frames(runtime);
}

/// The server makes the thread, and the page is still that thread's.
fn is_made(runtime: &mut Runtime<App>, case: &str) {
    assert!(main_of(runtime).sending_is_held(), "{case}");
    assert_eq!(sent(runtime), 0, "{case}");
    answer(runtime, LAUNCH, json!({"sequence": MADE}));
    list_has_it(runtime, None);
    a_few_frames(runtime);
    let (_, launch) = asked(runtime, LAUNCH).expect("a launch");
    let open = main_of(runtime).thread_row().map(|row| row.id.clone());
    assert_eq!(
        launch.payload["threadId"].as_str(),
        open.as_deref(),
        "{case}"
    );
}

/// Nothing runs yet when it is sent off: its key and the setting count as if the turn did.
#[test]
fn a_second_message_goes_the_way_it_was_sent() {
    for (setting, other, queued) in WAYS {
        let case = format!("{setting}, the other key: {other}");
        let mut runtime = started_where(setting);
        send_more(&mut runtime, "And the fog?", other);
        is_made(&mut runtime, &case);
        assert_eq!(sent(&runtime), 1, "{case}");
        assert_eq!(newest(&runtime).text, "And the fog?", "{case}");
        assert_eq!(newest(&runtime).queue, queued, "{case}");
    }
}

/// What is sent while one waits goes with that one, as the last key said. What comes after them
/// has its own.
#[test]
fn a_third_message_goes_the_way_it_was_sent() {
    for (setting, other, queued) in WAYS {
        let case = format!("{setting}, the other key: {other}");
        let mut runtime = started_where(setting);
        send_more(&mut runtime, "And the fog?", !other);
        send_more(&mut runtime, " And the bell?", other);
        is_made(&mut runtime, &case);
        assert_eq!(sent(&runtime), 1, "{case}");
        let both = "And the fog? And the bell?";
        assert_eq!(newest(&runtime).text, both, "{case}");
        assert_eq!(newest(&runtime).queue, queued, "{case}");
        send_more(&mut runtime, "And the boat?", !other);
        assert_eq!(sent(&runtime), 2, "{case}");
        assert_eq!(newest(&runtime).text, "And the boat?", "{case}");
        assert_eq!(newest(&runtime).queue, !queued, "{case}");
    }
}

/// The key of a message that came back with the first is forgotten: both start the thread now.
#[test]
fn a_message_after_a_refused_start_goes_the_way_it_was_sent() {
    for (setting, other, queued) in WAYS {
        let case = format!("{setting}, the other key: {other}");
        let mut runtime = started_where(setting);
        send_more(&mut runtime, "And the fog?", !other);
        refuse(&mut runtime);
        settle(&mut runtime);
        runtime.key(KeyEvent::from(Key::Enter));
        a_few_frames(&mut runtime);
        send_more(&mut runtime, "And the bell?", other);
        is_made(&mut runtime, &case);
        assert_eq!(sent(&runtime), 1, "{case}");
        assert_eq!(newest(&runtime).text, "And the bell?", "{case}");
        assert_eq!(newest(&runtime).queue, queued, "{case}");
    }
}

#[test]
fn a_second_message_takes_its_picture_along() {
    let (mut runtime, _) = two_messages_with(|main| {
        main.attach(Picture::new("lamp.png", PNG.to_vec()).expect("a picture"));
    });
    answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
    list_has_it(&mut runtime, None);
    a_few_frames(&mut runtime);
    assert_eq!(sent(&runtime), 1);
    assert_eq!(newest(&runtime).pictures.len(), 1);
    assert!(main_of(&runtime).pictures().is_empty());
}

/// The answer to the start was lost, and then the list has the thread: the first message is there,
/// and only the second is still to be sent.
#[test]
fn a_second_message_stays_alone_when_the_first_did_arrive() {
    let (mut runtime, _) = two_messages();
    let (number, _) = asked(&runtime, LAUNCH).expect("a launch");
    let answer = Err(Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".into(),
    });
    hear(&mut runtime, Event::Answered { number, answer });
    a_few_frames(&mut runtime);
    let both = format!("{WORDS}\n\nAnd the fog?");
    assert_eq!(main_of(&runtime).draft_words(), both);
    list_has_it(&mut runtime, None);
    a_few_frames(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!(main.draft_words(), "And the fog?");
    assert_eq!(main.notice, None);
    assert_eq!(sent(&runtime), 0);
}

/// It does not go alone: both are in the field again.
#[test]
fn a_second_message_stays_when_the_thread_is_refused() {
    let (mut runtime, access) = two_messages();
    refuse(&mut runtime);
    a_few_frames(&mut runtime);
    let main = main_of(&runtime);
    assert!(!main.sending_is_held());
    assert_eq!(main.draft_words(), format!("{WORDS}\n\nAnd the fog?"));
    assert_eq!(main.access(), Some(access));
    assert_eq!(sent(&runtime), 0);
}

pub(crate) fn refuse(runtime: &mut Runtime<App>) {
    let (number, _) = asked(runtime, LAUNCH).expect("a launch");
    let answer = Err(Refusal {
        tag: String::new(),
        text: "The server is full.".into(),
    });
    hear(runtime, Event::Answered { number, answer });
}

/// Its page comes back as it was, with the words and the keyboard in the field.
#[test]
fn a_new_thread_that_is_refused_is_written_again() {
    let start = Start::default();
    let mut runtime = start.written();
    let field = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        assert!(has_keyboard(&all, "message"), "the keyboard");
        one(&all, "message", 0).rect
    };
    let was = field(&runtime);
    start.send(&mut runtime);
    a_few_frames(&mut runtime);
    assert_ne!(field(&runtime), was);
    refuse(&mut runtime);
    settle(&mut runtime);
    let is = field(&runtime);
    // As wide and as high. It stands lower: over it is the line that says why.
    assert_eq!([is[0], is[2], is[3]], [was[0], was[2], was[3]]);
    let main = main_of(&runtime);
    assert_eq!(main.draft_words(), WORDS);
    assert!(main.draft_page().is_some());
    let all = runtime.elements();
    one(&all, "draft-heading", 0);
    let tab = |one: &&ElementInfo| one.role == "tab" && one.label.as_deref() == Some(WORDS);
    assert_eq!(all.iter().filter(tab).count(), 0, "the title goes too");
}

/// The dots would only flash where the server answers soon.
#[test]
fn the_dots_come_when_it_takes_long() {
    let mut runtime = scene_in("tools", SIZE, goes_on);
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Text("Now".into())));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    let mut came = None;
    for frame in 1..40 {
        runtime.frame(FRAME);
        let all = runtime.elements();
        let dots = keyed(&all, "pending");
        if came.is_none() && dots.iter().any(|one| is_seen(one)) {
            came = Some(frame);
        }
        time_goes_on(&mut runtime);
    }
    let came = came.expect("the dots");
    assert!((18..24).contains(&came), "in frame {came}");
}

/// What the server says, message by message, as the app takes it from its line.
struct Line {
    view: View,
    is_new: bool,
}

impl Line {
    fn new(runtime: &Runtime<App>) -> Self {
        Self {
            view: main_of(runtime).view.clone(),
            is_new: false,
        }
    }

    fn says(&mut self, say: impl FnOnce(&mut ThreadView, &mut ThreadRow)) {
        say_in(&mut self.view, say);
        self.is_new = true;
    }

    /// The window hears what there is to hear, and draws a frame.
    fn frame(&mut self, runtime: &mut Runtime<App>) {
        let news = std::mem::take(&mut self.is_new).then(|| self.view.clone());
        later(FRAME);
        runtime.update(|app, tx| {
            let main = app.main_mut().expect("paired");
            if let Some(view) = main.whole_ends(news, goes_on(), false) {
                main.show_at_once(view);
            }
            app::poll(app, 0.0, tx);
        });
        runtime.frame(FRAME);
    }
}

/// How the end of a turn comes in.
struct End {
    size: (f32, f32),
    /// What the list says of the thread before.
    ran: &'static str,
    /// The conversation has it in this frame, and the list in that one.
    thread: usize,
    list: usize,
    /// And knows after so many more that it was seen; none where the server refuses that.
    visit: Option<usize>,
    /// The window has the user's eyes.
    looks: bool,
    /// A letter is typed in every frame.
    types: bool,
}

impl Default for End {
    fn default() -> Self {
        Self {
            size: SIZE,
            ran: "runs",
            thread: 3,
            list: 4,
            visit: Some(3),
            looks: true,
            types: false,
        }
    }
}

/// What upstream's server says of the thread in its list, by what its turns do.
const ROWS: &str = include_str!("../../../client/tests/upstream/expected/queue_rows.json");

/// What a frame has of what goes when the turn ends.
#[derive(Clone, Debug, PartialEq)]
struct Ends {
    button: String,
    /// The words of the pill and the room they have. It is there or not, and never half.
    pill: Option<(Vec<String>, f32)>,
    /// The line "Working" in the conversation.
    works: bool,
    /// What the card in the list says of the turn.
    listed: Option<String>,
}

fn ends(runtime: &Runtime<App>, frame: usize) -> Ends {
    let all = runtime.elements();
    let film = Film::new(Place::thread(), "", &Outgoing::default());
    let button = film.button(&all).key.as_deref().map(str::to_owned);
    let key = main_of(runtime).pill_key();
    let pills = keyed(&all, &key);
    assert!(pills.len() < 2, "frame {frame}: two pills");
    let pill = pills.first().map(|pill| {
        let within = |one: &&ElementInfo| one.path.starts_with(&pill.path);
        let line = keyed(&all, "pill-line").into_iter().find(within);
        let line = line.unwrap_or_else(|| panic!("frame {frame}: an empty pill"));
        let seen = line.opacity * line.layer_opacity;
        assert!(seen > 0.99, "frame {frame}: the pill at {seen}");
        let words = { all.iter().filter(within) }
            .filter_map(|one| one.text.as_deref())
            // Not how long: that counts.
            .filter(|words| !words.starts_with(|one: char| one.is_ascii_digit()))
            .map(str::to_owned);
        (words.collect(), line.rect[2])
    });
    let working = keyed(&all, "working");
    let mut working = { working.iter() }.filter(|one| one.path.contains("/timeline/"));
    let listed = { all.iter() }
        .filter(|one| one.path.contains("t1/card") && is_seen(one))
        .filter_map(|one| one.text.as_deref())
        .find(|words| matches!(*words, "Working" | "Done"));
    Ends {
        button: button.expect("a button"),
        pill,
        works: working.next().is_some(),
        listed: listed.map(str::to_owned),
    }
}

/// The server's word of the thread in the list, in one of the cases of [`ROWS`].
fn listed(row: &mut ThreadRow, case: &str) {
    let mut thread = serde_json::from_str::<Value>(ROWS).expect("the rows")[case].take();
    assert!(thread.is_object(), "{case}");
    thread["id"] = json!(row.id);
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": [{"id": "p1", "title": row.project, "workspaceRoot": row.root}],
        "threads": [thread],
    }});
    let mut fold = ShellFold::default();
    fold.apply(serde_json::from_value::<ShellItem>(item).expect("a snapshot"));
    let view = fold.view();
    let said = view.thread(&row.id).expect("its row");
    // Only what a turn changes: the rest is as the scene has it.
    row.facts = said.facts.clone();
    row.glance = said.glance.clone();
    row.run = said.run;
    row.marks = said.marks.clone();
    row.error.clone_from(&said.error);
    (row.state, row.section, row.since) = (said.state, said.section, said.since);
}

/// The agent's last words, while they come or once they are there; and the turn they are of.
fn writes(thread: &mut ThreadView, is_streaming: bool, status: RunStatus) {
    let mut items = thread.items.to_vec();
    items.retain(|item| item.id != "last-words");
    let ended = (!is_streaming).then_some(NOW + 3_000);
    items.push(Arc::new(Item {
        id: "last-words".into(),
        run: Some("run".into()),
        status: match is_streaming {
            true => Status::Running,
            false => Status::Done,
        },
        ending: None,
        started: Some(NOW),
        completed: ended,
        kind: Kind::Assistant {
            text: "The lamp is lit.".into(),
            streaming: is_streaming,
        },
        message: Some("last-words".into()),
    }));
    thread.items = items.into();
    let mut runs = thread.runs.to_vec();
    runs.retain(|run| run.id != "run");
    runs.push(RunTimes {
        id: "run".into(),
        status,
        started: Some(NOW),
        completed: ended.filter(|_| status != RunStatus::Running),
        ..runs.last().expect("a turn").clone()
    });
    thread.runs = runs.into();
}

/// The turn has run for a while, and the pill names what it does.
fn runs_on(size: (f32, f32), looks: bool) -> (Runtime<App>, Ends) {
    runs_as("runs", size, looks)
}

/// And the list says this of it.
fn runs_as(ran: &str, size: (f32, f32), looks: bool) -> (Runtime<App>, Ends) {
    let mut runtime = scene_in("tools", size, goes_on);
    runtime.update(move |app, _| app.main_mut().expect("paired").set_viewing(looks));
    server_says(&mut runtime, |thread, row| {
        writes(thread, true, RunStatus::Running);
        listed(row, ran);
    });
    settle(&mut runtime);
    later(2.5);
    time_goes_on(&mut runtime);
    settle(&mut runtime);
    let start = ends(&runtime, 0);
    assert_eq!((start.button.as_str(), start.works), ("stop", true));
    let (words, _) = start.pill.as_ref().expect("the pill");
    assert!(words.iter().any(|one| one == "Writing"), "{words:?}");
    let is_wide = size.0 > 800.0;
    assert_eq!(start.listed.as_deref(), is_wide.then_some("Working"));
    (runtime, start)
}

/// Every frame from the last words to some time after the turn: Stop gives way to Send, the pill
/// and "Working" go, in the conversation and in the list, all in one frame, and nothing of it does
/// anything before or after.
fn end(case: &End) -> Runtime<App> {
    let (mut runtime, mut start) = runs_as(case.ran, case.size, case.looks);
    if case.types {
        runtime.click("message");
        type_in(&mut runtime, "a");
        settle(&mut runtime);
        // A field with words has Send while the turn runs too.
        start = ends(&runtime, 0);
        assert_eq!(start.button, "send");
    }
    let mut line = Line::new(&runtime);
    let over = Ends {
        button: "send".to_owned(),
        pill: None,
        works: false,
        // Of what nobody looks at the list says that it is there.
        listed: (!case.looks && case.size.0 > 800.0).then(|| "Done".to_owned()),
    };
    let whole = case.thread.max(case.list);
    for frame in 0..whole + 30 {
        // The words are over a little before the turn.
        if frame == 0 {
            line.says(|thread, _| writes(thread, false, RunStatus::Running));
        }
        if frame == case.thread {
            line.says(|thread, _| writes(thread, false, RunStatus::Completed));
        }
        if frame == case.list {
            line.says(|_, row| listed(row, "ended"));
        }
        if case.visit.is_some_and(|visit| frame == whole + visit) && case.looks {
            line.says(|_, row| listed(row, "ended and seen"));
        }
        if case.types {
            runtime.key(KeyEvent::from(Key::Text("a".into())));
        }
        line.frame(&mut runtime);
        let wanted = if frame < whole { &start } else { &over };
        let mut now = ends(&runtime, frame);
        // The row leaves "Working" for the list, where what comes is not seen for its first 64 ms
        // (`UNSEEN` of the parts, the web app's own).
        if (whole..whole + 4).contains(&frame) && over.listed.is_some() && now.listed.is_none() {
            now.listed.clone_from(&over.listed);
        }
        assert_eq!(&now, wanted, "frame {frame}");
    }
    runtime
}

#[test]
fn a_turn_ends() {
    end(&End::default());
}

#[test]
fn a_turn_ends_in_the_list_first() {
    end(&End {
        thread: 6,
        list: 3,
        ..End::default()
    });
}

#[test]
fn a_turn_ends_on_a_slow_line() {
    end(&End {
        list: 8,
        visit: Some(14),
        ..End::default()
    });
}

#[test]
fn a_turn_ends_in_a_narrow_window() {
    end(&End {
        size: (400.0, 860.0),
        ..End::default()
    });
}

/// A letter that comes with the end does not make it fade.
#[test]
fn a_turn_ends_while_one_types() {
    end(&End {
        types: true,
        ..End::default()
    });
}

/// The turn only waits for its own work, which the server says in another way.
#[test]
fn a_turn_ends_that_waited_for_its_work() {
    end(&End {
        ran: "waits for its work",
        ..End::default()
    });
}

/// "Done" stays until the user is back, and until the server has heard of that.
#[test]
fn a_turn_that_ends_while_nobody_looks_is_done() {
    let mut runtime = end(&End {
        looks: false,
        ..End::default()
    });
    let done = |runtime: &Runtime<App>| ends(runtime, 0).listed.as_deref() == Some("Done");
    settle(&mut runtime);
    later(120.0);
    time_goes_on(&mut runtime);
    settle(&mut runtime);
    assert!(done(&runtime), "after two minutes");
    runtime.update(|app, _| app.main_mut().expect("paired").set_viewing(true));
    let mut line = Line::new(&runtime);
    for frame in 0..10 {
        line.frame(&mut runtime);
        assert!(done(&runtime), "frame {frame} of one who is back");
    }
    line.says(|_, row| listed(row, "ended and seen"));
    line.frame(&mut runtime);
    assert_eq!(ends(&runtime, 0).listed, None);
}

/// The provider's error is told a frame before the turn that it ends, and the list has it last: its
/// row comes whole, with its "Retry", in the frame in which "Working" goes.
#[test]
fn an_error_comes_whole_with_the_end() {
    let (mut runtime, _) = runs_on(SIZE, true);
    server_says(&mut runtime, |thread, _| asks(thread));
    settle(&mut runtime);
    let mut line = Line::new(&runtime);
    let mut rows = Vec::new();
    for frame in 0..20 {
        if frame == 1 {
            line.says(|thread, _| {
                writes(thread, false, RunStatus::Running);
                goes_wrong(thread);
            });
        }
        if frame == 2 {
            line.says(|thread, _| {
                let mut runs = thread.runs.to_vec();
                let run = runs.last_mut().expect("the turn");
                (run.status, run.completed) = (RunStatus::Failed, Some(NOW + 3_000));
                thread.runs = runs.into();
            });
        }
        if frame == 4 {
            line.says(|_, row| listed(row, "failed"));
        }
        line.frame(&mut runtime);
        let all = runtime.elements();
        let row = keyed(&all, "went-wrong").first().map(|row| row.rect[3]);
        let works = ends(&runtime, frame).works;
        assert_eq!(row.is_some(), !works, "frame {frame}");
        let retry = |one: &ElementInfo| one.text.as_deref() == Some("Retry");
        assert_eq!(all.iter().any(retry), !works, "frame {frame}: Retry");
        rows.extend(row.map(|high| (frame, high)));
    }
    let (first, high) = *rows.first().expect("the error");
    assert_eq!(first, 4);
    assert!(
        rows.iter().all(|(_, now)| (now - high).abs() < STANDS),
        "{rows:?}"
    );
}

/// The message that began the turn: what "Retry" sends again.
fn asks(thread: &mut ThreadView) {
    let mut items = thread.items.to_vec();
    let mut asked = { items.iter() }
        .find(|item| matches!(item.kind, Kind::User { .. }))
        .map(|item| Item::clone(item))
        .expect("a message");
    let at = items.iter().position(|item| item.id == "last-words");
    (asked.id, asked.run, asked.message) = ("asked".into(), Some("run".into()), None);
    items.insert(at.expect("the last words"), Arc::new(asked));
    thread.items = items.into();
}

/// The provider's error, after the last words.
fn goes_wrong(thread: &mut ThreadView) {
    let mut items = thread.items.to_vec();
    let mut item = Item::clone(items.last().expect("the last words"));
    item.id = "went-wrong".into();
    item.message = None;
    item.status = Status::Failed;
    item.kind = Kind::Error(Failure {
        label: "Provider error".into(),
        detail: "The provider closed the connection.".into(),
        failed: true,
        ..Failure::default()
    });
    items.push(Arc::new(item));
    thread.items = items.into();
}

/// How long the words of the error are.
fn error_said(thread: &ThreadView) -> usize {
    let words = thread.items.iter().find_map(|item| match &item.kind {
        Kind::Error(error) if item.id == "went-wrong" => Some(error.detail.len()),
        _ => None,
    });
    words.unwrap_or_default()
}

/// The turn goes on after an error: that one was waited for once, and what comes later is shown as
/// it comes.
#[test]
fn an_error_that_ends_nothing_is_waited_for_once() {
    let (mut runtime, _) = runs_on(SIZE, true);
    let mut line = Line::new(&runtime);
    line.says(|thread, _| {
        writes(thread, false, RunStatus::Running);
        goes_wrong(thread);
    });
    let shown = |runtime: &Runtime<App>| {
        let thread = main_of(runtime).view.thread.clone().expect("the thread");
        let wrong = thread.items.iter().any(|item| item.id == "went-wrong");
        (wrong, error_said(&thread))
    };
    let mut came = None;
    for frame in 0..40 {
        // A piece of news in each frame.
        line.says(|thread, _| {
            let mut items = thread.items.to_vec();
            let last = Arc::make_mut(items.last_mut().expect("the error"));
            if let Kind::Error(error) = &mut last.kind {
                error.detail.push('.');
            }
            thread.items = items.into();
        });
        line.frame(&mut runtime);
        let (wrong, said) = shown(&runtime);
        if wrong {
            came.get_or_insert(frame);
            let told = error_said(line.view.thread.as_ref().expect("the thread"));
            assert_eq!(said, told, "frame {frame} is not of the newest news");
        }
    }
    let came = came.expect("the error");
    assert!((5..=8).contains(&came), "in frame {came}");
}

/// The conversation's word is enough where the list's does not come.
#[test]
fn an_end_does_not_wait_for_a_list_that_says_nothing() {
    let (mut runtime, _) = runs_on(SIZE, true);
    let mut line = Line::new(&runtime);
    line.says(|thread, _| writes(thread, false, RunStatus::Completed));
    let mut gone = None;
    for frame in 1..30 {
        line.frame(&mut runtime);
        if gone.is_none() && !ends(&runtime, frame).works {
            gone = Some(frame);
        }
    }
    let gone = gone.expect("the end");
    assert!((6..=8).contains(&gone), "in frame {gone}");
}

/// The queue of a turn that ends.
struct Next {
    /// The conversation has the end in this frame, and the list in that one.
    thread: usize,
    list: usize,
    /// The turn of the message that waits begins in this one, and the list has it one later.
    begins: usize,
    /// The message waits for the user.
    held: bool,
}

impl Next {
    fn begins(begins: usize) -> Self {
        Self {
            thread: 0,
            list: 1,
            begins,
            held: false,
        }
    }
}

/// Until the next turn begins nothing says that the agent rests, or all of it does. Whether it
/// works, by frame.
fn next_in_queue(case: &Next) -> Vec<bool> {
    let (mut runtime, start) = runs_on(SIZE, true);
    let (before, after) = match case.held {
        false => (
            "runs before one in the queue",
            "ended before one in the queue",
        ),
        true => ("runs with one held", "ended with one held"),
    };
    server_says(&mut runtime, |thread, row| {
        thread.queued = vec![Queued {
            run: "next".into(),
            message: "said-next".into(),
            text: "And the bell".into(),
            attachments: Vec::new(),
            editable: true,
            held: case.held,
            joins: None,
        }]
        .into();
        listed(row, before);
    });
    settle(&mut runtime);
    let mut line = Line::new(&runtime);
    let mut works = Vec::new();
    for frame in 0..case.begins + 20 {
        if frame == case.thread {
            line.says(|thread, _| writes(thread, false, RunStatus::Completed));
        }
        if frame == case.list {
            line.says(|_, row| listed(row, after));
        }
        if frame == case.begins {
            line.says(|thread, _| {
                thread.queued = Vec::new().into();
                let mut runs = thread.runs.to_vec();
                runs.push(RunTimes {
                    id: "next".into(),
                    status: RunStatus::Running,
                    completed: None,
                    ..runs.last().expect("a turn").clone()
                });
                thread.runs = runs.into();
            });
        }
        if frame == case.begins + 1 {
            line.says(|_, row| listed(row, "the next runs"));
        }
        line.frame(&mut runtime);
        let now = ends(&runtime, frame);
        let whole = now.button == "stop" && now.works && now.pill.is_some();
        // What waits can still be stopped: the server says "queued" of the thread.
        let rests = if case.held { "send" } else { "stop" };
        assert!(
            whole || now.button == rests && !now.works && now.pill.is_none(),
            "frame {frame}: {now:?} after {start:?}"
        );
        // In the list too, but for a turn that begins once the one before has gone.
        let rested = works.contains(&false);
        assert!(
            !whole || rested || now.listed == start.listed,
            "frame {frame}: {now:?}"
        );
        works.push(whole);
    }
    works
}

#[test]
fn nothing_blinks_between_two_turns_of_the_queue() {
    let works = next_in_queue(&Next::begins(8));
    assert!(works.iter().all(|works| *works), "{works:?}");
}

/// The queue does not go on: what ended is shown so, and what begins later too.
#[test]
fn a_queue_that_does_not_go_on_is_not_waited_for() {
    let works = next_in_queue(&Next::begins(40));
    let rests = works.iter().position(|works| !works).expect("the end");
    assert!((14..=17).contains(&rests), "in frame {rests}");
    assert!(works.last().is_some_and(|works| *works), "{works:?}");
}

/// Nothing is kept for longer than a queue may take, also where another part was missing first.
#[test]
fn what_is_missing_later_does_not_begin_the_wait_anew() {
    let works = next_in_queue(&Next {
        thread: 5,
        list: 0,
        ..Next::begins(40)
    });
    let rests = works.iter().position(|works| !works).expect("the end");
    assert!((14..=17).contains(&rests), "in frame {rests}");
}

/// A message that waits for the user is not going to begin.
#[test]
fn a_message_that_is_held_is_not_waited_for() {
    let works = next_in_queue(&Next {
        held: true,
        ..Next::begins(40)
    });
    assert_eq!(works.iter().position(|works| !works), Some(1), "{works:?}");
}

/// A thread that is loaded before it is opened is on no pane: its turn that ends there keeps
/// nothing of the window back.
#[test]
fn a_turn_that_nobody_sees_holds_nothing_up() {
    let (mut runtime, _) = runs_on(SIZE, true);
    let ahead = |view: &mut View, status| {
        let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
        writes(&mut thread, status == RunStatus::Running, status);
        thread.id = "t2".into();
        let one = Beside {
            thread: Arc::new(thread),
            changes: None,
            no_repository: false,
            details: Arc::default(),
        };
        view.beside = Arc::new([("t2".to_owned(), one)].into());
    };
    let mut line = Line::new(&runtime);
    ahead(&mut line.view, RunStatus::Running);
    let shell = Arc::make_mut(&mut line.view.shell);
    let row = { shell.threads.iter_mut() }.find(|row| row.id == "t2");
    listed(Arc::make_mut(row.expect("its row")), "runs");
    line.is_new = true;
    line.frame(&mut runtime);
    settle(&mut runtime);
    // It ends there, and the list has not heard of it.
    ahead(&mut line.view, RunStatus::Completed);
    line.says(|thread, _| writes(thread, false, RunStatus::Running));
    line.frame(&mut runtime);
    let main = main_of(&runtime);
    let shown = main.view.thread.as_deref().expect("the thread");
    let last = shown.items.last().expect("the last words");
    assert_eq!(last.status, Status::Done, "what the open thread says");
}

/// A server that does not take the visit goes on saying that the answer was not seen.
#[test]
fn a_visit_that_is_refused_leaves_it_done() {
    let mut runtime = end(&End {
        visit: None,
        ..End::default()
    });
    let visit = { actions(&runtime).iter().rev() }.find_map(|action| match action {
        Action::Call { number, call } if call.payload["type"] == "thread.visit" => Some(*number),
        _ => None,
    });
    let answer = Err(Refusal {
        tag: "EnvironmentAuthorizationError".into(),
        text: "No.".into(),
    });
    let number = visit.expect("a visit");
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("paired");
        main.heard(Event::Answered { number, answer });
        app::poll(app, 0.0, tx);
    });
    for frame in 0..5 {
        runtime.frame(FRAME);
        let listed = ends(&runtime, frame).listed;
        assert_eq!(listed.as_deref(), Some("Done"), "frame {frame}");
        time_goes_on(&mut runtime);
    }
}

/// A turn with steps that ends.
#[derive(Clone, Copy, Default)]
struct Ending {
    /// Entries before it in the thread.
    entries: usize,
    /// Lines of its answer after the first.
    lines: usize,
    /// How far the view is scrolled up from the end.
    up: f32,
    /// Or from the top down.
    down: Option<f32>,
    reduced: bool,
    /// Another window has the keyboard.
    beside: bool,
    /// The line is pressed in this frame.
    press: Option<usize>,
}

/// Where the answer stands while its turn ends, and the line that its work leaves.
struct Closes {
    /// The upper edge of its words in each frame, from the last one of the turn on.
    answer: Vec<f32>,
    /// The upper edge of the line, from the end on.
    line: Vec<f32>,
    /// The upper edge of what is read further up.
    read: Vec<f32>,
    /// The upper edge of the line of the answer that one reads, in the middle of the window.
    words: Vec<f32>,
}

/// The answer's words, as [`writes`] has them.
const ANSWER: &str = "The lamp is lit.";

/// What stands further up in a thread that is longer than the window.
fn earlier(number: usize) -> String {
    format!("Entry {number} of the log")
}

fn line_of_it(number: usize) -> String {
    format!("Line {number} of the answer")
}

/// [`writes`], with so many lines more.
fn writes_lines(thread: &mut ThreadView, is_streaming: bool, status: RunStatus, lines: usize) {
    writes(thread, is_streaming, status);
    let mut items = thread.items.to_vec();
    let last = Arc::make_mut(items.last_mut().expect("the answer"));
    let Kind::Assistant { text, .. } = &mut last.kind else {
        panic!("no answer");
    };
    for number in 0..lines {
        text.push_str("\n\n");
        text.push_str(&line_of_it(number));
    }
    thread.items = items.into();
}

fn closes(ending: Ending) -> Closes {
    let Ending {
        entries,
        lines,
        up,
        reduced,
        ..
    } = ending;
    let (mut runtime, _) = runs_on(SIZE, true);
    runtime.set_system_reduced_motion(reduced);
    server_says(&mut runtime, |thread, _| {
        let old = thread.items.to_vec();
        let of = |is: fn(&Kind) -> bool, id: String, run: &str| {
            let mut item = { old.iter().find(|item| is(&item.kind)) }
                .map(|item| Item::clone(item))
                .expect("one to go by");
            (item.id, item.run, item.message) = (id, Some(run.to_owned()), None);
            item
        };
        let asks = |id: &str, run: &str| {
            Arc::new(of(|kind| matches!(kind, Kind::User { .. }), id.into(), run))
        };
        let step = |id: &str| {
            let is_step = |kind: &Kind| matches!(kind, Kind::Tool(_));
            Arc::new(of(is_step, id.into(), "run"))
        };
        let says = |id: String, run: &str, words: String| {
            let mut item = of(|kind| matches!(kind, Kind::Assistant { .. }), id, run);
            item.kind = Kind::Assistant {
                text: words,
                streaming: false,
            };
            Arc::new(item)
        };
        let mut items = Vec::new();
        if entries > 0 {
            items.push(asks("log-asked", "r1"));
        }
        let log: Vec<String> = (0..entries).map(earlier).collect();
        items.extend((entries > 0).then(|| says("log".into(), "r1", log.join("\n\n"))));
        items.push(asks("asked", "run"));
        items.push(step("first-step"));
        let words = "It is dark up here. I look for the matches.";
        items.push(says("on-the-way".into(), "run", words.into()));
        items.push(step("second-step"));
        thread.items = items.into();
        writes_lines(thread, true, RunStatus::Running, lines);
    });
    settle(&mut runtime);
    if up > 0.0 {
        runtime.wheel(700.0, 300.0, up);
        settle(&mut runtime);
    }
    if let Some(down) = ending.down {
        runtime.wheel(700.0, 300.0, 20_000.0);
        settle(&mut runtime);
        runtime.wheel(700.0, 300.0, -down);
        settle(&mut runtime);
    }
    if ending.beside {
        runtime.window_focus(false);
        settle(&mut runtime);
    }
    let read = earlier(entries.saturating_sub(12));
    let top = |all: &[ElementInfo], words: &str| {
        { all.iter() }
            .filter(|one| one.path.contains("/timeline/") && !one.exiting && is_seen(one))
            .find(|one| one.text.as_deref().is_some_and(|text| text.contains(words)))
            .map(|one| one.rect[1])
    };
    let mut seen = Closes {
        answer: Vec::new(),
        line: Vec::new(),
        read: Vec::new(),
        words: Vec::new(),
    };
    // That of the lines in sight which is next to the middle.
    let middle = {
        let all = runtime.elements();
        let far = |number: &usize| {
            let place = top(&all, &line_of_it(*number));
            place.map(|top| (top - 430.0).abs())
        };
        let near = (0..lines).filter_map(|number| Some((number, far(&number)?)));
        near.min_by(|one, other| one.1.total_cmp(&other.1))
            .map(|(number, _)| line_of_it(number))
    };
    let mut line = Line::new(&runtime);
    for frame in 0..40 {
        if frame == 0 {
            line.says(|thread, _| writes_lines(thread, false, RunStatus::Running, lines));
        }
        if frame == 3 {
            line.says(|thread, row| {
                writes_lines(thread, false, RunStatus::Completed, lines);
                listed(row, "ended and seen");
            });
        }
        if ending.press == Some(frame) {
            runtime.click("turn-fold:run/fold");
        }
        line.frame(&mut runtime);
        let all = runtime.elements();
        let folds = keyed(&all, "fold");
        let own = { folds.iter() }.rfind(|one| one.path.contains("/timeline/") && is_seen(one));
        let steps = |id: &str| keyed(&all, id).into_iter().any(is_seen);
        if frame >= 2 {
            seen.answer.extend(top(&all, ANSWER));
            let words = middle.as_ref().and_then(|words| top(&all, words));
            seen.words.extend(words);
        }
        if frame >= 3 {
            let opened = ending.press.is_some_and(|press| frame >= press);
            assert!(
                opened || !steps("on-the-way"),
                "frame {frame}: the work is there"
            );
            seen.line.extend(own.map(|one| one.rect[1]));
        }
        seen.read.extend(top(&all, &read));
    }
    seen
}

fn stands(places: &[f32]) -> bool {
    places
        .windows(2)
        .all(|two| (two[1] - two[0]).abs() < STANDS)
}

/// It goes up at one pace, or stands. Returns how far.
fn goes_up_once(places: &[f32]) -> f32 {
    let far = places[0] - places[places.len() - 1];
    // Two tenths of a second are twelve frames.
    let most = (far / 9.0).max(STANDS);
    for (at, two) in places.windows(2).enumerate() {
        let by = two[0] - two[1];
        assert!((-0.1..most).contains(&by), "step {at}: {places:?}");
    }
    far
}

/// The pill says for a while what the turn changed, and goes by itself: nobody did anything, and
/// what one reads stays where it is.
#[test]
fn what_is_read_stays_when_the_pill_grows_old() {
    for size in [SIZE, (400.0, 860.0)] {
        // The time of the round before would be over what the pill says already.
        crate::LATER.set(0.0);
        let (mut runtime, _) = runs_on(size, true);
        let lines = 60;
        server_says(&mut runtime, |thread, _| {
            writes_lines(thread, true, RunStatus::Running, lines);
        });
        settle(&mut runtime);
        server_says(&mut runtime, |thread, row| {
            writes_lines(thread, false, RunStatus::Completed, lines);
            let changed = Turn {
                run: "run".into(),
                ordinal: 9,
                ready: true,
                totals: Totals {
                    count: 1,
                    additions: 1,
                    ..Totals::default()
                },
                completed: Some(NOW + 3_000),
                files: vec!["src/lamp.rs".into()],
                cut: false,
            };
            thread.turns = vec![changed].into();
            listed(row, "ended and seen");
        });
        settle(&mut runtime);
        let last = |runtime: &Runtime<App>| {
            let words = line_of_it(lines - 1);
            let all = runtime.elements();
            let mut found = { all.iter() }.filter(|one| is_seen(one) && !one.exiting);
            let found = found.find(|one| one.text.as_deref() == Some(&words));
            found.expect("the last line").rect[1]
        };
        let pill = |runtime: &Runtime<App>| {
            let all = runtime.elements();
            let words = { all.iter() }.filter(|one| one.path.contains("/pill-line"));
            words.filter_map(|one| one.text.clone()).collect::<String>()
        };
        let said = pill(&runtime);
        assert!(said.contains("1 file changed"), "{size:?}: {said:?}");
        let stood = last(&runtime);
        later(14.0);
        for frame in 0..30 {
            time_goes_on(&mut runtime);
            runtime.frame(FRAME);
            let now = last(&runtime);
            assert!(
                (now - stood).abs() < STANDS,
                "{size:?} {frame}: {stood} {now}"
            );
        }
        assert_eq!(pill(&runtime), "", "{size:?}");
    }
}

/// The steps make room for the line that says how long they took, and the answer, which one reads,
/// goes up once and at one pace: it does not jump.
#[test]
fn the_work_closes_in_one_movement() {
    let Closes { answer, line, .. } = closes(Ending::default());
    assert_eq!((answer.len(), line.len()), (38, 37), "{answer:?} {line:?}");
    assert!(stands(&line), "{line:?}");
    assert!(goes_up_once(&answer) > 30.0, "{answer:?}");
    assert!(stands(&answer[16..]), "{answer:?}");
    assert!(answer[8] > answer[16] + STANDS, "{answer:?}");
}

#[test]
fn the_work_closes_at_once_where_motion_is_reduced() {
    let Closes { answer, line, .. } = closes(Ending {
        reduced: true,
        ..Ending::default()
    });
    assert_eq!((answer.len(), line.len()), (38, 37), "{answer:?} {line:?}");
    assert!(answer[0] - answer[1] > 30.0, "{answer:?}");
    assert!(stands(&answer[1..]) && stands(&line), "{answer:?} {line:?}");
}

/// The end of what one follows stays where it is, and the pill leaves as much room as the line
/// under the answer takes.
#[test]
fn the_end_of_a_long_thread_stays_when_the_work_closes() {
    let Closes { answer, .. } = closes(Ending {
        entries: 60,
        ..Ending::default()
    });
    assert_eq!(answer.len(), 38);
    assert!(stands(&answer), "{answer:?}");
    assert!((answer[0] - answer[37]).abs() < STANDS, "{answer:?}");
}

#[test]
fn what_is_read_further_up_stays_when_the_work_closes() {
    let Closes { read, .. } = closes(Ending {
        entries: 60,
        up: 400.0,
        ..Ending::default()
    });
    assert_eq!(read.len(), 40, "{read:?}");
    assert!(stands(&read), "{read:?}");
    assert!((read[0] - read[39]).abs() < STANDS, "{read:?}");
}

/// One reads the answer while the turn ends, scrolled by less than its work was high, or by more: a
/// scroll that is shorter than the work cannot make up for all of it.
#[test]
fn what_is_read_of_a_long_answer_does_not_jump_when_the_work_closes() {
    let far = |ending: Ending| {
        let ending = Ending {
            lines: 60,
            ..ending
        };
        let Closes { words, .. } = closes(ending);
        assert_eq!(words.len(), 38, "{words:?}");
        goes_up_once(&words)
    };
    let down = |down: f32| {
        far(Ending {
            down: Some(down),
            ..Ending::default()
        })
    };
    for (by, moves) in [(20.0, true), (60.0, true), (800.0, false)] {
        let far = down(by);
        assert_eq!(far > 30.0, moves, "{by} from the top: {far}");
        assert!(moves || far < STANDS, "{by} from the top: {far}");
    }
    // On the way between them it is the one or the other.
    for by in [100.0, 140.0, 180.0, 240.0] {
        down(by);
    }
    // The end is over what was in sight.
    far(Ending {
        up: 30.0,
        ..Ending::default()
    });
}

/// Who reads beside an editor sees it as well.
#[test]
fn the_work_closes_in_one_movement_in_a_window_without_the_keyboard() {
    let Closes { answer, .. } = closes(Ending {
        beside: true,
        ..Ending::default()
    });
    assert_eq!(answer.len(), 38, "{answer:?}");
    assert!(goes_up_once(&answer) > 30.0, "{answer:?}");
}

/// The work is opened again before the answer has arrived: it goes back under it, and no further.
#[test]
fn a_press_on_the_line_while_the_work_closes_overshoots_nothing() {
    let Closes { answer, .. } = closes(Ending {
        press: Some(8),
        ..Ending::default()
    });
    let last = answer[answer.len() - 1];
    let most = answer.iter().copied().fold(f32::MIN, f32::max);
    assert!(most < last.max(answer[0]) + STANDS, "{answer:?}");
    assert!(last > answer[5] + 10.0, "{answer:?}");
}

/// Stop is pressed, and the server says that it stops: the pill has its words from the first frame
/// on, and is never an empty box.
#[test]
fn the_pill_is_never_empty_while_a_turn_stops() {
    let (mut runtime, _) = runs_on(SIZE, true);
    runtime.click("stop");
    let mut said = Vec::new();
    for frame in 0..20 {
        if frame == 2 {
            runtime.update(|app, _| {
                let main = app.main_mut().expect("paired");
                let mut view = main.view.clone();
                say_in(&mut view, |thread, _| {
                    thread.stop = Some(RunStop {
                        run: "run".into(),
                        unresponsive: false,
                        requested: Some(NOW + 3_000),
                        background: false,
                    });
                });
                main.show_at_once(view);
            });
        }
        time_goes_on(&mut runtime);
        runtime.frame(FRAME);
        let all = runtime.elements();
        let key = main_of(&runtime).pill_key();
        let pill = one(&all, &key, frame);
        let words = |one: &&ElementInfo| {
            let words = one.text.as_deref().unwrap_or_default();
            matches!(words, "Writing" | "Stopping") && one.path.starts_with(&pill.path)
        };
        let there: Vec<_> = all
            .iter()
            .filter(words)
            .filter(|one| !one.exiting)
            .collect();
        let [words] = there.as_slice() else {
            panic!("frame {frame}: {} times words", there.len());
        };
        let seen = words.opacity * words.layer_opacity;
        assert!(seen > 0.99, "frame {frame}: the words at {seen}");
        said.push(words.text.clone().unwrap_or_default());
    }
    said.dedup();
    assert_eq!(said, ["Writing", "Stopping"]);
}
