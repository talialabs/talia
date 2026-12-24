//! From a pull request's page into a thread: a question or an explanation, and one
//! remark of its conversation.

use talia_native_client::pull_ask;
use talia_native_client::pull_guide::Stop;
use talia_native_client::pullwork;
use talia_native_client::review::Record;

use super::Main;
use super::notices::Notice;
use super::pull_code::Tab;
use super::pull_machines::Refused;
use super::right::Surface;

const ADDED: &str = "Added to the composer";

/// What the thread is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Question,
    Explain,
}

impl Main {
    /// The shown page's project, number and pull request.
    pub(super) fn pull_asked(&self, page: &str) -> Option<(String, u64)> {
        let shown = self.shown_pull().filter(|shown| shown.key == page)?;
        let project = shown.payload["projectId"].as_str()?.to_owned();
        Some((project, shown.number))
    }

    /// Writes `prompt` and the chips of `records` into the message of the thread on the screen,
    /// and says `added` under `title`.
    pub(super) fn write_for_thread(
        &mut self,
        thread: &str,
        prompt: &str,
        records: Vec<Record>,
        title: &'static str,
        added: &str,
    ) {
        let added = added.to_owned();
        self.in_message_of(thread, |main| {
            let mut words = main.own_draft_words();
            words = pullwork::handed(&words, prompt, None);
            for record in &records {
                words = pullwork::handed(&words, "", Some(record));
            }
            main.in_own_draft(|draft| crate::app::quotes::put(draft, &words));
            // The field may hold something else just now: then that is what is said.
            if main.words_aside().is_some() {
                main.say_kept_aside();
            } else {
                main.notify(Notice::success(title).text(added));
            }
        });
        for record in records {
            self.keep_line_comment(thread, record);
        }
    }

    /// A new thread in the project, and its id.
    pub(super) fn asked_thread(&mut self, project: &str) -> Option<String> {
        self.new_thread_in(project);
        let draft = self.new_draft().filter(|one| one.row.project_id == project);
        let id = draft.map(|draft| draft.row.id.clone());
        if id.is_none() {
            self.notify(Notice::error("Could not open a thread"));
        }
        id
    }

    /// "Ask a question" and "Explain this PR": into the thread beside the page, else a new one
    /// in the project.
    pub fn ask_about_pull(&mut self, page: &str, ask: Ask) {
        let Some((project, number)) = self.pull_asked(page) else {
            return;
        };
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        let (_, term) = pull_ask::terms(&detail.url);
        let (prompt, record) = match ask {
            Ask::Question => pull_ask::question(detail, number),
            Ask::Explain => pull_ask::explain(detail, number),
        };
        let what = asked_words(term, &prompt);
        if self.hands_off() {
            let Some(thread) = self.thread_id().map(str::to_owned) else {
                return;
            };
            self.write_for_thread(&thread, &prompt, vec![record], ADDED, &what);
            return;
        }
        let run = move |main: &mut Main, project: &str| {
            let Some(thread) = main.asked_thread(project) else {
                return Err(Refused::Said);
            };
            main.write_for_thread(&thread, &prompt, vec![record], ADDED, &what);
            Ok(())
        };
        self.on_pull_machine(page, &project, run, |_| {});
    }

