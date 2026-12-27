//! A recording of the page for an agent. The app draws the page, so it makes the movie
//! (`browser_record.rs`) of what the engine shows of this page alone, without sound, and puts it where
//! the server says. These are words of ours, since Chromium records nothing itself: the server has a
//! page of its own encode what it sends of another (`talia-preview`, `recording.rs`).

use std::fs::{self, File};
use std::io;
use std::path::PathBuf;

use serde_json::Value;

use super::files::copy;
use super::{Answer, Driver, Heard, Order, refused, text};
use crate::browser_record::Finishing;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Film {
    /// So many pictures a second, and a file of so many bytes at most. One that runs is thrown away.
    Start { rate: u32, most: u64 },
    /// The movie goes into a new file there.
    Stop { to: PathBuf },
    /// It is thrown away, if there is one.
    Drop,
}

impl Driver {
    pub(super) async fn films(&self, given: &Value) -> Answer {
        let number = |name: &str| given[name].as_u64().ok_or("The recording has no limits");
        let rate = u32::try_from(number("frameRate")?).unwrap_or(u32::MAX);
        let most = number("maxBytes")?;
        self.lock().files.films = true;
        self.engine(false, |number| {
            Order::Film(number, Film::Start { rate, most })
        })
        .await
    }

    pub(super) async fn ends_film(&self, given: &Value) -> Answer {
        let to = PathBuf::from(text(given, "path"));
        if !to.is_absolute() {
            return refused("The recording has no place to go to");
        }
        self.lock().files.films = false;
        self.engine(false, |number| Order::Film(number, Film::Stop { to }))
            .await
    }

    /// The server gave its beginning up.
    pub(super) fn drops_film(&self) {
        self.lock().files.films = false;
        self.order(Order::Film(0, Film::Drop));
    }

    /// The movie is being ended: once it is whole it goes where the order `number` says.
    pub fn filmed(&self, number: u64, movie: Finishing, to: PathBuf) {
        let driver = self.clone();
        // It is encoded to its end, and here is the thread that draws.
        std::thread::spawn(move || {
            let moved = movie.take().and_then(|(from, _)| {
                let is_wanted = || driver.lock().engine.contains_key(&number);
                let copied = File::open(&from).and_then(|mut file| copy(&mut file, &to, is_wanted));
                let _ = fs::remove_file(&from);
                copied.map_err(|error: io::Error| error.to_string())
            });
            driver.hears(Heard::Filmed(number, moved));
        });
    }
}
