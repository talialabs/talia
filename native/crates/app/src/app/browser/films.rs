//! Recording a page that runs in this computer's web engine, for an agent (`preview_recording_start`)
//! or for the person ([`crate::app::browser_record`]): what the engine shows of that page, and the
//! agent's pointer over it. As in T3 Code it is the page alone, never the window, the screen or a
//! sound, and the person's own pointer is in their own recording only. An agent's lies among the
//! pages' downloads until the server has it.

use std::path::PathBuf;
use std::sync::Arc;

use rune::Color;
use talia_native_client::browser::driver::{Driver, Film, Heard};
use talia_native_client::browser_record::input::{Controller, Input, Options};
use talia_native_client::browser_record::{Most, Over, Tap};
use talia_native_client::time::Millis;

use super::here::Page;
use crate::app::Main;
use crate::web_engine::tab::{Does, Frame, Hand, MOST_PIXELS};

type Key = (String, String);

/// A page that shows nothing is recorded all the same, from when it does (`CAPTURE_TIMEOUT`).
const FIRST: Millis = 3_000;
/// So long the last picture is waited for (`LAST_FRAME`).
const LAST: Millis = 1_000;

/// So long after what the person did they are the one who moves the page (`handleHumanInput`).
const HAND: Millis = 750;

/// What recordings take from the app.
#[derive(Clone, Copy)]
pub(in crate::app) struct Lent {
    pub clock: fn() -> Millis,
    /// The pointer's, and its ground's.
    pub colors: (Color, Color),
}

/// The page's pictures, for whoever records it: one asks the engine, however many there are.
#[derive(Default)]
pub(super) struct Camera {
    /// The time between two pictures.
    every: Millis,
    due: Millis,
    /// How many pictures the engine still owes, and when it was asked last.
    owes: u32,
    asked: Millis,
    last: Option<Frame>,
    page: (f64, f64),
    /// So long the person counts as the one who moves the page.
    hand: Option<Millis>,
}

impl Camera {
    /// For a recording that begins, also beside another: it needs what the page shows already.
    fn begins(&mut self, now: Millis) {
        *self = Self {
            owes: self.owes,
            ..Self::default()
        };
        self.asked(now);
    }

    /// Whether the engine is asked for a picture now, where `has_room` says that one would be written.
    fn asks(&mut self, now: Millis, has_room: bool) -> bool {
        // One that an engine does not answer is not waited for.
        if self.owes > 0 && now - self.asked < LAST || now < self.due {
            return false;
        }
        // The picture is copied here, where the app draws.
        if !has_room {
            self.due = now + self.every;
            return false;
        }
        self.owes = 0;
        true
    }

    fn asked(&mut self, now: Millis) {
        self.owes += 1;
        self.asked = now;
        self.due = now + self.every;
    }
}

/// An agent's recording of a page.
pub(super) struct Filming {
    tap: Tap,
    path: PathBuf,
    /// Pictures in a second.
    rate: Millis,
    /// Who waits for its beginning, and how long.
    starts: Option<(u64, Millis)>,
    ends: Option<End>,
}

struct End {
    number: u64,
    to: PathBuf,
    until: Millis,
}

