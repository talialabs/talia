//! Recording a browser page: the button of the address row, and what becomes of the movie.
//!
//! Each watched tab's painter hands its pictures to a [`Tap`]. A recording goes on while its page
//! is off the screen: the tab's socket is then kept open until a pane watches the tab again or the
//! recording ends.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use talia_native_client::browser::{Act, Controller as Moving, Input};
use talia_native_client::browser_record::input::{
    Controller, Input as Happened, Options, Pressed, shown_key,
};
use talia_native_client::browser_record::{Clock, Decode, Finishing, Over, Tap};
use talia_native_client::browser_settings::{KEY_PRESSES, MOUSE_PRESSES};
use talia_native_client::time::Millis;

use talia_native_client::browser::{self, Said, Seen};

use super::browser::films::Lent;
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
    /// Those of them that run in this computer's web engine: they have no socket.
    here: HashSet<Page>,
    /// Device screens being recorded, by their socket's number, with their thread.
    screens: HashMap<u64, (String, Tap)>,
    /// Movies being finished, with their thread.
    ending: Vec<(String, Finishing)>,
    /// Those said on this server, by the number of the message, while it stands.
    said: Vec<(u64, PathBuf)>,
    /// The page each watched socket is of, by its number.
    sockets: HashMap<u64, Page>,
    /// The colours a recording that begins draws with.
    colors: Option<(rune::Color, rune::Color)>,
    due: Option<Millis>,
    now: Millis,
}

impl State {
    pub(super) fn tap(&mut self, thread: &str, tab: &str) -> Tap {
        let page = (thread.to_owned(), tab.to_owned());
        self.taps.entry(page).or_default().clone()
    }

    /// A socket was opened for a tab.
    pub(super) fn watches(&mut self, number: u64, thread: &str, tab: &str) {
        let page = (thread.to_owned(), tab.to_owned());
        self.sockets.insert(number, page);
    }

    fn tap_of(&self, thread: &str, tab: &str) -> Option<&Tap> {
        self.taps.get(&(thread.to_owned(), tab.to_owned()))
    }

    /// A page of this computer's goes on under another name, and its recording with it.
    pub(super) fn moves(&mut self, old: &Page, new: &Page) {
        if self.here.remove(old) && self.running.remove(old) {
            if let Some(tap) = self.taps.remove(old) {
                self.taps.insert(new.clone(), tap);
            }
            self.running.insert(new.clone());
            self.here.insert(new.clone());
        }
    }

