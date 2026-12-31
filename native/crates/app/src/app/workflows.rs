//! The workflows page: the list of runs as the server publishes it while the page is shown, the
//! run a person has picked, read again whenever it may have changed, and what they do with it.

pub(super) mod about;
mod beside;
mod doing;
mod files;
mod in_thread;
pub(super) mod opening;
mod view;

pub use doing::Deciding;
pub use files::{Deleted, Leave, Open};
pub use opening::Opening;
pub use view::Picker;

use rune::{TextEdit, Tx};
use serde_json::Value;
use talia_native_client::connection::State as Connection;
use talia_native_client::time::{Millis, age_changes_in};
use talia_native_client::workflows::list::{self, Row};
use talia_native_client::workflows::{self, Detail, Snapshot};
use talia_native_client::{Call, Follow, NOT_REACHED, News, Refusal};

use super::pages::Page;
use super::{App, Main};

/// Which list is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    NeedsYou,
    #[default]
    All,
}

pub struct State {
    /// The stream's number while it is followed.
    following: Option<u64>,
    /// None until the server has said it.
    snapshot: Option<Snapshot>,
    /// Why the list cannot be had.
    lost: Option<String>,
    scope: Scope,
    /// The words the list is narrowed to.
    pub filter: TextEdit,
    show_skipped: bool,
    /// The picked row: its key and its run.
    picked: Option<(String, String)>,
    /// A question's run is shown in the question's place.
    run_open: bool,
    /// The step a person picked in the shown run.
    step: Option<String>,
    /// The shown run with its steps.
    detail: Option<Detail>,
    detail_error: Option<String>,
    /// The run being read, and whether it changed meanwhile.
    reading: Option<(String, bool)>,
    doing: doing::State,
    files: files::State,
    in_thread: in_thread::State,
    view: view::State,
    beside: beside::State,
    about: about::State,
    /// A run asked for from elsewhere: it stays picked while no row of the list is it, as one
    /// another run invoked, or one older than the list.
    named: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            following: None,
            snapshot: None,
            lost: None,
            scope: Scope::default(),
            filter: TextEdit::new(""),
            show_skipped: false,
            picked: None,
            run_open: false,
            step: None,
            detail: None,
            detail_error: None,
            reading: None,
            doing: doing::State::default(),
            files: files::State::default(),
            in_thread: in_thread::State::default(),
            view: view::State::default(),
            beside: beside::State::default(),
            about: about::State::default(),
            named: None,
        }
    }
}

/// What is said of a change that was sent and got no answer.
const UNANSWERED: &str = "No answer came; it may have been done";

/// The change may have been made: it left, and no answer came back.
fn unanswered(refusal: &Refusal) -> bool {
    refusal.tag == NOT_REACHED && !refusal.never_sent()
}

impl State {
    /// What was written on the screen this one takes the place of.
    pub(super) fn take_over(&mut self, old: State) {
        self.files.take_over(old.files);
        self.doing.reasons = old.doing.reasons;
    }
}

impl App {
    /// The servers whose runs can be shown, by environment and name: those that are connected and
    /// have workflows switched on. `shown` is the screen of the server in front.
    #[must_use]
    pub(crate) fn workflow_servers<'a>(&'a self, shown: &Main) -> Vec<(&'a str, &'a str)> {
        let current = self.shown_server();
        (self.machines.known.iter())
            .filter(|machine| {
                let main = if machine.environment_id == current {
                    Some(shown)
                } else {
                    self.machines.parked(&machine.environment_id)
                };
                main.is_some_and(|main| {
                    main.workflows_on()
                        && matches!(main.view.connection, Connection::Connected { .. })
                })
            })
            .map(|machine| (machine.environment_id.as_str(), machine.label.as_str()))
            .collect()
    }

    /// Shows the runs of another server: that server comes to the front, with its page.
    pub fn show_workflows_of(&mut self, server: &str, tx: &mut Tx) {
        if server == self.shown_server() {
            return;
        }
        // The page that is left no longer follows its server's list.
        if let Some(main) = self.main_mut() {
            main.drop_page(Page::Workflows);
        }
        self.open_there(server, tx, |main| main.open_page(Page::Workflows));
    }
}

impl Main {
    /// Workflows can be used: the server has them switched on.
    #[must_use]
    pub fn workflows_on(&self) -> bool {
        workflows::enabled(self.server_config().settings())
    }

