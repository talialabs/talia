//! What is done with a thread's pull request: "Fix" and "Resolve", which write into the message
//! field, marking a draft ready, and watching it.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use rune::WakeKey;
use talia_native_client::commits::pulls::{self, Detail};
use talia_native_client::commits::refusal_words;
use talia_native_client::pullwork::{self, Subject};
use talia_native_client::thread_pulls::Link;
use talia_native_client::thread_pulls::input::Resolved;
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED};

use super::Main;
use super::commits::pulls::Shown;
use super::notices::Notice;
use super::thread_pulls::Which;

/// The host's work, which can take a while.
const ACTS_WITHIN: Duration = Duration::from_secs(120);

const READY_REFUSED: &str =
    "The host refused it. Check that you have write access to this repository.";

/// The wake of the dialog's wait.
pub(crate) const WAKE: WakeKey = WakeKey::new(93);
/// The wait after the last letter before the host is asked about a link (the web app's).
const PREVIEW_AFTER: Millis = 300;

/// What the "Link pull request" dialog shows of the link in its field.
struct Preview {
    url: String,
    due: Millis,
    asked: bool,
    number: u64,
    detail: Option<Detail>,
}

/// What "Fix" and "Resolve" hand to the message field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Fix,
    Resolve,
}

#[derive(Default)]
pub struct State {
    /// The requests under way, by page or by thread and pull request, with the number of each.
    pending: HashMap<String, u64>,
    tries: u64,
    /// What the shell last said of the pull request a page was read for.
    seen: HashMap<String, String>,
    preview: Option<Preview>,
}

impl State {
    fn start(&mut self, key: &str) -> Option<u64> {
        if self.pending.contains_key(key) {
            return None;
        }
        self.tries += 1;
        self.pending.insert(key.to_owned(), self.tries);
        Some(self.tries)
    }

    fn end(&mut self, key: &str, number: u64) -> bool {
        let ours = self.pending.get(key) == Some(&number);
        if ours {
            self.pending.remove(key);
        }
        ours
    }
}

/// Where a button stands: on the card or on the page of the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    Card,
    Page,
}

impl Main {
    fn pullwork_shown(&self, at: At) -> Option<Shown> {
        match at {
            At::Card => self.card_shown(),
            At::Page => self.shown_pull(),
        }
    }

    /// What was read of the pull request a button stands at.
    #[must_use]
    pub fn pullwork_detail(&self, at: At) -> Option<&Detail> {
        let page = match at {
            At::Card => self.card_pull_page(),
            At::Page => self.pull_page(),
        };
        page?.detail.as_ref()
    }

    /// Reads the pull request the card names, and again when the shell says something new of it.
    pub(crate) fn load_card_pull(&mut self) {
        let Some(shown) = self.card_shown() else {
            return;
        };
        let links = self.linked_pulls();
        let said = links
            .iter()
            .find(|link| {
                link.number == shown.number
                    && shown.payload["repository"]
                        .as_str()
                        .is_some_and(|one| one.eq_ignore_ascii_case(&link.repository))
            })
            .and_then(|link| link.snapshot.as_ref())
            .map(|one| {
                format!(
                    "{}/{}/{:?}/{:?}/{:?}",
                    one.state, one.is_draft, one.checks_state, one.mergeability, one.updated_at
                )
            })
            .unwrap_or_default();
        let read = self.pull_page_of(&shown.key).is_some();
        let before = self.pullwork.seen.get(&shown.key);
        let changed = read && before.is_some_and(|before| *before != said);
        let busy = self
            .pull_page_of(&shown.key)
            .is_some_and(|page| page.reading || page.merging);
        // What changed while the page was busy is taken up afterwards.
        if changed && busy {
            return;
        }
        self.pullwork.seen.insert(shown.key.clone(), said);
        self.read_shown(shown, changed);
    }

    /// Whether "Fix" and "Resolve" have a message field to write into: a thread is open.
    #[must_use]
    pub fn hands_off(&self) -> bool {
        self.page().is_none() && self.thread().is_some()
    }

