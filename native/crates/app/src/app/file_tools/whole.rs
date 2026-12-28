//! The whole of a file that the read of a text file cuts (`useFullFileText`): a large source,
//! and a large notebook.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::json;
use talia_native_client::attached::{self, Source};
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::Key;
use crate::app::Main;
use crate::app::conversation::Opened;

/// Whole files that are kept at once, beside those a pane shows.
const KEPT: usize = 4;
/// A file this small stays when its tab is left, so that it is there on the way back.
const SMALL: usize = 8 * 1024 * 1024;

pub(crate) enum Whole {
    Got {
        text: Arc<str>,
        lines: Arc<[String]>,
    },
    /// The server does not give it, or it is longer than the app takes.
    Failed { too_large: bool },
}

#[derive(Default)]
struct Fetched {
    /// What came last: it stays while the file is got again.
    shown: Option<Whole>,
    /// The newest request, whose answer alone counts.
    number: u64,
    /// The file is to be got again.
    stale: bool,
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
            Some(Whole::Got { lines: all, .. }) if *truncated => Some(Arc::clone(all)),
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
        if held.is_some_and(|held| !held.stale) {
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
        let whole = &mut self.file_tools.whole;
        whole.asked += 1;
        let number = whole.asked;
        let held = whole.files.entry(key.clone()).or_default();
        held.number = number;
        held.stale = false;
        let resource = json!({"_tag": "draft-workspace-file", "cwd": key.0, "path": key.1,
            "disposition": "attachment"});
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        self.call(call, move |main, answer| match answer {
            Ok(value) => {
                let Some(address) = attached::address(&value).map(str::to_owned) else {
                    main.keep_whole(&key, number, Whole::Failed { too_large: false });
                    return;
                };
                main.get_file(
                    Source::Path(address),
                    |_| None,
                    move |main, file| match file {
                        Ok(file) => {
                            let text = String::from_utf8_lossy(&file.bytes);
                            let lines = text.lines().map(str::to_owned).collect();
                            let text = text.into();
                            main.keep_whole(&key, number, Whole::Got { text, lines });
                        }
                        Err(refusal) => main.without_whole(&key, number, &refusal),
                    },
                );
            }
            Err(refusal) => main.without_whole(&key, number, &refusal),
        });
    }

    fn keep_whole(&mut self, key: &Key, number: u64, whole: Whole) {
        let held = self.file_tools.whole.files.get_mut(key);
        if let Some(held) = held.filter(|held| held.number == number) {
            held.shown = Some(whole);
            // What is looked for is looked for in all of it.
            self.file_read_again(key);
        }
    }

    /// Only the server's "no" is for good; after anything else it is asked again.
    fn without_whole(&mut self, key: &Key, number: u64, refusal: &Refusal) {
        // An answer longer than the app reads is told as one that did not arrive.
        if refusal.text.contains("length limit") {
            self.keep_whole(key, number, Whole::Failed { too_large: true });
        } else if refusal.tag != NOT_REACHED {
            self.keep_whole(key, number, Whole::Failed { too_large: false });
        } else {
            let held = self.file_tools.whole.files.get_mut(key);
            if let Some(held) = held.filter(|held| held.number == number) {
                held.stale = true;
            }
        }
    }

    /// The file was read again, so it may have changed: the whole of it is asked for anew.
    pub(in crate::app) fn forget_whole(&mut self, key: &Key) {
        if let Some(held) = self.file_tools.whole.files.get_mut(key) {
            held.stale = true;
        }
    }
}
