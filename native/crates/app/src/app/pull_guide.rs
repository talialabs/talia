//! The review guide of a pull request: reading it, asking for one, waiting for it and where the
//! reader is in it.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use serde_json::Value;
use talia_native_client::commits::refusal_words;
use talia_native_client::pull_guide::{self, Answer, Settled, Watch};
use talia_native_client::time::Millis;
use talia_native_client::workflows::Pull;
use talia_native_client::{Call, pull_review};

use super::Main;
use super::commits::pulls::Shown;
use super::notices::Notice;
use super::pull_code::Tab;

/// A run is asked after this often (`RUN_POLL_MS`).
const AGAIN: Millis = 5_000;
/// What was pressed is answered within this.
const WITHIN: Duration = Duration::from_secs(60);
const HINT: &str = "Check the review guide model in Settings → Source control & issues.";

#[derive(Default)]
pub struct State {
    /// By page.
    pages: HashMap<String, Page>,
    watches: HashMap<String, Waited>,
    /// By page and the guide's head.
    progress: HashMap<(String, String), Progress>,
    /// The excerpts as diffs, and what is written under them.
    pub(super) lines: super::pull_guide_lines::State,
    /// The number of the last read or press.
    number: u64,
}

#[derive(Default)]
pub struct Page {
    pub answer: Option<Answer>,
    /// The last read failed.
    pub error: Option<String>,
    /// The last read got no connection to the server: [`Main::lost_on`].
    lost: Option<u64>,
    /// The read under way.
    reading: Option<u64>,
    /// The press under way.
    starting: Option<u64>,
    /// "Technical details" of a failed run are unfolded.
    pub why_open: bool,
    /// The list of stops is open, where the tab is too narrow to keep it beside.
    pub rail_open: bool,
}

impl Page {
    #[must_use]
    pub fn reading(&self) -> bool {
        self.reading.is_some()
    }

    /// An agent is writing one: just asked, or so said by the last read that succeeded.
    #[must_use]
    pub fn running(&self) -> bool {
        self.starting.is_some()
            || (self.error.is_none() && self.answer.as_ref().is_some_and(Answer::running))
    }
}

struct Waited {
    watch: Watch,
    payload: Value,
    title: String,
    /// When it is asked after next.
    due: Millis,
}

/// Where the reader is in a guide.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub position: usize,
    pub seen: BTreeSet<usize>,
}

impl State {
    /// What is under way was asked of the server before: it is asked again.
    pub(super) fn take_over(&mut self, old: Self) {
        self.pages = old.pages;
        self.watches = old.watches;
        self.progress = old.progress;
        self.lines = old.lines;
        self.number = old.number;
        for page in self.pages.values_mut() {
            page.reading = None;
            page.starting = None;
        }
    }
}

impl Main {
    /// Whether this server has review guides switched on.
    #[must_use]
    pub fn pull_guides(&self) -> bool {
        self.settings.config().value()["settings"]["reviewGuidesEnabled"] == true
    }

    #[must_use]
    pub fn pull_guide(&self) -> Option<&Page> {
        self.pull_guide.pages.get(&self.shown_pull()?.key)
    }

    /// Where the reader is in the guide of the shown page.
    #[must_use]
    pub fn pull_guide_progress(&self) -> Progress {
        let at = self.guide_at();
        at.and_then(|at| self.pull_guide.progress.get(&at).cloned())
            .unwrap_or_default()
    }

    fn guide_at(&self) -> Option<(String, String)> {
        let shown = self.shown_pull()?;
        let answer = self.pull_guide.pages.get(&shown.key)?.answer.as_ref()?;
        Some((shown.key, answer.guide.as_ref()?.head_sha.clone()))
    }

    /// Reads it where the Guide tab is chosen: as it is chosen, and with the page's refresh.
    pub fn load_pull_guide(&mut self) {
        if self.pull_tab() != Tab::Guide {
            return;
        }
        let Some(shown) = self.shown_pull() else {
            return;
        };
        // Excerpts are of the whole change, not of one commit chosen on the Code tab.
        if self.pull_code().is_some_and(|code| code.commit().is_some()) {
            self.choose_pull_commit(None);
        }
        self.read_guide(shown.key, shown.payload);
    }

    /// Reads it once more where it was lost with the connection and is in front.
    pub(super) fn guide_reconnected(&mut self) {
        let shown = self.shown_pull();
        let page = shown.and_then(|shown| self.pull_guide.pages.get(&shown.key));
        if page.is_some_and(|page| self.reached_since(page.lost)) {
            self.load_pull_guide();
        }
    }

    /// The diff comes in pages: the next ones are read until the files of the stop are there.
    pub(crate) fn want_guide_files(&mut self) {
        if self.pull_tab() != Tab::Guide {
            return;
        }
        self.draw_guide_lines();
        let at = self.pull_guide_progress().position;
        let Some(stop) = (self.pull_guide())
            .and_then(|page| page.answer.as_ref()?.guide.as_ref()?.stops.get(at))
        else {
            return;
        };
        let Some(code) = self.pull_code() else {
            return;
        };
        let paths = pull_guide::paths(stop);
        let missing = { paths.iter() }.any(|path| code.files().iter().all(|one| one.path != *path));
        if missing && code.next_cursor().is_some() && !code.asking() && code.error().is_none() {
            self.load_more_pull_diff();
        }
    }