    /// Follows the list while its page is shown.
    pub(super) fn sync_workflows(&mut self) {
        let shown = self.shows_page(Page::Workflows);
        if shown == self.workflows.following.is_some() {
            return;
        }
        if let Some(number) = self.workflows.following.take() {
            self.unfollow(number);
        }
        self.workflows.lost = None;
        self.workflows.detail_error = None;
        if !shown {
            self.workflows.view.forget_states();
            self.workflows.doing.leave();
            self.workflows.files.leave();
            self.close_workflow_beside();
            return;
        }
        let follow = Follow::always(workflows::SUBSCRIBE, workflows::subscribe());
        let number = self.follow(follow, |main, news| match news {
            // A new connection sends the whole list first.
            News::Again => {
                main.workflows.lost = None;
                main.read_definitions();
            }
            News::Values(values) => main.set_workflows(&values),
            News::Ended(refusal) => {
                main.workflows.lost = refusal.map(|refusal| refusal.text);
            }
        });
        self.workflows.following = Some(number);
        // What was read before may be old now.
        self.read_run();
        self.read_definitions();
    }

    /// Values of the stream. Scenes give their own.
    pub fn set_workflows(&mut self, values: &[Value]) {
        let first = self.workflows.snapshot.is_none();
        let snapshot = self.workflows.snapshot.get_or_insert_default();
        for value in values {
            snapshot.apply(value);
        }
        self.workflows.lost = None;
        self.workflows.doing.follow(snapshot);
        self.keep_pick();
        self.offer_questions(!first);
        self.follow_definitions();
        // Steps do not move a run's time, so a run under way is read again on any change. The
        // steps held may still be those of the run shown before: then this one is not read yet.
        let moved = self.workflow_detail().is_none_or(|detail| {
            let listed = (self.workflows.snapshot.as_ref())
                .and_then(|snapshot| snapshot.run(&detail.run.id));
            detail.run.ended.is_none()
                || listed.is_some_and(|run| run.updated != detail.run.updated)
        });
        if moved {
            self.read_run();
        }
    }

    #[must_use]
    pub fn workflows(&self) -> Option<&Snapshot> {
        self.workflows.snapshot.as_ref()
    }

    #[must_use]
    pub fn workflows_lost(&self) -> Option<&str> {
        self.workflows.lost.as_deref()
    }

    #[must_use]
    pub fn workflows_scope(&self) -> Scope {
        self.workflows.scope
    }

    #[must_use]
    pub fn workflows_show_skipped(&self) -> bool {
        self.workflows.show_skipped
    }

    pub fn toggle_skipped_runs(&mut self) {
        self.workflows.show_skipped = !self.workflows.show_skipped;
    }

    /// The rows of the shown list, and how many skipped runs there are.
    #[must_use]
    pub fn workflow_rows(&self) -> (Vec<Row>, usize) {
        let Some(snapshot) = &self.workflows.snapshot else {
            return (Vec::new(), 0);
        };
        let filter = &self.workflows.filter.text;
        let (mut rows, skipped) = match self.workflows.scope {
            Scope::All => list::all_rows(snapshot, filter, self.workflows.show_skipped),
            Scope::NeedsYou => (self.question_queue(filter), 0),
        };
        self.narrow_rows(&mut rows);
        (rows, skipped)
    }

    /// What "Needs you" lists.
    fn question_queue(&self, filter: &str) -> Vec<Row> {
        let Some(snapshot) = &self.workflows.snapshot else {
            return Vec::new();
        };
        let mut rows = list::question_queue(snapshot, self.workflows.doing.answered_rows(), filter);
        if self.newest_first() {
            // Those asked at one time keep the order of their keys.
            rows.sort_by_key(|row| std::cmp::Reverse(row.ask.as_ref().map(|ask| ask.asked)));
        }
        rows
    }

    fn workflow_question_row(&self, key: &str) -> Option<Row> {
        self.question_queue("")
            .into_iter()
            .find(|row| row.key == key)
    }

    /// A reason is written for a question that is still asked.
    pub(super) fn writes_a_reason(&self) -> bool {
        let mut reasons = self.workflows.doing.reasons.iter();
        reasons.any(|(key, field)| {
            !field.text.trim().is_empty() && self.workflow_question_row(key).is_some()
        })
    }