    /// Those of the screen this one takes the place of whose pages run on, as they do. A socket went
    /// with the old connection.
    pub(super) fn take_over(&mut self, mut old: Self) {
        for page in old.here {
            if let Some(tap) = old.taps.remove(&page) {
                self.taps.insert(page.clone(), tap);
                self.running.insert(page.clone());
                self.here.insert(page);
            }
        }
        self.ending.extend(old.ending);
        self.now = self.now.max(old.now);
        self.due = old.due.or(self.due);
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

fn mover(moving: Moving) -> Controller {
    match moving {
        Moving::You => Controller::Human,
        Moving::Agent => Controller::Agent,
        Moving::Another | Moving::Nobody => Controller::Nobody,
    }
}

/// The key's place, or its name where no place is known.
fn key_code(key: &str, code: &str) -> String {
    if code.is_empty() { key } else { code }.to_owned()
}

/// A key that went down on the page, with its modifiers as the DevTools protocol counts them.
fn key_down(key: &str, code: &str, modifiers: u8, held: bool) -> Happened {
    let mac = cfg!(target_os = "macos");
    let pressed = Pressed {
        key,
        alt: modifiers & 1 != 0,
        ctrl: modifiers & 2 != 0,
        meta: modifiers & 4 != 0,
        shift: modifiers & 8 != 0,
    };
    Happened::KeyDown {
        code: key_code(key, code),
        label: shown_key(pressed, code, mac),
        // macOS says nothing about the release of a key that was pressed with ⌘.
        held: held && !(mac && pressed.meta),
    }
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

/// A movie of a server that is no longer shown.
pub(crate) enum Movie {
    Ending(Finishing),
    There(PathBuf),
}

impl App {
    /// Ends every recording of the shown server, before the program goes, and waits a little for the
    /// files. What was saved is said by [`App::say_recordings`].
    pub(crate) fn end_recordings(&mut self) {
        if let Some(main) = self.main_mut() {
            let ended = main.end_all_recordings();
            self.recorded.extend(ended);
        }
    }

    /// The same before the server's screen goes.
    pub(crate) fn leave_recordings(&mut self) {
        if let Some(main) = self.main_mut() {
            let left = main.leave_all_recordings();
            self.recorded.extend(left);
        }
    }

    /// When one of them that is not written yet is asked after again.
    pub(crate) fn left_recordings_due(&self) -> Option<Millis> {
        (!self.recorded.is_empty() && !self.is_window_closed()).then(|| self.now + TICK)
    }

    /// Says where those movies are, on whatever server is shown now, once they are written.
    pub(crate) fn say_recordings(&mut self) -> bool {
        if self.recorded.is_empty() || self.main().is_none() || self.is_window_closed() {
            return false;
        }
        let (done, ending): (Vec<_>, Vec<_>) = std::mem::take(&mut self.recorded)
            .into_iter()
            .partition(|movie| match movie {
                Movie::Ending(finishing) => finishing.done(),
                Movie::There(_) => true,
            });
        self.recorded = ending;
        let Some(main) = self.main_mut().filter(|_| !done.is_empty()) else {
            return false;
        };
        for movie in done {
            let written = match movie {
                Movie::Ending(finishing) => finishing.take().map(|(path, _)| path),
                Movie::There(path) => Ok(path),
            };
            match written {
                Ok(path) => main.say_recorded(None, path),
                Err(why) => {
                    main.notify(Notice::error("Unable to stop recording").text(why));
                }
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

    /// Gives the pages that run here what an agent's recording of one takes from the app.
    pub(super) fn lends_films(&mut self) {
        let clock = self.clock;
        let look = self.look(self.dark.unwrap_or(false));
        let colors = (look.working, look.panel);
        if let Some(main) = self.main_mut() {
            main.browser.here.films = Some(Lent { clock, colors });
        }
    }

    /// Starts recording a tab of the open thread into the downloads folder, or ends it.
    pub fn toggle_page_recording(&mut self, tab: &str) {
        let (clock, folder) = (self.clock, self.downloads.clone());
        // One that follows the system is painted in the light theme's colours.
        let look = self.look(self.dark.unwrap_or(false));
        let colors = (look.working, look.panel);
        let Some(main) = self.main_mut() else {
            return;
        };
        main.browser.records.colors = Some(colors);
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

    /// Pictures in a second.
    pub(super) fn page_recording_rate(&self) -> u32 {
        let chosen = self.device().value("browserRecordingFrameRate");
        if chosen == 60 { 60 } else { 30 }
    }

    fn start_page_recording(&mut self, thread: &str, tab: &str, folder: &Path, clock: Clock) {
        let now = clock();
        let frame_rate = self.page_recording_rate();
        let options = Options {
            keys: self.device().value(KEY_PRESSES) == true,
            mouse: self.device().value(MOUSE_PRESSES) == true,
            stays: false,
        };
        let over = self.browser.records.colors.map(|(primary, ground)| Over {
            options,
            stamp: crate::browser_record_paint::stamp(primary, ground),
        });
        let tap = self.browser.records.tap(thread, tab);
        match tap.start_over(
            &file_in(folder, "browser", now),
            decode(),
            frame_rate,
            clock,
            over,
            None,
        ) {
            Ok(()) => {
                let page = (thread.to_owned(), tab.to_owned());
                let is_here = self.records_here(&page, tap.clone(), now);
                // What the page is like already, for the marks of this movie.
                let live = self.page.live.as_ref().filter(|_| !is_here);
                if let Some(live) = live.filter(|live| live.thread == thread && live.tab == tab) {
                    if let Some((width, height)) = live.page {
                        tap.input(Happened::Page(width, height));
                    }
                    if let Some(control) = &live.control {
                        tap.input(Happened::Control(mover(control.controller)));
                    }
                }
                let records = &mut self.browser.records;
                if is_here {
                    records.here.insert(page.clone());
                }
                records.running.insert(page);
                records.now = now;
                records.due = Some(now + TICK);
            }
            Err(error) => {
                let notice = Notice::error("Unable to start recording").text(error.to_string());
                self.notify(notice.in_thread(thread));
            }
        }
    }

    /// What was sent to the watched page, for its recording.
    pub(super) fn record_sent(&self, input: &Input) {
        let Some((_, thread, tab)) = self.browser_watched() else {
            return;
        };
        let Some(tap) = self.browser.records.tap_of(thread, tab) else {
            return;
        };
        match input {
            Input::Mouse(mouse) => {
                let (x, y) = mouse.at;
                tap.input(match mouse.act {
                    Act::Move => Happened::Move(x, y),
                    Act::Down => Happened::Down(x, y),
                    // The ring stays while another button is held.
                    Act::Up if mouse.held == 0 => Happened::Up(x, y),
                    Act::Up => Happened::Move(x, y),
                });
            }
            Input::Key {
                down: true,
                key,
                code,
                modifiers,
                ..
            } => tap.input(key_down(key, code, *modifiers, true)),
            Input::Key {
                down: false,
                key,
                code,
                ..
            } => tap.input(Happened::KeyUp {
                code: key_code(key, code),
            }),
            _ => {}
        }
    }

    /// ⌘V or Ctrl+V: the page gets the words, not the key, and the movie the key alone.
    pub(super) fn record_paste(&self, modifiers: u8) {
        let Some((_, thread, tab)) = self.browser_watched() else {
            return;
        };
        if self.browser_holds()
            && let Some(tap) = self.browser.records.tap_of(thread, tab)
        {
            tap.input(key_down("v", "KeyV", modifiers, false));
        }
    }

    /// The pointer left the page, or the page is no longer in front of this person.
    pub(crate) fn record_left(&self) {
        if let Some((_, thread, tab)) = self.browser_watched()
            && let Some(tap) = self.browser.records.tap_of(thread, tab)
        {
            tap.input(Happened::Left);
        }
    }

    /// What a page's socket says that a movie shows: the page's size, who moves it and where the
    /// agent's pointer goes. Also of a socket that stays open only for its recording.
    pub(crate) fn record_seen(&mut self, number: u64, seen: &Seen) {
        let records = &self.browser.records;
        let Some((thread, tab)) = records.sockets.get(&number) else {
            return;
        };
        let Some(tap) = records.tap_of(thread, tab) else {
            return;
        };
        let value = match seen {
            Seen::Said(value) => value,
            Seen::Lost | Seen::Over { .. } => {
                tap.input(Happened::Left);
                return;
            }
            Seen::Open | Seen::Size(..) => return,
        };
        match browser::said(value) {
            Some(Said::Viewport(width, height)) => tap.input(Happened::Page(width, height)),
            Some(Said::Control(control)) => {
                tap.input(Happened::Control(mover(control.controller)));
            }
            Some(Said::Pointer { x, y, click, .. }) => {
                tap.input(Happened::Agent { x, y, click });
            }
            _ => {}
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

    fn end_all_recordings(&mut self) -> Vec<Movie> {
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
        for _ in 0..LAST_WAIT {
            if ending.iter().all(|(_, finishing)| finishing.done()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        ending
            .into_iter()
            .map(|(_, finishing)| Movie::Ending(finishing))
            .collect()
    }

    /// What is said here of a movie is not seen once this server is not: it goes along.
    pub(super) fn leave_all_recordings(&mut self) -> Vec<Movie> {
        let mut movies = self.end_all_recordings();
        for (id, path) in std::mem::take(&mut self.browser.records.said) {
            if self.has_notice(id) {
                self.dismiss_notice(id);
                movies.push(Movie::There(path));
            }
        }
        movies
    }

    pub fn stop_page_recording(&mut self, thread: &str, tab: &str) {
        let page = (thread.to_owned(), tab.to_owned());
        let records = &mut self.browser.records;
        records.running.remove(&page);
        records.here.remove(&page);
        if let Some(done) = records.taps.get(&page).and_then(Tap::stop) {
            records.ending.push((page.0.clone(), done));
            records.due = Some(records.now);
        }
        if let Some(number) = records.kept.remove(&page) {
            self.act(Action::Unwatch { number });
        }
        self.recorded_here(&page);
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
            // A page that runs here can be without a tab for a while, until the server names it anew.
            let is_gone = if self.browser.records.here.contains(&page) {
                !self.is_page_here(&page)
            } else {
                tabs.is_some_and(|tabs| tabs.listed && tabs.get(&page.1).is_none())
            };
            if is_gone {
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
        self.settle_recordings();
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
        let there = path.clone();
        // The next recording can be started while it says so.
        let mut notice = Notice::success("Recording saved")
            .text(shown)
            .no_copy()
            .below_tools();
        if let Some(thread) = thread {
            let of = thread.to_owned();
            notice = notice
                .other("Copy path", move |main| {
                    main.browser.copied = Some(copied);
                })
                .action("Add to chat", move |main| main.attach_path(&of, &path))
                .action_goes()
                .in_thread(thread);
        } else {
            notice = notice.action("Copy path", move |main| {
                main.browser.copied = Some(copied);
            });
        }
        let id = self.notify(notice);
        let mut said = std::mem::take(&mut self.browser.records.said);
        said.retain(|(id, _)| self.has_notice(*id));
        said.push((id, there));
        self.browser.records.said = said;
    }
}
