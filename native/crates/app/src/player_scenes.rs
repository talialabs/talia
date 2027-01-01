//! Made-up videos and sounds in their players. What plays them is made up too: it stands where it
//! is put, and nothing is heard.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f32::consts::PI;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use rune::{AudioClip, Color, El, Waker, el};
use serde_json::{Value, json};
use talia_native_client::events::Author;
use talia_native_client::file_link;
use talia_native_client::pictures::Media;
use talia_native_client::raw_audio::BARS;
use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::App;
use crate::app::players::Lost;
use crate::app::right::Surface;
use crate::app::viewer::attached_key;
use crate::clips::{Clip, Clips, Decoded, Shows, State};
use crate::scenes::{Scene, answer, item, show, thread_of, tools};
use crate::viewer_scenes::serve;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("players", |app| shown(app, false, Now::Shown)),
    ("players-dark", |app| shown(app, true, Now::Shown)),
    ("players-lost", |app| shown(app, false, Now::Lost)),
    ("players-lost-dark", |app| shown(app, true, Now::Lost)),
    ("players-full", |app| shown(app, false, Now::Full)),
    ("file-video", |app| tab(app, false, CLIP)),
    ("file-video-dark", |app| tab(app, true, CLIP)),
    ("file-sound", |app| tab(app, false, BELL)),
    ("file-sound-dark", |app| tab(app, true, BELL)),
];

enum Now {
    Shown,
    Lost,
    Full,
}

pub const HORN: &str = "media/horn.mp3";
pub const RUN: &str = "charts/run.mp4";
pub const QUAY: &str = "charts/quay.mp4";

const SAID: &str = "The horn, as it was recorded:\n\n![The horn](media/horn.mp3)\n\n\
Then the run of the lamp:\n\n![The run](charts/run.mp4)\n\n\
And from the quay, in the morning:\n\n![The quay](charts/quay.mp4)\n\nBoth start sooner now.";

/// One made-up video or sound.
pub struct MadeUp {
    video: bool,
    pub state: Cell<State>,
    pub time: Cell<f64>,
    pub length: Cell<Option<f64>>,
    pub size: Cell<Option<(u32, u32)>>,
    pub rate: Cell<f32>,
    pub muted: Cell<bool>,
    /// Whether it was last gone to roughly.
    pub roughly: Cell<bool>,
    /// Whether it got ready to be started.
    pub neared: Cell<bool>,
    /// Whether its file was written anew meanwhile.
    pub changed: Cell<bool>,
    /// Whether it has something new to draw.
    pub brings: Cell<bool>,
    /// The most points it takes across, and whether the system's player reads the address itself.
    pub shows: Cell<(f32, bool)>,
}

impl Clip for MadeUp {
    fn nears(&self) -> bool {
        !self.neared.replace(true)
    }

    fn play(&self) {
        if self.state.get() == State::Ended {
            self.time.set(0.0);
        }
        self.state.set(State::Playing);
    }

    fn brings(&self) -> bool {
        self.brings.take()
    }

    fn changed(&self) -> bool {
        self.changed.get()
    }

    fn pause(&self) {
        if self.state.get() == State::Playing {
            self.state.set(State::Ready);
        }
    }

    fn seek(&self, seconds: f64, roughly: bool) {
        if self.state.get() == State::Ended {
            self.state.set(State::Ready);
        }
        self.time.set(seconds);
        self.roughly.set(roughly);
    }

    fn set_rate(&self, rate: f32) {
        self.rate.set(rate);
    }

    fn set_muted(&self, muted: bool) {
        self.muted.set(muted);
    }

    fn state(&self) -> State {
        self.state.get()
    }

    fn time(&self) -> f64 {
        self.time.get()
    }

    fn length(&self) -> Option<f64> {
        self.length.get()
    }

    fn size(&self) -> Option<(u32, u32)> {
        self.size.get()
    }

    fn has_sound(&self) -> Option<bool> {
        Some(true)
    }