    /// A question of a stop of the review guide, or the stop alone: into the thread beside the
    /// page, else a new one in the project, which keeps the guide beside it.
    pub fn ask_about_stop(&mut self, page: &str, stop: &Stop, index: usize, question: &str) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        let (prompt, records) = pull_ask::guide_stop(detail, shown.number, stop, index, question);
        self.ask_from_guide(page, &prompt, records, |_| {});
    }

    /// What the review guide asks goes into the thread beside the page, else a new one in the
    /// project, which keeps the guide beside it. Whether a composer got it.
    pub(super) fn ask_from_guide(
        &mut self,
        page: &str,
        prompt: &str,
        records: [Record; 2],
        done: impl FnOnce(&mut Main) + 'static,
    ) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        let (_, term) = pull_ask::terms(&detail.url);
        let what = asked_words(term, prompt);
        if self.hands_off() {
            let Some(thread) = self.thread_id().map(str::to_owned) else {
                return;
            };
            self.write_for_thread(&thread, prompt, records.into(), ADDED, &what);
            done(self);
            return;
        }
        let words = |name: &str| shown.payload[name].as_str().map(str::to_owned);
        let (Some(project), Some(repository)) = (words("projectId"), words("repository")) else {
            return;
        };
        let (host, number) = (words("host"), shown.number);
        let prompt = prompt.to_owned();
        let shown_project = project.clone();
        let run = move |main: &mut Main, project: &str| {
            let Some(thread) = main.asked_thread(project) else {
                return Err(Refused::Said);
            };
            main.write_for_thread(&thread, &prompt, records.into(), ADDED, &what);
            main.open_surface(Surface::PullRequest {
                project: Some(project.to_owned()),
                host,
                repository,
                number,
            });
            // Another machine may have no guide of its own to show.
            if project == shown_project {
                main.choose_pull_tab(Tab::Guide);
            }
            Ok(())
        };
        self.on_pull_machine(page, &project, run, done);
    }

    /// "Add to chat" on a remark: the pull request's chip once, then the remark's.
    pub fn add_remark_to_chat(&mut self, page: &str, remark: Record) {
        if !self.hands_off() {
            return;
        }
        let Some((_, number)) = self.pull_asked(page) else {
            return;
        };
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        let reference = pull_ask::reference(detail, number);
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        // One that is there already keeps what was asked with it.
        let there = self.own_draft_words_of(&thread);
        let mut records = vec![remark];
        if !there.contains(&format!("]({})", reference.href())) {
            records.insert(0, reference);
        }
        self.write_for_thread(&thread, "", records, ADDED, "Read it over, then send.");
    }

    /// "Add to agent" beside lines of the diff: what was written about them into the message of
    /// the thread beside the page, else of a new one, with their chip and the pull request's.
    pub fn add_lines_to_agent(&mut self, page: &str) {
        let Some((project, number)) = self.pull_asked(page) else {
            return;
        };
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        let Some((words, path, excerpt)) = self.pull_written(page) else {
            return;
        };
        let prompt = pull_ask::request(words);
        let lines = pull_ask::selection(detail, number, path, excerpt);
        let reference = pull_ask::reference(detail, number);
        let hand = move |main: &mut Main, thread: &str| {
            let there = main.own_draft_words_of(thread);
            let mut records = vec![lines];
            if !there.contains(&format!("]({})", reference.href())) {
                records.insert(0, reference);
            }
            main.write_for_thread(thread, &prompt, records, ADDED, "Read it over, then send.");
        };
        if self.hands_off() {
            let Some(thread) = self.thread_id().map(str::to_owned) else {
                return;
            };
            self.end_pull_comment(page);
            hand(self, &thread);
            return;
        }
        let run = move |main: &mut Main, project: &str| {
            let Some(thread) = main.asked_thread(project) else {
                return Err(Refused::Said);
            };
            hand(main, &thread);
            Ok(())
        };
        // Without a thread the words stay where they are.
        let written = page.to_owned();
        self.on_pull_machine(page, &project, run, move |main| {
            main.end_pull_comment(&written);
        });
    }

    fn own_draft_words_of(&mut self, thread: &str) -> String {
        let mut words = String::new();
        self.in_message_of(thread, |main| words = main.own_draft_words());
        words
    }
}

/// What is said once the composer has it (`startAsk`).
fn asked_words(term: &str, prompt: &str) -> String {
    if prompt.is_empty() {
        format!("The {term} is in the composer. Type your question, then send.")
    } else {
        "The question is in the composer. Read it over, then send.".to_owned()
    }
}