    fn read_guide(&mut self, key: String, payload: Value) {
        self.pull_guide.number += 1;
        let number = self.pull_guide.number;
        let page = self.pull_guide.pages.entry(key.clone()).or_default();
        if page.reading.is_some() {
            return;
        }
        page.reading = Some(number);
        page.lost = None;
        self.call(
            Call::read(pull_guide::READ, payload),
            move |main, answer| {
                let lost = answer.as_ref().err().and_then(|one| main.lost_on(one));
                let Some(page) = main.pull_guide.pages.get_mut(&key) else {
                    return;
                };
                if page.reading != Some(number) {
                    return;
                }
                page.reading = None;
                page.lost = lost;
                let read = answer
                    .map_err(|refusal| refusal_words(&refusal))
                    .and_then(|value| {
                        serde_json::from_value::<Answer>(value).map_err(|error| error.to_string())
                    });
                match read {
                    Ok(answer) => {
                        main.heard_guide(&key, answer);
                        main.follow_pull_code();
                    }
                    // What was read before stays.
                    Err(words) => page.error = Some(words),
                }
            },
        );
    }

    fn heard_guide(&mut self, key: &str, answer: Answer) {
        let now = self.time_noted();
        let shown = self.shown_pull().filter(|shown| shown.key == key);
        // A run that was begun elsewhere is waited for too.
        if answer.running() && !self.pull_guide.watches.contains_key(key) {
            let written = answer.guide.as_ref().map(|one| one.generated_at.clone());
            if let Some(shown) = &shown {
                self.watch_guide(shown, written, None);
            }
        }
        let looking = shown.is_some() && self.pull_tab() == Tab::Guide;
        let settled = { self.pull_guide.watches.get_mut(key) }.map(|waited| {
            let heard = waited.watch.heard(&answer, now);
            (heard, waited.title.clone(), waited.payload.clone())
        });
        let page = self.pull_guide.pages.entry(key.to_owned()).or_default();
        page.answer = Some(answer);
        page.error = None;
        self.draw_guide_lines();
        match settled {
            None | Some((Settled::Waiting, ..)) => {}
            Some((Settled::Gone, ..)) => {
                self.pull_guide.watches.remove(key);
            }
            Some((settled, title, payload)) => {
                self.pull_guide.watches.remove(key);
                // On screen it says itself.
                if looking {
                    return;
                }
                let notice = match settled {
                    Settled::Ready => Notice::success("Review guide ready").text(title),
                    Settled::Failed(why) => {
                        Notice::error("Review guide failed").text(format!("{title}: {why}"))
                    }
                    Settled::Waiting | Settled::Gone => return,
                };
                self.notify(
                    notice
                        .action("Open guide", move |main| {
                            main.open_pull_guide(&payload);
                        })
                        .action_goes(),
                );
            }
        }
    }

    /// The page of all pull requests, with the guide of the one a run was for.
    fn open_pull_guide(&mut self, payload: &Value) {
        let words = |name: &str| payload[name].as_str().map(str::to_owned);
        let (Some(project), Some(repository), Some(number)) = (
            words("projectId"),
            words("repository"),
            payload["number"].as_u64(),
        ) else {
            return;
        };
        self.show_pull_page(Pull {
            project,
            host: words("host"),
            repository,
            number,
        });
        self.choose_pull_tab(Tab::Guide);
    }

    fn watch_guide(&mut self, shown: &Shown, written: Option<String>, failed: Option<String>) {
        let now = self.time_noted();
        let title = { self.pull_page() }
            .and_then(|page| page.detail.as_ref())
            .map_or_else(
                || format!("#{}", shown.number),
                |detail| detail.title.clone(),
            );
        let watch = Watch {
            previous_written: written,
            previous_failed: failed,
            since: now,
            saw_running: false,
        };
        let waited = Waited {
            watch,
            payload: shown.payload.clone(),
            title,
            due: now + AGAIN,
        };
        self.pull_guide.watches.insert(shown.key.clone(), waited);
    }