    /// The row that is picked, also while the filter hides it from the list.
    #[must_use]
    pub fn picked_workflow_row(&self) -> Option<Row> {
        let snapshot = self.workflows.snapshot.as_ref()?;
        let (key, _) = self.workflows.picked.as_ref()?;
        let rows = match self.workflows.scope {
            Scope::All => list::all_rows(snapshot, "", true).0,
            Scope::NeedsYou => self.question_queue(""),
        };
        let row = rows.into_iter().find(|row| row.key == *key);
        row.or_else(|| self.named_workflow_row())
    }

    fn named_workflow_row(&self) -> Option<Row> {
        let (key, id) = self.workflows.picked.as_ref()?;
        if self.workflows.named.as_ref() != Some(id) {
            return None;
        }
        let listed = (self.workflows.snapshot.as_ref()).and_then(|snapshot| snapshot.run(id));
        let read = (self.workflows.detail.as_ref()).filter(|detail| detail.run.id == *id);
        let run = listed.or_else(|| read.map(|detail| &detail.run))?;
        Some(Row {
            key: key.clone(),
            run_id: id.clone(),
            run: Some(run.clone()),
            ask: None,
        })
    }

    /// The pick follows the list: the same row, else the same run, else the first.
    fn keep_pick(&mut self) {
        let Some(snapshot) = &self.workflows.snapshot else {
            return;
        };
        let rows = match self.workflows.scope {
            Scope::All => list::all_rows(snapshot, "", true).0,
            Scope::NeedsYou => self.question_queue(""),
        };
        let kept = self.workflows.picked.as_ref().and_then(|(key, run)| {
            (rows.iter().find(|row| row.key == *key))
                .or_else(|| rows.iter().find(|row| row.run_id == *run))
        });
        let pair = |row: &Row| (row.key.clone(), row.run_id.clone());
        let named = (self.workflows.picked.as_ref())
            .filter(|(_, run)| self.workflows.named.as_ref() == Some(run));
        let next = kept.map(pair).or_else(|| named.cloned()).or_else(|| {
            // A skipped run is not the one to open on.
            let first = rows.iter().find(|row| {
                (row.run.as_ref()).is_none_or(|run| run.status != workflows::Status::Skipped)
            });
            first.map(pair)
        });
        if next.as_ref().map(|(_, run)| run) != self.workflows.picked.as_ref().map(|(_, run)| run) {
            self.workflows.step = None;
            self.workflows.run_open = false;
        }
        self.workflows.picked = next;
        self.follow_beside();
        self.hold_question();
    }

    pub fn set_workflows_scope(&mut self, scope: Scope) {
        if self.workflows.scope == scope {
            return;
        }
        self.workflows.scope = scope;
        self.workflows.view.forget_states();
        self.workflows.doing.let_go();
        self.keep_pick();
        self.offer_questions(false);
        self.read_run();
        self.note_page(Page::Workflows);
    }

    /// What the page's tab says: the run, whether the questions are worked through, and the files,
    /// with the one that is open.
    pub(super) fn take_chosen_run(
        &mut self,
        run: Option<String>,
        queue: bool,
        files: Option<Option<String>>,
    ) {
        let state = &mut self.workflows;
        state.scope = if queue { Scope::NeedsYou } else { Scope::All };
        if let Some(run) = run {
            // By the run alone: `keep_pick` finds its row in the list.
            state.picked = Some((String::new(), run));
        }
        self.take_chosen_file(files);
    }

    pub fn pick_workflow_row(&mut self, key: &str, run_id: &str) {
        self.workflows.picked = Some((key.to_owned(), run_id.to_owned()));
        self.workflows.step = None;
        self.workflows.run_open = false;
        self.disarm();
        self.follow_beside();
        self.hold_question();
        self.offer_questions(false);
        self.read_run();
        self.note_page(Page::Workflows);
    }

    /// J and K: the next open row of the list as shown, or the one before.
    pub fn step_workflow_row(&mut self, forward: bool) {
        let (rows, _) = self.workflow_rows();
        let from = self.workflows.picked.as_ref().map(|(key, _)| key.as_str());
        // "Needs you" passes over what was answered; "All runs" stops at every row.
        let all = self.workflows.scope == Scope::All;
        let next = list::step(&rows, from, forward, |key| {
            all || !matches!(
                self.deciding(key),
                Deciding::Answered(_) | Deciding::Closed | Deciding::ClosedUnanswered
            )
        })
        .map(|row| (row.key.clone(), row.run_id.clone()));
        if let Some((key, run)) = next
            && from != Some(key.as_str())
        {
            self.pick_workflow_row(&key, &run);
        }
    }