    /// An evening over water.
    fn draw(&self, place: El) -> El {
        if !self.video {
            return place;
        }
        place
            .linear_gradient(
                PI,
                [
                    (0.0, Color::srgb(0x22304f)),
                    (0.55, Color::srgb(0xd98a6a)),
                    (0.56, Color::srgb(0x33506b)),
                    (1.0, Color::srgb(0x141f2e)),
                ],
            )
            .center()
            .child(
                el().size(44.0, 44.0)
                    .radius(22.0)
                    .fill(Color::srgb(0xffe2b0)),
            )
    }
}

/// What was made, by the last part of its address, and how often.
#[derive(Default)]
pub struct Made {
    clips: RefCell<HashMap<String, Rc<MadeUp>>>,
    pub times: Cell<usize>,
    /// A sound's file can be read whole.
    pub reads: Cell<bool>,
    /// Nothing is known of a new one yet, as of one over a slow line.
    pub slow: Cell<bool>,
}

impl Made {
    /// The newest of this name.
    ///
    /// # Panics
    /// Where none was made.
    #[must_use]
    pub fn clip(&self, name: &str) -> Rc<MadeUp> {
        match self.clips.borrow().get(name) {
            Some(clip) => Rc::clone(clip),
            None => panic!("no player of {name}"),
        }
    }

    fn make(&self, address: &str, video: bool) -> Rc<MadeUp> {
        let name = file_link::decode(address.rsplit('/').next().unwrap_or_default());
        self.times.set(self.times.get() + 1);
        let slow = self.slow.get();
        let state = if slow { State::Loading } else { State::Ready };
        let length = if video { 42.0 } else { 108.0 };
        let clip = Rc::new(MadeUp {
            video,
            state: Cell::new(state),
            time: Cell::new(0.0),
            length: Cell::new((!slow).then_some(length)),
            size: Cell::new((video && !slow).then_some((1280, 720))),
            rate: Cell::new(1.0),
            muted: Cell::new(false),
            roughly: Cell::new(false),
            neared: Cell::new(false),
            changed: Cell::new(false),
            brings: Cell::new(false),
            shows: Cell::default(),
        });
        { self.clips.borrow_mut() }.insert(name, Rc::clone(&clip));
        clip
    }
}

struct Shelf(Rc<Made>);

impl Clips for Shelf {
    fn video(&self, address: &str, shows: Shows, _: Option<Waker>) -> Rc<dyn Clip> {
        let clip = self.0.make(address, true);
        clip.shows.set((shows.most.0, shows.plain));
        clip
    }

    fn sound(&self, address: &str, _: Option<Waker>) -> Rc<dyn Clip> {
        self.0.make(address, false)
    }

    fn read_sound(&self, _: AudioClip, _: Option<Waker>) -> Option<Rc<dyn Clip>> {
        Some(self.0.make("read", false))
    }

    /// At once, and always the same swell.
    fn read(&self, _: Arc<[u8]>, _: Option<Waker>) -> Receiver<Decoded> {
        #[expect(clippy::cast_precision_loss, reason = "a few bars")]
        let bars = (0..BARS)
            .map(|bar| 0.2 + 0.8 * (bar as f32 * 0.7).sin().abs())
            .collect();
        let sound = AudioClip::decode(crate::raw_audio_scenes::sound()).ok();
        let (tell, told) = channel();
        // The other end is right here.
        let _ = tell.send(
            sound
                .filter(|_| self.0.reads.get())
                .map(|sound| (sound, bars)),
        );
        told
    }
}

fn sent(id: &str, name: &str, mime: &str, bytes: u64) -> Value {
    json!({"type": "file", "id": id, "name": name, "mimeType": mime, "sizeBytes": bytes})
}

