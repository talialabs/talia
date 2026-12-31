//! A message is sent, and every frame is looked at, from the key to the turn that runs: the words
//! stand from the first one on, once and at full height, and nothing in the thread jumps back,
//! flickers or turns grey for a moment. A new case is one more [`Case`].

use std::collections::HashMap;
use std::sync::Arc;

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{self, App};
use talia_native::scenes::NOW;
use talia_native_client::devices::component;
use talia_native_client::send::Outgoing;
use talia_native_client::shell::{Section, ThreadRow, ThreadState};
use talia_native_client::thread::{Item, Kind, RunStatus, RunTimes, Status, Steer, ThreadView};
use talia_native_client::{Action, Event, News};

use crate::forks::side_faults::{ASIDE, item, open_aside};
use crate::on_its_way::row_of;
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
            conversation: "/side-timeline/",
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
}

/// What must not change once the message is sent.
#[derive(Clone, Copy, Debug)]
struct Stands {
    row_high: f32,
    field: [f32; 4],
    button: [f32; 4],
    fill: rune::Color,
}

fn keyed<'a>(all: &'a [ElementInfo], key: &str) -> Vec<&'a ElementInfo> {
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
        }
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
        let stands = Stands {
            row_high: one(&all, &self.row, frame).rect[3],
            field: one(&all, &self.place.field, frame).rect,
            button: self.button(&all).rect,
            fill: self.button(&all).fill,
        };
        let first = *self.first.get_or_insert(stands);
        let same = |one: f32, other: f32| (one - other).abs() < STANDS;
        assert!(same(first.row_high, stands.row_high), "{frame}: {stands:?}");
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
            .filter(|one| one.text.as_deref() == Some(self.words.as_str()))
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
fn server_says(runtime: &mut Runtime<App>, say: impl FnOnce(&mut ThreadView, &mut ThreadRow)) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
        let shell = Arc::make_mut(&mut view.shell);
        let row = { shell.threads.iter_mut() }.find(|row| row.id == thread.id);
        say(&mut thread, Arc::make_mut(row.expect("its row")));
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
        app::poll(app, 0.0, tx);
    });
}

/// The server's row of the message, which has no turn yet.
fn row_comes(runtime: &mut Runtime<App>, message: &Outgoing) {
    server_says(runtime, |thread, _| {
        let id = format!("turn-item:message:{}", component(&message.id));
        row_of(thread, &id, message);
    });
}

/// The server has the message, and the turn it starts runs.
fn turn_runs(runtime: &mut Runtime<App>, message: &Outgoing) {
    server_says(runtime, |thread, row| {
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
                started: Some(NOW),
                completed: None,
                ..runs.last().expect("a turn").clone()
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
        row.state = ThreadState::Working;
        row.section = Section::Working;
        row.since = Some(NOW);
    });
}

/// Time goes on by one frame, and the window hears what there is to hear.
fn time_goes_on(runtime: &mut Runtime<App>) {
    later(FRAME);
    runtime.update(|app, tx| {
        app::poll(app, 0.0, tx);
    });
}

/// The message that was sent last.
fn newest(runtime: &Runtime<App>) -> Outgoing {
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

/// The server says what is in the side chat.
fn aside_says(runtime: &mut Runtime<App>, sequence: u64, items: &[Value], runs: &Value) {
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
    runtime.key(KeyEvent::from(Key::Enter));
    runtime.frame(FRAME);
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