    /// Shows a run another one invoked, or the one that invoked it.
    pub fn open_workflow_run(&mut self, run_id: &str) {
        let key = format!("run:{run_id}");
        self.workflows.scope = Scope::All;
        self.workflows.named = Some(run_id.to_owned());
        self.pick_workflow_row(&key, run_id);
        self.show_workflows_detail(true);
    }

    #[must_use]
    pub fn workflow_run_open(&self) -> bool {
        self.workflows.run_open
    }

    /// Shows the run of the picked question, or goes back to the question.
    pub fn show_workflow_run(&mut self, open: bool) {
        // What is asked for is the run or the question, not what lies over it.
        self.close_workflow_beside();
        self.workflows.run_open = open;
        self.offer_questions(false);
    }

    #[must_use]
    pub fn workflow_step(&self) -> Option<&str> {
        self.workflows.step.as_deref()
    }

    pub fn pick_workflow_step(&mut self, key: &str) {
        self.workflows.step = Some(key.to_owned());
    }

    /// The run whose steps the page shows: the one that asks, else the picked row's.
    #[must_use]
    pub fn shown_workflow_run(&self) -> Option<String> {
        let row = self.picked_workflow_row();
        match row {
            Some(row) => Some(row.ask.map_or(row.run_id, |ask| ask.run_id.clone())),
            None => self.workflows.picked.as_ref().map(|(_, run)| run.clone()),
        }
    }

    /// The shown run with its steps, once read.
    #[must_use]
    pub fn workflow_detail(&self) -> Option<&Detail> {
        let shown = self.shown_workflow_run()?;
        self.workflows
            .detail
            .as_ref()
            .filter(|detail| detail.run.id == shown)
    }

    #[must_use]
    pub fn workflow_detail_error(&self) -> Option<&str> {
        self.workflows.detail_error.as_deref()
    }

    /// Reads the shown run. While one read is under way, another of the same run waits for it.
    fn read_run(&mut self) {
        let Some(id) = self.shown_workflow_run() else {
            return;
        };
        if self.workflows.following.is_none() {
            return;
        }
        if let Some((reading, again)) = &mut self.workflows.reading
            && *reading == id
        {
            *again = true;
            return;
        }
        self.workflows.reading = Some((id.clone(), false));
        let asked = id.clone();
        let call = Call::read(workflows::GET, workflows::run(&id));
        self.call(call, move |main, answer| {
            let again = match &main.workflows.reading {
                Some((reading, again)) if *reading == asked => *again,
                // Another run has been asked for since.
                _ => return,
            };
            main.workflows.reading = None;
            match answer {
                Ok(value) => main.set_workflow_detail(&value),
                Err(refusal) => main.workflows.detail_error = Some(refusal.text),
            }
            if again {
                main.read_run();
            }
        });
    }

    /// A run as `workflows.get` answers. Scenes give their own.
    pub fn set_workflow_detail(&mut self, value: &Value) {
        if let Some(detail) = Detail::read(value) {
            self.workflows.detail = Some(detail);
            self.workflows.detail_error = None;
        }
    }

    /// When a time on the shown page reads differently next.
    #[must_use]
    pub(super) fn workflows_changes_at(&self, now: Millis) -> Option<Millis> {
        // An agent of a workflow in the open thread's details counts its seconds.
        let counting = self.page().is_none()
            && (self.opening_counts()
                || (self.thread())
                    .is_some_and(|thread| thread.workflows.iter().any(|one| !one.state.is_over())));
        if counting {
            return Some(now - now % 1_000 + 1_000);
        }
        self.workflows.following?;
        // A run under way counts its seconds.
        if self
            .workflow_detail()
            .is_some_and(|detail| detail.run.ended.is_none())
        {
            return Some(now - now % 1_000 + 1_000);
        }
        let runs = &self.workflows.snapshot.as_ref()?.runs;
        runs.iter()
            .map(|run| now + age_changes_in(run.ended.unwrap_or(run.updated), now))
            .min()
    }
}
