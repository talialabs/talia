//! Recording a browser page: the button of the address row, and what becomes of the movie.
//!
//! Each watched tab's painter hands its pictures to a [`Tap`]. A recording goes on while its page
//! is off the screen: the tab's socket is then kept open until a pane watches the tab again or the
//! recording ends.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use talia_native_client::browser_record::{Clock, Decode, Finishing, Tap};
use talia_native_client::time::Millis;

use super::devices::Live as Screened;
use super::notices::Notice;
use super::{Action, App, Main};

/// How often the time beside the button moves on, and a file being finished is asked after.
const TICK: Millis = 500;
/// How often, ten milliseconds apart, a movie is asked after before the screen or the program
/// goes: two seconds in all.
const LAST_WAIT: u32 = 200;
/// The largest side of a picture that is recorded.
const LARGEST: u32 = 4096;

type Page = (String, String);

#[derive(Default)]
pub struct State {
    taps: HashMap<Page, Tap>,
    /// Sockets that stay open only for their recording.
    kept: HashMap<Page, u64>,
    running: HashSet<Page>,
    /// Device screens being recorded, by their socket's number, with their thread.
    screens: HashMap<u64, (String, Tap)>,
    /// Movies being finished, with their thread.
    ending: Vec<(String, Finishing)>,
    due: Option<Millis>,
    now: Millis,
}

impl State {
    pub(super) fn tap(&mut self, thread: &str, tab: &str) -> Tap {
        let page = (thread.to_owned(), tab.to_owned());
        self.taps.entry(page).or_default().clone()
    }

    /// The pane that watched the socket goes on to something else. `false` when nothing wants it.
    pub(super) fn keeps(&mut self, thread: &str, tab: &str, number: u64) -> bool {
        let page = (thread.to_owned(), tab.to_owned());
        let wanted = self.running.contains(&page) && !self.kept.contains_key(&page);
        if wanted {
            self.kept.insert(page, number);
        }
        wanted
    }
}

fn decode() -> Decode {
    Arc::new(|file| {
        let decoded = super::conversation::decode(file, LARGEST, LARGEST)?;
        Some((decoded.rgba, decoded.size))
    })
}

