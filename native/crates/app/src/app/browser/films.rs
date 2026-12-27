//! Recording a page that runs in this computer's web engine, for an agent (`preview_recording_start`):
//! what the engine shows of that page, and the agent's pointer over it. As in T3 Code it is the page
//! alone, never the window, the screen or a sound, and it lies among the pages' downloads until the
//! server has it.

use std::path::PathBuf;
use std::sync::Arc;

use rune::Color;
use talia_native_client::browser::driver::{Driver, Film, Heard};
use talia_native_client::browser_record::input::{Input, Options};
use talia_native_client::browser_record::{Most, Over, Tap};
use talia_native_client::time::Millis;

use crate::app::Main;
use crate::web_engine::tab::{Does, Frame, MOST_PIXELS};

type Key = (String, String);

/// A page that shows nothing is recorded all the same, from when it does (`CAPTURE_TIMEOUT`).
const FIRST: Millis = 3_000;
/// So long the last picture is waited for (`LAST_FRAME`).
const LAST: Millis = 1_000;

/// What recordings take from the app.
#[derive(Clone, Copy)]
pub(in crate::app) struct Lent {
    pub clock: fn() -> Millis,
    /// The pointer's, and its ground's.
    pub colors: (Color, Color),
}

/// A page being recorded.
pub(super) struct Filming {
    tap: Tap,
    path: PathBuf,
    /// The time between two pictures.
    every: Millis,
    due: Millis,
    /// How many pictures the engine still owes, and when it was asked last.
    owes: u32,
    asked: Millis,
    last: Option<Frame>,
    page: (f64, f64),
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
    /// Whether the engine is asked for a picture now.
    fn asks(&mut self, now: Millis) -> bool {
        // One that an engine does not answer is not waited for.
        if self.owes > 0 && now - self.asked < LAST || now < self.due {
            return false;
        }
        // The picture is copied here, where the app draws.
        if !self.tap.has_room() {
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

    fn takes(&mut self, frame: Frame, zoom: f64) {
        let page = (frame.points.0 / zoom, frame.points.1 / zoom);
        if std::mem::replace(&mut self.page, page) != page {
            self.tap.input(Input::Page(page.0, page.1));
        }
        // A page at rest costs nothing.
        if self.last.as_ref() != Some(&frame) {
            self.tap.seen_shared(&frame.rgba, frame.size);
            self.last = Some(frame);
        }
    }

    fn begun(&mut self, driver: &Driver) {
        if let Some((number, _)) = self.starts.take() {
            driver.hears(Heard::Filmed(number, Ok(())));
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
                    film.asked(now);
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
                let mut film = Filming {
                    tap,
                    path,
                    every: Millis::from(1000 / rate.clamp(1, 60)),
                    due: now,
                    owes: 0,
                    asked: now,
                    last: None,
                    page: (0.0, 0.0),
                    starts: Some((number, now + FIRST)),
                    ends: None,
                };
                film.asked(now);
                page.film = Some(film);
                if !std::mem::replace(&mut page.is_kept, true) {
                    page.does(Does::Kept(true));
                }
                page.does(Does::Frame(true));
            }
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
        let page = self.browser.here.pages.get(key);
        if let Some(film) = page.and_then(|page| page.film.as_ref()) {
            film.tap.input(Input::Agent { x, y, click });
        }
    }

    /// The page shows this now, or the same as before.
    pub(super) fn is_filmed(&mut self, key: &Key, frame: Option<Frame>) {
        let Some(page) = self.browser.here.pages.get_mut(key) else {
            return;
        };
        let zoom = page.zoom;
        let (Some(film), Some(driver)) = (&mut page.film, &page.driver) else {
            return;
        };
        film.owes = film.owes.saturating_sub(1);
        if let Some(frame) = frame {
            film.takes(frame, zoom);
            film.begun(driver);
        }
    }

    /// Asks for the next pictures, and ends what is to end. When to come again.
    pub(super) fn tend_films(&mut self, now: Millis) -> Option<Millis> {
        let mut due = None::<Millis>;
        for page in self.browser.here.pages.values_mut() {
            let Some(driver) = page.driver.clone() else {
                page.film = None;
                continue;
            };
            let Some(film) = &mut page.film else {
                continue;
            };
            let is_over = |end: &mut End| film.owes == 0 || end.until <= now;
            if let Some(end) = film.ends.take_if(is_over) {
                match film.tap.stop() {
                    Some(movie) => driver.filmed(end.number, movie, end.to),
                    None => driver.hears(Heard::Filmed(
                        end.number,
                        Err("The recording was not begun.".to_owned()),
                    )),
                }
                page.film = None;
                continue;
            }
            if film.starts.is_some_and(|(_, until)| until <= now) {
                film.begun(&driver);
            }
            let next = match film.ends.as_ref().map(|end| end.until) {
                Some(until) => until,
                None if film.asks(now) => {
                    film.asked(now);
                    let is_first = film.last.is_none();
                    let next = film.due;
                    page.does(Does::Frame(is_first));
                    next
                }
                None if film.owes > 0 => film.due.max(film.asked + LAST),
                None => film.due,
            };
            due = Some(due.map_or(next, |due| due.min(next)));
        }
        due
    }
}