    /// "Resolve conflicts" where no thread stands beside the page: a new thread of the project on
    /// the pull request's own checkout gets the task.
    fn resolve_in_new_thread(&mut self) {
        let Some(shown) = self.shown_pull() else {
            return;
        };
        let Some(detail) = self.pullwork_detail(At::Page) else {
            return;
        };
        let url = detail.url.clone();
        let prompt = pullwork::resolve_prompt(&Subject::of(detail, shown.number), false);
        self.hand_to_checkout(&shown, &url, prompt, Vec::new());
    }

    /// Puts the task into the message field, to be read over and sent.
    pub fn hand_off(&mut self, at: At, task: Task) {
        if !self.hands_off() {
            if (at, task) == (At::Page, Task::Resolve) {
                self.resolve_in_new_thread();
            }
            return;
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(shown) = self.pullwork_shown(at) else {
            return;
        };
        let Some(detail) = self.pullwork_detail(at) else {
            return;
        };
        let pull = Subject::of(detail, shown.number);
        let (prompt, record) = match task {
            Task::Fix => (
                pullwork::fix_prompt(&pull),
                Some(pullwork::context_record(&pull)),
            ),
            Task::Resolve => (pullwork::resolve_prompt(&pull, true), None),
        };
        // The page may be a tab beside the conversation: the words are the conversation's.
        self.in_message_of(&thread, |main| {
            let words = pullwork::handed(&main.own_draft_words(), &prompt, record.as_ref());
            main.in_own_draft(|draft| crate::app::quotes::put(draft, &words));
            if main.words_aside().is_some() {
                main.say_kept_aside();
            } else {
                main.notify(
                    Notice::success("Added to the composer")
                        .text("The task is in the composer. Read it over, then send."),
                );
            }
        });
        if let Some(record) = record {
            self.keep_line_comment(&thread, record);
        }
    }

    /// Whether "Ready" was pressed and not yet answered.
    #[must_use]
    pub fn marking_ready(&self, at: At) -> bool {
        self.pullwork_shown(at)
            .is_some_and(|shown| self.pullwork.pending.contains_key(&shown.key))
    }

    /// Marks a draft ready for review. One press, one request.
    pub fn mark_ready(&mut self, at: At) {
        if !self.pull_may_write() {
            return;
        }
        let Some(shown) = self.pullwork_shown(at) else {
            return;
        };
        if !self
            .pullwork_detail(at)
            .is_some_and(pullwork::may_mark_ready)
        {
            return;
        }
        if self.pull_stack_holds(&shown) {
            let words = "A stack action covers this pull request; see its page.";
            let title = format!("Could not mark #{} ready for review", shown.number);
            self.notify(Notice::error(title).text(words));
            return;
        }
        let Some(number) = self.pullwork.start(&shown.key) else {
            return;
        };
        let (method, payload) = pullwork::ready_payload(shown.payload.clone());
        let call = Call::change(method, payload).within(ACTS_WITHIN);
        self.call(call, move |main, answer| {
            if !main.pullwork.end(&shown.key, number) {
                return;
            }
            let pull = shown.number;
            match answer {
                Ok(_) => {
                    main.notify(Notice::success("Marked ready for review"));
                }
                Err(refusal) => {
                    let words = refusal_words(&refusal);
                    let notice = if refusal.never_sent() {
                        Notice::error(format!("Could not mark #{pull} ready for review"))
                            .text(words)
                    } else if refusal.tag == NOT_REACHED {
                        Notice::error(format!(
                            "No answer came; #{pull} may have been marked ready"
                        ))
                    } else {
                        let words = if words.is_empty() {
                            READY_REFUSED.to_owned()
                        } else {
                            words
                        };
                        Notice::error(format!("Could not mark #{pull} ready for review"))
                            .text(words)
                    };
                    main.notify(notice);
                }
            }
            // Done or not, the host may have something new to say.
            main.read_shown(shown, true);
        });
    }

    /// The open thread's links, with what has been read of them since.
    #[must_use]
    pub fn live_pulls(&self) -> Arc<Vec<Link>> {
        let links = self.linked_pulls();
        let Some(project) = self.thread_row().map(|row| row.project_id.as_str()) else {
            return links;
        };
        let live = |link: &Link| {
            let read = self.read_of(project, &link.host, &link.repository, link.number)?;
            pullwork::live(link.snapshot.as_ref(), read)
        };
        let changed: Vec<_> = links.iter().map(live).collect();
        if changed.iter().all(Option::is_none) {
            return links;
        }
        let mut merged = links.as_ref().clone();
        for (link, now) in merged.iter_mut().zip(changed) {
            if now.is_some() {
                link.snapshot = now;
            }
        }
        Arc::new(merged)
    }

    /// Asks the host about the link in the dialog's field, once the typing has settled. Says when
    /// it wants to be called again.
    pub fn preview_tick(&mut self, now: Millis) -> Option<Millis> {
        let link = match self.link_resolved() {
            Some(Resolved::Link {
                url,
                host,
                repository,
                number,
            }) => Some((url, host, repository, number)),
            _ => None,
        };
        let Some((url, host, repository, number)) = link else {
            self.pullwork.preview = None;
            return None;
        };
        if self
            .pullwork
            .preview
            .as_ref()
            .is_none_or(|one| one.url != url)
        {
            self.pullwork.tries += 1;
            self.pullwork.preview = Some(Preview {
                url: url.clone(),
                due: now + PREVIEW_AFTER,
                asked: false,
                number: self.pullwork.tries,
                detail: None,
            });
        }
        let preview = self.pullwork.preview.as_mut()?;
        if preview.asked {
            return None;
        }
        if now < preview.due {
            return Some(preview.due);
        }
        preview.asked = true;
        let attempt = preview.number;
        // Only the host of the thread's project can be read from here.
        if !self.reads_pull_of(&host) {
            return None;
        }
        let project = self.thread_row()?.project_id.clone();
        let payload = pulls::reference(&project, &repository, number, Some(&host));
        let call = Call::read(pulls::DETAIL, payload);
        self.call(call, move |main, answer| {
            let preview = main.pullwork.preview.as_mut();
            if let Some(preview) = preview.filter(|one| one.number == attempt)
                && let Ok(answer) = answer
            {
                preview.detail = serde_json::from_value(answer).ok();
            }
        });
        None
    }

    /// What was read of the link at `url`.
    #[must_use]
    pub fn link_preview(&self, url: &str) -> Option<&Detail> {
        let preview = self.pullwork.preview.as_ref()?;
        preview.detail.as_ref().filter(|_| preview.url == url)
    }

    /// Whether the server has pull request watches.
    #[must_use]
    pub fn watches_pulls(&self) -> bool {
        let capabilities = &self.server_config().value()["environment"]["capabilities"];
        capabilities["threadPullRequestWatch"].as_bool() == Some(true)
    }

    /// What the row's menu offers: `Some(true)` for "Stop watching", `Some(false)` for "Watch for
    /// changes".
    #[must_use]
    pub fn watch_entry(&self, which: &Which) -> Option<bool> {
        if !self.watches_pulls() {
            return None;
        }
        let links = self.live_pulls();
        let link = links.iter().find(|link| Which::of(link) == *which)?;
        if link
            .snapshot
            .as_ref()
            .is_some_and(|one| one.state != "open")
        {
            return None;
        }
        let row = self.thread_row()?;
        let may = pullwork::may_watch(
            false,
            row.settled || row.section == talia_native_client::shell::Section::Settled,
            row.kin.agent,
        );
        (link.watch || may).then_some(link.watch)
    }

    /// "Watch for changes" and "Stop watching".
    pub fn set_watching(&mut self, which: &Which, watching: bool) {
        self.close_linked_menu();
        if self.watch_entry(which) == Some(watching) || self.watch_entry(which).is_none() {
            return;
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let key = format!("watch:{thread}:{}", which.key());
        let Some(number) = self.pullwork.start(&key) else {
            return;
        };
        let command = pullwork::watch_command(
            &thread,
            &which.host,
            &which.repository,
            which.number,
            watching,
        );
        let pull = which.number;
        self.call(Call::command(command), move |main, answer| {
            if !main.pullwork.end(&key, number) {
                return;
            }
            if let Err(refusal) = answer {
                let what = if watching { "watch" } else { "stop watching" };
                let title = if refusal.tag == NOT_REACHED && !refusal.never_sent() {
                    format!("No answer came for #{pull}; it may have been done")
                } else {
                    format!("Could not {what} #{pull}")
                };
                main.notify(Notice::error(title).text(refusal_words(&refusal)));
            }
        });
    }
}