/// A message with a sound, and an answer with a sound and two videos.
pub fn set_up(app: &mut App, dark: bool) -> Rc<Made> {
    let made = put_up(app, dark);
    if let Some(main) = app.main_mut() {
        main.want_answer_media("said");
        main.want_attached_media("hum", Media::Audio);
        serve(main);
    }
    made
}

/// The same, of which nothing was asked for yet.
pub fn put_up(app: &mut App, dark: bool) -> Rc<Made> {
    let made = Rc::new(Made::default());
    made.reads.set(true);
    let asked = Kind::User {
        text: "Is this the horn you mean?".into(),
        attachments: vec![sent("hum", "Lamp hum.m4a", "audio/mp4", 1_640_000)],
        context: Value::Null,
        retried: false,
        steer: None,
        author: Author::You,
        fresh: false,
        script: None,
        switch: None,
    };
    let asked = item("ask", "r1", Status::Done, asked);
    let items = vec![asked, answer("said", "r1", SAID)];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    if let Some(main) = app.main_mut() {
        main.set_clips(Some(Rc::new(Shelf(Rc::clone(&made)))), None);
    }
    made
}

/// What the pane of the side chat keeps its sound under.
pub const HORN_ASIDE: &str = "\0beside:aside\0media/horn.mp3";

/// The same thread with a side chat beside it, whose answer has a sound and two videos of its own.
pub fn set_up_aside(app: &mut App, dark: bool) -> Rc<Made> {
    let made = set_up(app, dark);
    if let Some(main) = app.main_mut() {
        let items = vec![answer("told", "s1", SAID)];
        let mut side = thread_of(items, &[("s1", RunStatus::Completed)]);
        side.id = "aside".into();
        // The server's list has it, with the folder its paths are told from.
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        let open = main.thread_id().unwrap_or_default();
        if let Some(row) = shell.threads.iter().find(|row| row.id == open) {
            let mut listed = (**row).clone();
            listed.id = "aside".to_owned();
            shell.threads.push(Arc::new(listed));
        }
        view.shell = Arc::new(shell);
        main.show_at_once(view);
        main.open_side_chat("aside");
        main.hold_side_view("aside", side);
        main.want_answer_media_of(Some("aside"), "told");
        serve(main);
    }
    made
}

fn shown(app: &mut App, dark: bool, now: Now) {
    let made = set_up(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.press_player(HORN);
    made.clip("horn.mp3").time.set(31.0);
    match now {
        Now::Shown => {
            main.press_player(RUN);
            main.drag_player(RUN, 12.0, false);
            main.press_player(RUN);
            main.press_player(HORN);
        }
        Now::Lost => {
            main.press_player(HORN);
            made.clip("run.mp4").state.set(State::Failed);
            main.lose_player(QUAY, Lost::Gone);
            main.lose_player(&attached_key("hum"), Lost::Unplayable);
        }
        Now::Full => {
            main.drag_player(QUAY, 17.0, false);
            main.fill_with_player(QUAY, "quay.mp4");
        }
    }
}

/// A video of the project, open in a tab.
pub const CLIP: &str = "charts/night run.mp4";
/// A sound that is no file of the project.
pub const BELL: &str = "/srv/sounds/harbour bell.mp3";

/// The tab of this file beside a thread that names no video or sound itself.
pub fn set_up_tab(app: &mut App, dark: bool, path: &str) -> Rc<Made> {
    let made = Rc::new(Made::default());
    tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_clips(Some(Rc::new(Shelf(Rc::clone(&made)))), None);
        main.open_surface(Surface::File(path.to_owned()));
        serve(main);
    }
    made
}

fn tab(app: &mut App, dark: bool, path: &str) {
    let made = set_up_tab(app, dark, path);
    let Some(main) = app.main_mut() else { return };
    let name = path.rsplit('/').next().unwrap_or(path);
    let Some((key, _)) = main.player_of_tab(&Surface::File(path.to_owned())) else {
        return;
    };
    main.press_player(&key);
    made.clip(name).time.set(17.0);
    main.press_player(&key);
}