    /// "Write guide", "Rewrite" or "Try again" on the page it was drawn for.
    pub fn write_pull_guide(&mut self, page: &str) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        if !self.pull_may_operate() || self.pull_guide.pages.get(page).is_some_and(Page::running) {
            return;
        }
        let before = self
            .pull_guide
            .pages
            .get(page)
            .and_then(|one| one.answer.as_ref());
        let written = before
            .and_then(|answer| answer.guide.as_ref())
            .map(|guide| guide.generated_at.clone());
        let failed = before
            .and_then(|answer| answer.run.as_ref())
            .and_then(|run| run.failed_at.clone());
        self.watch_guide(&shown, written, failed);
        self.pull_guide.number += 1;
        let number = self.pull_guide.number;
        let held = self.pull_guide.pages.entry(shown.key.clone()).or_default();
        held.starting = Some(number);
        // A read under way may be from before the run.
        held.reading = None;
        let call = Call::change(pull_guide::WRITE, shown.payload.clone()).within(WITHIN);
        self.call(call, move |main, answer| {
            let key = shown.key;
            let Some(held) = main.pull_guide.pages.get_mut(&key) else {
                return;
            };
            if held.starting != Some(number) {
                return;
            }
            held.starting = None;
            let refusal = match answer.map(serde_json::from_value::<Answer>) {
                Ok(Ok(answer)) => return main.heard_guide(&key, answer),
                // Taken, and answered with what cannot be read: ask.
                Ok(Err(_)) => return main.read_guide(key, shown.payload),
                Err(refusal) => refusal,
            };
            if !refusal.never_sent() && pull_review::unsure(&refusal) {
                main.notify(
                    Notice::error("No answer came; it may have been done")
                        .text(format!("#{}: look before asking again.", shown.number)),
                );
                return main.read_guide(key, shown.payload);
            }
            main.pull_guide.watches.remove(&key);
            let words = refusal_words(&refusal);
            let why = if refusal.never_sent() {
                format!("{words} Nothing was sent.")
            } else {
                pull_review::readable_failure(&words, HINT)
            };
            main.notify(
                Notice::error("Could not start a review guide")
                    .text(format!("#{}: {why}", shown.number)),
            );
        });
    }

    /// "Technical details", of the page it was drawn for.
    pub fn toggle_pull_guide_why(&mut self, page: &str) {
        if let Some(held) = self.pull_guide.pages.get_mut(page) {
            held.why_open = !held.why_open;
        }
    }

    /// "Stop 1 of 3" in a narrow tab: the list of stops, of the page it was drawn for.
    pub fn toggle_pull_guide_rail(&mut self, page: &str) {
        if let Some(held) = self.pull_guide.pages.get_mut(page) {
            held.rail_open = !held.rail_open;
        }
    }

    /// The guide's line in the menu of the page's header: its words and whether it is off.
    /// `None` where there is no line (`canWriteGuide`).
    #[must_use]
    pub fn pull_guide_menu(&self) -> Option<(&'static str, bool)> {
        if !self.pull_guides() || !self.pull_may_operate() {
            return None;
        }
        let page = self.pull_guide();
        let written = page
            .and_then(|page| page.answer.as_ref())
            .is_some_and(|answer| answer.guide.is_some());
        Some(match (page.is_some_and(Page::running), written) {
            (true, _) => ("Writing guide...", true),
            (false, false) => ("Write guide", false),
            (false, true) => ("Rewrite guide", false),
        })
    }

    /// The menu was opened: what its line says is read, whichever tab is shown.
    pub fn load_pull_guide_menu(&mut self) {
        if self.pull_guide_menu().is_none() {
            return;
        }
        if let Some(shown) = self.shown_pull() {
            self.read_guide(shown.key, shown.payload);
        }
    }

    /// The line was chosen, on the page the menu was drawn for. The first guide of a page is
    /// waited for on its tab (`writeGuide`).
    pub fn choose_pull_guide_menu(&mut self, page: &str) {
        if self.pull_key().as_deref() != Some(page) {
            return;
        }
        let first = self.pull_guide_menu() == Some(("Write guide", false));
        self.write_pull_guide(page);
        if first {
            self.choose_pull_tab(Tab::Guide);
        }
    }

    /// Goes to this stop; the one left behind on the way forward has been read.
    pub fn choose_pull_stop(&mut self, to: usize) {
        let Some(at) = self.guide_at() else {
            return;
        };
        let progress = self.pull_guide.progress.entry(at).or_default();
        if to > progress.position {
            progress.seen.insert(progress.position);
        }
        progress.position = to;
        let page = self.pull_key();
        if let Some(held) = page.and_then(|page| self.pull_guide.pages.get_mut(&page)) {
            held.rail_open = false;
        }
        self.want_guide_files();
    }

    /// "Finish review": the last stop has been read, and the review is written on the Summary.
    pub fn finish_pull_guide(&mut self) {
        let Some(at) = self.guide_at() else {
            return;
        };
        let progress = self.pull_guide.progress.entry(at).or_default();
        progress.seen.insert(progress.position);
        self.choose_pull_tab(Tab::Summary);
    }

    pub(super) fn pull_guide_tick(&mut self, now: Millis) -> bool {
        let due: Vec<(String, Value)> = { self.pull_guide.watches.iter_mut() }
            .filter(|(_, waited)| waited.due <= now)
            .map(|(key, waited)| {
                waited.due = now + AGAIN;
                (key.clone(), waited.payload.clone())
            })
            .collect();
        let any = !due.is_empty();
        for (key, payload) in due {
            self.read_guide(key, payload);
        }
        any
    }

    pub(super) fn pull_guide_changes_at(&self) -> Option<Millis> {
        self.pull_guide.watches.values().map(|one| one.due).min()
    }
}