fn base36(mut number: u64) -> String {
    let mut digits = Vec::new();
    loop {
        digits.push(char::from_digit((number % 36) as u32, 36).unwrap_or('0'));
        number /= 36;
        if number == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

/// A name no file in `folder` has.
fn file_in(folder: &Path, of: &str, now: Millis) -> PathBuf {
    let stem = format!("{of}-recording-{}", base36(now.unsigned_abs()));
    let mut path = folder.join(format!("{stem}.mp4"));
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = folder.join(format!("{stem}-{n}.mp4"));
    }
    path
}

/// A movie that was ended because its server's screen went.
pub struct Ended {
    path: PathBuf,
    failed: Option<String>,
}

impl App {
    /// Ends every recording of the shown server, before its screen or the program goes, and waits
    /// a little for the files. What was saved is said by [`App::say_recordings`].
    pub(crate) fn end_recordings(&mut self) {
        if let Some(main) = self.main_mut() {
            let ended = main.end_all_recordings();
            self.recorded.extend(ended);
        }
    }

    /// Says where those movies are, on whatever server is shown now.
    pub(crate) fn say_recordings(&mut self) -> bool {
        if self.recorded.is_empty() || self.main().is_none() {
            return false;
        }
        let ended = std::mem::take(&mut self.recorded);
        let Some(main) = self.main_mut() else {
            return false;
        };
        for Ended { path, failed } in ended {
            match failed {
                Some(why) => {
                    main.notify(Notice::error("Unable to stop recording").text(why));
                }
                None => main.say_recorded(None, path),
            }
        }
        true
    }

    /// Starts recording the device screen of the open thread's tab, or ends it.
    pub fn toggle_device_recording(&mut self) {
        let (clock, folder) = (self.clock, self.downloads.clone());
        let Some(main) = self.main_mut() else {
            return;
        };
        if main.device_recording_time().is_some() {
            main.stop_device_recording();
        } else if let Some(folder) = folder {
            main.start_device_recording(&folder, Arc::new(clock));
        }
    }

    /// Starts recording a tab of the open thread into the downloads folder, or ends it.
    pub fn toggle_page_recording(&mut self, tab: &str) {
        let (clock, folder) = (self.clock, self.downloads.clone());
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(thread) = main.thread_id().map(str::to_owned) else {
            return;
        };
        if main.page_recorded_since(&thread, tab).is_some() {
            main.stop_page_recording(&thread, tab);
        } else if let Some(folder) = folder {
            main.start_page_recording(&thread, tab, &folder, Arc::new(clock));
        }
    }
}

impl Main {
    /// When the recording of a tab began, while one runs.
    #[must_use]
    pub fn page_recorded_since(&self, thread: &str, tab: &str) -> Option<Millis> {
        let page = (thread.to_owned(), tab.to_owned());
        let records = &self.browser.records;
        records.taps.get(&page).and_then(Tap::since)
    }

    /// The minutes and seconds a tab of the open thread has been recorded.
    #[must_use]
    pub fn page_recording_time(&self, tab: &str) -> Option<String> {
        let since = self.page_recorded_since(self.thread_id()?, tab)?;
        Some(self.run_since(since))
    }

    fn start_page_recording(&mut self, thread: &str, tab: &str, folder: &Path, clock: Clock) {
        let now = clock();
        let chosen = self.device().value("browserRecordingFrameRate");
        let frame_rate = if chosen == 60 { 60 } else { 30 };
        let tap = self.browser.records.tap(thread, tab);
        match tap.start(
            &file_in(folder, "browser", now),
            decode(),
            frame_rate,
            clock,
        ) {
            Ok(()) => {
                let records = &mut self.browser.records;
                records.running.insert((thread.to_owned(), tab.to_owned()));
                records.now = now;
                records.due = Some(now + TICK);
            }
            Err(error) => {
                let notice = Notice::error("Unable to start recording").text(error.to_string());
                self.notify(notice.in_thread(thread));
            }
        }
    }

    pub(crate) fn stop_float_recording(&mut self) {
        let tab = self.floating_tab().map(str::to_owned);
        if let (Some(thread), Some(tab)) = (self.thread_id().map(str::to_owned), tab) {
            self.stop_page_recording(&thread, &tab);
        }
    }

    /// The minutes and seconds the device screen in this pane has been recorded.
    #[must_use]
    pub fn device_recording_time(&self) -> Option<String> {
        let live = self.device.live.as_ref()?;
        let (_, tap) = self.browser.records.screens.get(&live.number())?;
        Some(self.run_since(tap.since()?))
    }

    fn start_device_recording(&mut self, folder: &Path, clock: Clock) {
        let now = clock();
        let Some(live) = &self.device.live else {
            return;
        };
        let (number, thread, tap) = (live.number(), live.thread.clone(), live.tap.clone());
        if let Some((width, height, rgba)) = live.picture.to_rgba() {
            tap.keep(rgba, (width, height));
        }
        match tap.start(&file_in(folder, "device", now), decode(), 30, clock) {
            Ok(()) => {
                let records = &mut self.browser.records;
                records.screens.insert(number, (thread, tap));
                records.now = now;
                records.due = Some(now + TICK);
            }
            Err(error) => {
                let notice = Notice::error("Unable to start recording").text(error.to_string());
                self.notify(notice.in_thread(thread));
            }
        }
    }

    fn stop_device_recording(&mut self) {
        if let Some(number) = self.device.live.as_ref().map(Screened::number) {
            self.end_screen(number);
        }
    }

    fn end_screen(&mut self, number: u64) {
        let records = &mut self.browser.records;
        if let Some((thread, tap)) = records.screens.remove(&number)
            && let Some(done) = tap.stop()
        {
            records.ending.push((thread, done));
            records.due = Some(records.now);
        }
    }

    /// A screen that no pane watches any more has no more pictures: its movie is saved.
    fn stop_unwatched_screens(&mut self) {
        if self.browser.records.screens.is_empty() {
            return;
        }
        let watched = self.of_all_panes(|main| main.device.live.as_ref().map(Screened::number));
        let gone: Vec<u64> = (self.browser.records.screens.keys().copied())
            .filter(|number| !watched.contains(&Some(*number)))
            .collect();
        for number in gone {
            self.end_screen(number);
        }
    }

    fn run_since(&self, since: Millis) -> String {
        let seconds = (self.browser.records.now - since).max(0) / 1_000;
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }

    pub(super) fn end_all_recordings(&mut self) -> Vec<Ended> {
        let pages: Vec<Page> = self.browser.records.running.iter().cloned().collect();
        for (thread, tab) in pages {
            self.stop_page_recording(&thread, &tab);
        }
        let screens: Vec<u64> = self.browser.records.screens.keys().copied().collect();
        for number in screens {
            self.end_screen(number);
        }
        let ending = std::mem::take(&mut self.browser.records.ending);
        self.browser.records.due = None;
        let mut tries = LAST_WAIT;
        (ending.into_iter())
            .map(|(_, finishing)| {
                while !finishing.done() && tries > 0 {
                    tries -= 1;
                    std::thread::sleep(Duration::from_millis(10));
                }
                let path = finishing.path.clone();
                let failed = if finishing.done() {
                    finishing.take().err()
                } else {
                    Some(format!("{} was not finished.", path.display()))
                };
                Ended { path, failed }
            })
            .collect()
    }

    pub fn stop_page_recording(&mut self, thread: &str, tab: &str) {
        let page = (thread.to_owned(), tab.to_owned());
        let records = &mut self.browser.records;
        records.running.remove(&page);
        if let Some(done) = records.taps.get(&page).and_then(Tap::stop) {
            records.ending.push((page.0.clone(), done));
            records.due = Some(records.now);
        }
        if let Some(number) = records.kept.remove(&page) {
            self.act(Action::Unwatch { number });
        }
    }

    /// After the panes have their sockets: a kept one goes when a pane watches its tab again, and
    /// a tab that is gone ends its recording.
    pub(super) fn settle_recordings(&mut self) {
        if self.browser.records.running.is_empty() {
            return;
        }
        let watched = self.of_all_panes(|main| {
            let live = main.page.live.as_ref();
            live.map(|live| (live.thread.clone(), live.tab.clone()))
        });
        let running: Vec<Page> = self.browser.records.running.iter().cloned().collect();
        for page in running {
            let tabs = self.browser.threads.get(&page.0);
            if tabs.is_some_and(|tabs| tabs.listed && tabs.get(&page.1).is_none()) {
                self.stop_page_recording(&page.0, &page.1);
            } else if watched.iter().flatten().any(|one| *one == page)
                && let Some(number) = self.browser.records.kept.remove(&page)
            {
                self.act(Action::Unwatch { number });
            }
        }
    }

    pub(crate) fn recordings_due(&self) -> Option<Millis> {
        self.browser.records.due
    }

    /// Moves the shown time on and says where a finished movie is. `true` when something changed.
    pub(crate) fn tick_recordings(&mut self, now: Millis) -> bool {
        let records = &mut self.browser.records;
        if records.due.is_none_or(|due| due > now) {
            return false;
        }
        records.now = now;
        let (done, ending): (Vec<_>, Vec<_>) = std::mem::take(&mut records.ending)
            .into_iter()
            .partition(|(_, finishing)| finishing.done());
        records.ending = ending;
        self.stop_unwatched_screens();
        let records = &mut self.browser.records;
        let busy = !records.running.is_empty()
            || !records.screens.is_empty()
            || !records.ending.is_empty();
        records.due = busy.then_some(now + TICK);
        for (thread, finishing) in done {
            match finishing.take() {
                Ok((path, _)) => self.say_recorded(Some(&thread), path),
                Err(why) => {
                    let notice = Notice::error("Unable to stop recording").text(why);
                    self.notify(notice.in_thread(thread));
                }
            }
        }
        true
    }

    /// `thread`: whose message the movie can go into.
    fn say_recorded(&mut self, thread: Option<&str>, path: PathBuf) {
        let shown = path.display().to_string();
        let copied = shown.clone();
        let mut notice = Notice::success("Recording saved")
            .text(shown)
            .no_copy()
            .stays();
        if let Some(thread) = thread {
            let of = thread.to_owned();
            notice = notice
                .other("Copy path", move |main| {
                    main.browser.copied = Some(copied);
                })
                .action("Add to chat", move |main| main.attach_path(&of, &path))
                .in_thread(thread);
        } else {
            notice = notice.action("Copy path", move |main| {
                main.browser.copied = Some(copied);
            });
        }
        self.notify(notice);
    }
}
