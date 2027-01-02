//! The whole of a file that the read of a text file cuts (`useFullFileText`): a large source,
//! and a large notebook.

use std::collections::HashMap;
use std::sync::Arc;

use rune::WakeKey;
use serde_json::json;
use talia_native_client::attached::{self, Source};
use talia_native_client::time::Millis;
use talia_native_client::unloaded::Unloaded;
use talia_native_client::{Call, Refusal};

use super::Key;
use crate::app::Main;
use crate::app::conversation::Opened;
use crate::late::{Lost, Stand};

/// Whole files that are kept at once, beside those a pane shows.
const KEPT: usize = 4;
/// A file this small stays when its tab is left, so that it is there on the way back.
const SMALL: usize = 8 * 1024 * 1024;
/// A larger file is not listed, only copied: what lists it runs on the window's thread and took
/// about 25 to 35 ms of it for each megabyte (0.2 to 0.3 s more for 7.9 MB than for a small
/// file, 0.4 s for 20 MB, 1.6 s for 60 MB), and it is not to stand for more than about 200 ms.
const SHOWN: usize = 6_000_000;
/// A file with a longer line, or with more lines (`RENDERED_MAX_LINES`), is not listed: a row is
/// shaped as one on the window's thread, and each line is kept by itself. It is still copied.
const LONGEST: usize = 1_000_000;
const MOST_LINES: usize = 1_200_000;
/// The pauses before a file that did not arrive is asked for again. After the last one it waits
/// until it is read again: by "Refresh", or when its tab is opened anew.
const PAUSES: [Millis; 2] = [5_000, 30_000];
pub(crate) const WAKE: WakeKey = WakeKey::new(297);

pub(crate) enum Whole {
    Got {
        text: Arc<str>,
        /// None where they are too long or too many to be listed.
        lines: Option<Arc<[String]>>,
    },
    Failed(Why),
}

#[derive(Clone, Copy)]
pub(crate) enum Why {
    /// Longer than the app takes.
    TooLarge,
    /// The server does not give it.
    Refused,
}

#[derive(Default)]
struct Fetched {
    /// What came last: it stays while the file is got again.
    shown: Option<Whole>,
    /// The newest request, whose answer alone counts.
    number: u64,
    /// The file is to be got again.
    stale: bool,
    /// The newest request brought an answer, and the file was not read again since.
    fresh: bool,
    /// The newest request did not arrive. What came before it stays.
    lost: bool,
    /// Why it was asked for in vain, also while it is asked for again.
    why: Option<Lost>,
    /// How often in a row it did not arrive.
    broken: usize,
    /// Not to be asked for before this is over.
    wait: Option<Wait>,
}

impl Fetched {
    fn ask_anew(&mut self) {
        self.stale = true;
        self.broken = 0;
        self.wait = None;
    }
}

#[derive(Clone, Copy)]
enum Wait {
    /// So long from the next look at the clock: the answer that sets it comes without one.
    For(Millis),
    Until(Millis),
}

#[derive(Default)]
pub(super) struct State {
    files: HashMap<Key, Fetched>,
    asked: u64,
}

impl State {
    /// Lets go of the large ones that `shown` does not name.
    pub(super) fn leave(&mut self, shown: impl Fn(&Key) -> bool) {
        self.files.retain(|key, held| {
            shown(key)
                || !matches!(&held.shown, Some(Whole::Got { text, .. }) if text.len() > SMALL)
        });
    }
}

impl Main {
    pub(crate) fn whole_of(&self, path: &str) -> Option<&Whole> {
        let key = self.key_of(path)?;
        self.file_tools.whole.files.get(&key)?.shown.as_ref()
    }

    fn whole_lost(&self, path: &str) -> Option<&Lost> {
        let held = self.file_tools.whole.files.get(&self.key_of(path)?)?;
        held.why.as_ref()
    }