impl Drop for Filming {
    fn drop(&mut self) {
        if self.tap.stop().is_some() {
            // The thread that writes it has it open, and what it still writes goes with it.
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Filming {
    fn begun(&mut self, driver: &Driver) {
        if let Some((number, _)) = self.starts.take() {
            driver.hears(Heard::Filmed(number, Ok(())));
        }
    }
}

impl Page {
    fn taps(&self) -> impl Iterator<Item = &Tap> {
        let film = self.film.as_ref().map(|film| &film.tap);
        film.into_iter().chain(&self.movie)
    }

    pub(super) fn is_recorded(&self) -> bool {
        self.film.is_some() || self.movie.is_some()
    }

    fn tells(&self, input: &Input) {
        for tap in self.taps() {
            tap.input(input.clone());
        }
    }

    /// What the person does is for their own recording: an agent's shows what the agent does.
    fn tells_person(&self, input: Input) {
        if let Some(tap) = &self.movie {
            tap.input(input);
        }
    }

    fn films(&mut self, now: Millis) {
        self.camera.begins(now);
        self.tells(&Input::Control(Controller::Nobody));
        self.keeps(true);
        self.does(Does::Frame(true));
    }

    fn takes(&mut self, frame: Frame) {
        let page = (frame.points.0 / self.zoom, frame.points.1 / self.zoom);
        if std::mem::replace(&mut self.camera.page, page) != page {
            self.tells(&Input::Page(page.0, page.1));
        }
        // A page at rest costs nothing.
        if self.camera.last.as_ref() != Some(&frame) {
            for tap in self.taps() {
                tap.seen_shared(&frame.rgba, frame.size);
            }
            self.camera.last = Some(frame);
        }
    }
}

impl Main {
    /// Does what the server wants of a page's recording.
    pub(super) fn films(&mut self, key: &Key, number: u64, film: Film) {
        let here = &mut self.browser.here;
        let now = here.films.map_or(0, |lent| (lent.clock)());
        let (lent, folder) = (here.films, here.downloads.clone());
        let Some(page) = here.pages.get_mut(key) else {
            return;
        };
        let Some(driver) = page.driver.clone() else {
            return;
        };
        let fails = |why: &str| driver.hears(Heard::Filmed(number, Err(why.to_owned())));
        match film {
            Film::Drop => page.film = None,
            Film::Stop { to } => match &mut page.film {
                Some(film) => {
                    film.begun(&driver);
                    let until = now + LAST;
                    film.ends = Some(End { number, to, until });
                    // Of what the page shows from now on.
                    page.camera.asked(now);
                    page.does(Does::Frame(false));
                }
                None => fails("No recording is active for this tab."),
            },
            Film::Start { rate, most } => {
                page.film = None;
                let (Some(lent), Some(folder)) = (lent, folder) else {
                    return fails("The app cannot record now.");
                };
                let path = folder.join(format!("recording-{number}-{now}.mp4"));
                let tap = Tap::default();
                let over = Over {
                    options: Options {
                        keys: false,
                        mouse: true,
                        stays: true,
                    },
                    stamp: crate::browser_record_paint::stamp(lent.colors.0, lent.colors.1),
                };
                let most = Most {
                    bytes: most,
                    pixels: MOST_PIXELS,
                };
                // Its pictures come decoded.
                let decode = Arc::new(|_: &[u8]| None);
                let clock = Arc::new(lent.clock);
                if let Err(error) =
                    tap.start_over(&path, decode, rate, clock, Some(over), Some(most))
                {
                    return fails(&error.to_string());
                }
                page.film = Some(Filming {
                    tap,
                    path,
                    rate: rate.into(),
                    starts: Some((number, now + FIRST)),
                    ends: None,
                });
                page.films(now);
            }
        }
    }

    /// The person records a page that runs here. False when it does not.
    pub(in crate::app) fn records_here(&mut self, key: &Key, tap: Tap, now: Millis) -> bool {
        let page = self.browser.here.pages.get_mut(key);
        let Some(page) = page.filter(|page| page.web.is_some()) else {
            return false;
        };
        page.movie = Some(tap);
        page.films(now);
        true
    }

    pub(in crate::app) fn recorded_here(&mut self, key: &Key) {
        if let Some(page) = self.browser.here.pages.get_mut(key) {
            page.movie = None;
        }
    }

    /// The app ends.
    pub(in crate::app) fn drop_films(&mut self) {
        for page in self.browser.here.pages.values_mut() {
            page.film = None;
        }
    }

    /// The agent's pointer went there.
    pub(super) fn points_in_film(&self, key: &Key, (x, y): (f64, f64), click: bool) {
        if let Some(page) = self.browser.here.pages.get(key) {
            page.tells(&Input::Agent { x, y, click });
        }
    }

    /// The person's pointer did this.
    pub(super) fn is_handled(&mut self, key: &Key, hand: Hand, now: Millis) {
        let Some(page) = self.browser.here.pages.get_mut(key) else {
            return;
        };
        let zoom = page.zoom;
        let input = match hand {
            Hand::Move(x, y) => Input::Move(x / zoom, y / zoom),
            Hand::Down(x, y) => Input::Down(x / zoom, y / zoom),
            Hand::Up(x, y) => Input::Up(x / zoom, y / zoom),
            Hand::Left => return page.tells_person(Input::Left),
        };
        if page.camera.hand.replace(now + HAND).is_none() {
            page.tells_person(Input::Control(Controller::Human));
        }
        page.tells_person(input);
    }

    /// The page shows this now, or the same as before.
    pub(super) fn is_filmed(&mut self, key: &Key, frame: Option<Frame>) {
        let Some(page) = self.browser.here.pages.get_mut(key) else {
            return;
        };
        if !page.is_recorded() {
            return;
        }
        page.camera.owes = page.camera.owes.saturating_sub(1);
        if let Some(frame) = frame {
            // Behind the words that a page did not load the engine still has the one before.
            if page.place.failure.is_none() {
                page.takes(frame);
            }
            if let (Some(film), Some(driver)) = (&mut page.film, &page.driver) {
                film.begun(driver);
            }
        }
    }

    /// Asks for the next pictures, and ends what is to end. When to come again.
    pub(super) fn tend_films(&mut self, now: Millis) -> Option<Millis> {
        let rate = Millis::from(self.page_recording_rate());
        let mut due = None::<Millis>;
        for page in self.browser.here.pages.values_mut() {
            page.tends_film(now);
            // The server's own pages are kept for their agents too.
            if page.driver.is_none() {
                page.keeps(page.is_recorded());
            }
            if !page.is_recorded() {
                page.camera = Camera::default();
                continue;
            }
            if page.camera.hand.take_if(|until| *until <= now).is_some() {
                page.tells_person(Input::Control(Controller::Nobody));
            }
            let agents = page.film.as_ref().map(|film| film.rate);
            let rate = agents.max(page.movie.is_some().then_some(rate));
            page.camera.every = 1000 / rate.unwrap_or(1).clamp(1, 60);
            let film = page.film.as_ref();
            let ends = film.and_then(|film| film.ends.as_ref()?.until.into());
            // An agent's that ends waits for its last picture, and no other is asked for it alone.
            let is_over = ends.is_some() && page.movie.is_none();
            let has_room = page.taps().any(Tap::has_room);
            let mut next = if is_over {
                now + LAST
            } else if page.camera.asks(now, has_room) {
                page.camera.asked(now);
                page.does(Does::Frame(page.camera.last.is_none()));
                page.camera.due
            } else if page.camera.owes > 0 {
                page.camera.due.max(page.camera.asked + LAST)
            } else {
                page.camera.due
            };
            for at in [ends, page.camera.hand].into_iter().flatten() {
                next = next.min(at);
            }
            due = Some(due.map_or(next, |due| due.min(next)));
        }
        due
    }
}

impl Page {
    /// Begins and ends what an agent has recorded.
    fn tends_film(&mut self, now: Millis) {
        let Some(driver) = self.driver.clone() else {
            self.film = None;
            return;
        };
        let owes = self.camera.owes;
        let Some(film) = &mut self.film else {
            return;
        };
        if film.starts.is_some_and(|(_, until)| until <= now) {
            film.begun(&driver);
        }
        let is_over = |end: &mut End| owes == 0 || end.until <= now;
        if let Some(end) = film.ends.take_if(is_over) {
            match film.tap.stop() {
                Some(movie) => driver.filmed(end.number, movie, end.to),
                None => driver.hears(Heard::Filmed(
                    end.number,
                    Err("The recording was not begun.".to_owned()),
                )),
            }
            self.film = None;
        }
    }
}