    /// How it stands with the rest of a file that is not here.
    pub(crate) fn whole_stand(&self, path: &str) -> Stand {
        self.stand_of(self.whole_lost(path))
    }

    /// Whether its place has "Retry" now.
    pub(crate) fn offers_whole(&self, path: &str) -> bool {
        self.offers_again(self.whole_lost(path))
    }

    /// "Retry": it is asked for at once, and has all its tries again.
    pub(crate) fn retry_whole(&mut self, path: &str) {
        let Some(key) = self.key_of(path) else {
            return;
        };
        let held = self.file_tools.whole.files.get_mut(&key);
        let Some(held) = held.filter(|held| held.why.as_ref().is_some_and(|why| !why.asked)) else {
            return;
        };
        held.ask_anew();
        self.every_pane(Self::follow_whole);
    }

    /// Whether what [`Self::whole_of`] gives is the file as it was last read.
    pub(crate) fn whole_is_fresh(&self, path: &str) -> bool {
        let held = self
            .key_of(path)
            .and_then(|key| self.file_tools.whole.files.get(&key));
        held.is_some_and(|held| held.fresh)
    }

    /// The lines of a file that is here: all of them where the whole of a cut one has come.
    pub(crate) fn all_lines(&self, key: &Key) -> Option<Arc<[String]>> {
        let Opened::Ready {
            lines, truncated, ..
        } = self.file_tools.files.get(key)?
        else {
            return None;
        };
        let held = self.file_tools.whole.files.get(key);
        match held.and_then(|held| held.shown.as_ref()) {
            Some(Whole::Got {
                lines: Some(all), ..
            }) if *truncated => Some(Arc::clone(all)),
            _ => Some(Arc::clone(lines)),
        }
    }

    /// Gets the whole of the shown file when the read of its text was cut, and what shows it
    /// needs all of it.
    pub(in crate::app) fn follow_whole(&mut self) {
        let Some(key) = self.file.clone() else {
            return;
        };
        let cut = matches!(
            self.file_tools.files.get(&key),
            Some(Opened::Ready {
                truncated: true,
                ..
            })
        );
        if !cut || !(self.shows_lines(&key.1) || self.renders_notebook(&key.1)) {
            return;
        }
        let held = self.file_tools.whole.files.get(&key);
        if held.is_some_and(|held| !held.stale || held.wait.is_some()) {
            return;
        }
        if held.is_none() && self.file_tools.whole.files.len() >= KEPT {
            let shown: Vec<Key> = (self.file_tools.whole.files.keys())
                .filter(|key| self.is_file_shown(key))
                .cloned()
                .collect();
            let kept = &mut self.file_tools.whole.files;
            kept.retain(|key, _| shown.contains(key));
        }
        let over = self.connection_number();
        let whole = &mut self.file_tools.whole;
        whole.asked += 1;
        let number = whole.asked;
        let held = whole.files.entry(key.clone()).or_default();
        held.number = number;
        held.stale = false;
        held.fresh = false;
        held.lost = false;
        if let Some(why) = &mut held.why {
            why.asked = true;
        }
        let resource = json!({"_tag": "draft-workspace-file", "cwd": key.0, "path": key.1,
            "disposition": "attachment"});
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        self.call(call, move |main, answer| match answer {
            Ok(value) => {
                let Some(address) = attached::address(&value).map(str::to_owned) else {
                    let why = Unloaded::again("The server's answer could not be read.");
                    main.refuse_whole(&key, number, Lost::new(why, false, over));
                    return;
                };
                main.get_file(
                    Source::Path(address),
                    |_| None,
                    move |main, file| match file {
                        Ok(file) => {
                            // The read of a text file leaves the mark of its encoding out.
                            let text = String::from_utf8_lossy(&file.bytes);
                            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
                            let lines = listed(text);
                            let text = text.into();
                            main.keep_whole(&key, number, Whole::Got { text, lines });
                        }
                        Err(refusal) => main.without_whole(&key, number, over, &refusal),
                    },
                );
            }
            Err(refusal) => main.without_whole(&key, number, over, &refusal),
        });
    }

    fn keep_whole(&mut self, key: &Key, number: u64, whole: Whole) {
        // A large one that no pane shows any more is not kept.
        let large = matches!(&whole, Whole::Got { text, .. } if text.len() > SMALL);
        if large && !self.is_file_shown(key) {
            let files = &mut self.file_tools.whole.files;
            if files.get(key).is_some_and(|held| held.number == number) {
                files.remove(key);
            }
            return;
        }
        let held = self.file_tools.whole.files.get_mut(key);
        if let Some(held) = held.filter(|held| held.number == number) {
            held.broken = 0;
            held.shown = Some(whole);
            held.why = None;
            held.fresh = true;
            // What is looked for is looked for in all of it.
            self.file_read_again(key);
        }
    }

    /// The server does not give it.
    fn refuse_whole(&mut self, key: &Key, number: u64, why: Lost) {
        self.keep_whole(key, number, Whole::Failed(Why::Refused));
        let held = self.file_tools.whole.files.get_mut(key);
        if let Some(held) = held.filter(|held| held.number == number) {
            held.why = Some(why);
        }
    }

    /// What did not arrive is asked for again after a pause, and not for ever: a file of this
    /// size is not to be started again and again.
    fn without_whole(&mut self, key: &Key, number: u64, over: u64, refusal: &Refusal) {
        let why = Lost::new(Unloaded::of(refusal), refusal.is_unreached(), over);
        // An answer longer than the app reads is told as one that did not arrive.
        if refusal.text.contains("length limit") {
            self.keep_whole(key, number, Whole::Failed(Why::TooLarge));
        } else if !refusal.is_unreached() {
            self.refuse_whole(key, number, why);
        } else {
            let held = self.file_tools.whole.files.get_mut(key);
            if let Some(held) = held.filter(|held| held.number == number) {
                held.wait = PAUSES.get(held.broken).copied().map(Wait::For);
                held.stale = held.wait.is_some();
                held.broken += 1;
                held.lost = true;
                held.why = Some(why);
            }
        }
    }

    /// The server is heard again: what did not arrive is asked for anew, also where the tries
    /// were used up, which without a line they are at once.
    pub(in crate::app) fn whole_reconnected(&mut self) {
        for held in self.file_tools.whole.files.values_mut() {
            if held.lost || (held.why.as_ref()).is_some_and(|why| why.why.again && !why.asked) {
                held.ask_anew();
            }
        }
        self.every_pane(Self::follow_whole);
    }

    /// Asks again for what has waited long enough. Whether it did, and when the next one has.
    pub(in crate::app) fn tick_whole(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let (mut due, mut next) = (false, None);
        for held in self.file_tools.whole.files.values_mut() {
            let at = match held.wait {
                Some(Wait::For(pause)) => now + pause,
                Some(Wait::Until(at)) => at,
                None => continue,
            };
            if at <= now {
                held.wait = None;
                due = true;
            } else {
                held.wait = Some(Wait::Until(at));
                next = Some(next.map_or(at, |next: Millis| next.min(at)));
            }
        }
        if due {
            self.every_pane(Self::follow_whole);
        }
        (due, next)
    }

    /// The file was read again, so it may have changed: the whole of it is asked for anew.
    pub(in crate::app) fn forget_whole(&mut self, key: &Key) {
        if let Some(held) = self.file_tools.whole.files.get_mut(key) {
            held.fresh = false;
            held.ask_anew();
        }
    }
}

/// The lines of `text`, where they can be listed.
fn listed(text: &str) -> Option<Arc<[String]>> {
    if text.len() > SHOWN {
        return None;
    }
    let mut count = 0;
    let fits = text.lines().all(|line| {
        count += 1;
        line.len() <= LONGEST && count <= MOST_LINES
    });
    fits.then(|| text.lines().map(str::to_owned).collect())
}
