//! The rows of the open thread: from the view, with what the user has opened.

use super::*;
use crate::agent_sign::{self, Account};
use crate::group_box::Places;
use talia_native_client::thread::agent::{Agent, title};
use talia_native_client::thread::agent_model::{self, Place};
use talia_native_client::thread::{Item, ThreadView};
use talia_native_client::timeline::turn_fold::Trouble;
use talia_native_client::timeline::{Calls, Folds, meta_last, rows_folded};
use talia_native_client::wire::ModelSwitch;

/// Where a thread is at work.
pub(crate) fn place(row: &ThreadRow) -> Place<'_> {
    Place {
        project: &row.project_id,
        project_title: &row.project,
        folder: &row.cwd,
        branch: row.branch.as_deref(),
        worktree: row.worktree,
    }
}

/// What the view asks of all rows together, each time it is made: a long thread has thousands of
/// them, and they are the same until the next [`Main::refold`].
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Whole {
    pub(crate) places: Places,
    /// The last "Working" line.
    pub(crate) working: Option<usize>,
    /// The last compaction that runs, which has a line of its own instead of the "Working" one.
    pub(crate) compacting: Option<usize>,
}

impl Whole {
    fn of(rows: &[Entry]) -> Self {
        let last = |is: fn(&Row) -> bool| rows.iter().rposition(|entry| is(&entry.row));
        Self {
            places: Places::of(rows.iter().map(|entry| &entry.row)),
            working: last(|row| matches!(row, Row::Working { .. })),
            compacting: last(|row| {
                matches!(row, Row::Item(item)
                    if matches!(item.kind, Kind::Compaction { running: true, .. }))
            }),
        }
    }
}

impl Main {
    /// What is asked of all rows together.
    pub(crate) fn whole(&self) -> &Whole {
        debug_assert_eq!(
            self.whole,
            Whole::of(&self.rows),
            "rows changed by themselves"
        );
        &self.whole
    }

    pub(super) fn refold(&mut self) {
        self.follow_opening();
        self.keep_cards();
        if let Some(view) = self.own_thread().cloned() {
            self.settle_sent(&view);
        }
        let asks = { self.thread_row() }.is_some_and(|row| row.state == ThreadState::NeedsInput);
        let thread = self.thread().filter(|_| self.held.is_none());
        let calls = Calls::of_id(
            self.device()
                .value("toolCallVisibility")
                .as_str()
                .unwrap_or_default(),
        );
        let folds = Folds::of(self.device());
        let asking = thread.map(|thread| self.asking_subagents(thread));
        let asking = asking.unwrap_or_default();
        let mut rows = thread.map_or_else(Vec::new, |thread| {
            let mut rows = rows_folded(thread, &self.open, asks, &asking, calls, folds);
            meta_last(&mut rows, thread);
            self.count_from_key(thread, &mut rows);
            rows
        });
        if self.setup_failed() {
            for row in &mut rows {
                if let Row::Working {
                    history: Some(history),
                    ..
                } = row
                {
                    history.trouble.get_or_insert(Trouble::SetupFailed);
                }
            }
        }
        if self.setup_goes_first() {
            rows.retain(|row| !matches!(row, Row::Thinking { .. }));
        }
        self.leave_to_pill(&mut rows, &asking);
        self.add_child_cards(&mut rows);
        if let Some(open) = self.thread_id().filter(|_| self.held.is_none()) {
            rows.extend(self.sent_rows(open));
        }
        // Without a connection nobody knows how long a turn has run, or whether it still does. That
        // it waited for the user is known, and where the pill tells of it, it says what it may.
        if !self.is_connected() && !self.pill_tells() {
            for row in &mut rows {
                if let Row::Working {
                    since,
                    paused: None,
                    ..
                } = row
                {
                    *since = None;
                }
            }
        }
        let closes = { self.whole.working }.and_then(|_| fold_closes::closes(&self.rows, &rows));
        self.revision += 1;
        let revision = self.revision;
        let mut before = std::mem::take(&mut self.rows);
        self.whole = Whole::default();
        // Rows are the same up to where something changed; after that, look by key.
        let mut later: Option<HashMap<String, Entry>> = None;
        let entries = rows.into_iter().enumerate().map(|(index, row)| {
            let aside = self.aside(&row);
            let same_entry = |old: &Entry| same(&old.row, &row) && old.aside == aside;
            let old = match &mut later {
                None if before.get(index).is_some_and(same_entry) => Some(before[index].version),
                None => {
                    let rest = before.split_off(index.min(before.len()));
                    let rest = rest.into_iter().map(|old| (old.row.key().to_owned(), old));
                    later = Some(rest.collect());
                    None
                }
                Some(_) => None,
            };
            let old = old.or_else(|| {
                let old = later.as_ref()?.get(row.key())?;
                same_entry(old).then_some(old.version)
            });
            Entry {
                version: old.unwrap_or(revision),
                row,
                aside,
            }
        });
        self.rows = entries.collect();
        self.whole = Whole::of(&self.rows);
        self.work_closes = match closes {
            Some(at) => Some(fold_closes::Closing::new(&self.rows, at)),
            None => { self.work_closes.take() }.and_then(|closing| closing.follow(&self.rows)),
        };
        self.refold_side();
        self.follow_children();
        self.navigate_refold();
        self.recall_loaded();
    }

    /// Makes and drops what the cards that wait for an answer need.
    pub(super) fn keep_cards(&mut self) {
        self.keep_secret_forms();
        self.keep_mcp_sign_ins();
        self.keep_handoffs();
        self.keep_links();
    }

    pub(crate) fn aside(&self, row: &Row) -> Aside {
        let mut aside = Aside::default();
        if let Row::Answer(item) | Row::Meta { item, .. } = row {
            aside.fork = self.fork_button(item);
            aside.reply = self.reply_offered(item);
            aside.reading = self.reads_aloud().then(|| self.reading_of(&item.id));
            aside.events = self.told_events(item, None);
        }
        if let Row::Item(item) | Row::Member(item) | Row::Live { item, .. } = row {
            aside.reads = self.reads(item);
        }
        let (Row::Item(item) | Row::Member(item) | Row::Card { item, .. }) = row else {
            return aside;
        };
        aside.events = self.told_events(item, None);
        let detail = |item: &str| self.own_detail(item).cloned();
        match &item.kind {
            Kind::Secret(_) => aside.secret = self.secrets.revision(&item.id),
            Kind::McpSignIn(_) | Kind::Notice { .. } => aside.mcp = self.mcp_of(item),
            Kind::Handoff(_) => aside.handoff = self.handoff_cards.revision(&item.id),
            Kind::Link(_) => aside.link = self.link_cards.revision(&item.id),
            Kind::User { switch, .. } => {
                aside.switch = self.switched(switch.as_deref());
                aside.rewind = self.rewind_button(&item.id);
                aside.opening = self.opening_of(item);
                aside.slow = self.is_slow_to_arrive(&item.id);
            }
            Kind::Agent(_) | Kind::Wake(_) => aside.agent = self.agent_told(item),
            Kind::Plan { .. } => aside.said = self.turns.plan_said.get(&item.id).cloned(),
            Kind::Tool(_) | Kind::Reasoning { .. } if self.open.contains(&item.id) => {
                aside.details = vec![detail(&item.id)];
                aside.away = self.is_away();
                let thread = self.thread();
                aside.call = thread.map(|thread| {
                    let other = thread.origins.inherited.get(&item.id);
                    other.unwrap_or(&thread.id).clone()
                });
                aside.whole = { self.open.iter() }
                    .any(|key| key.strip_prefix(WHOLE) == Some(item.id.as_str()));
            }
            Kind::Approval(approval) if approval.waiting.pending => {
                aside.decided = self.is_decided(&approval.request);
                aside.card = { self.cards.get(&approval.request) }
                    .cloned()
                    .unwrap_or_default();
                aside.child = self.child_of(&item.id);
                if aside.card.diff {
                    aside.away = self.is_away();
                    let files = approval.files.iter();
                    aside.details = match &aside.child {
                        Some(child) => files
                            .map(|file| self.child_step(&child.thread, &file.item))
                            .collect(),
                        None => files.map(|file| detail(&file.item)).collect(),
                    };
                }
            }
            _ => {}
        }
        aside
    }

    /// "Read thread “Lanterns”", for a thread this server has (`threadReadLabel`).
    pub(in crate::app) fn reads(&self, item: &Item) -> Option<String> {
        let Kind::Tool(tool) = &item.kind else {
            return None;
        };
        let call = tool.own.as_deref()?;
        let (thread, _) = call.thread_read()?;
        let row = self.view.shell.thread(&thread)?;
        (!row.title.trim().is_empty()).then(|| call.thread_sentence(&row.title))
    }

    /// What a message changed about how the thread runs, as it is named now.
    pub(super) fn switched(&self, switch: Option<&ModelSwitch>) -> Option<model_switch::Note> {
        model_switch::note(self.catalog(), switch?)
    }

    /// How many of this thread's subagents wait for an approval.
    pub(super) fn approvals_below(&self, thread: &ThreadView) -> usize {
        let below = self.asking_subagents(thread);
        let approving = |thread: &&String| {
            let row = self.view.shell.thread(thread);
            row.is_some_and(|row| row.shown_state() == ThreadState::NeedsApproval)
        };
        below.iter().filter(approving).count()
    }

    /// The threads of this thread's subagents that wait for the user.
    fn asking_subagents(&self, thread: &ThreadView) -> HashSet<String> {
        let child = |item: &Arc<Item>| match &item.kind {
            Kind::Agent(agent) => agent.thread.clone(),
            _ => None,
        };
        let asks = |thread: &String| {
            self.view.shell.thread(thread).is_some_and(|row| {
                matches!(
                    row.shown_state(),
                    ThreadState::NeedsApproval | ThreadState::NeedsInput
                )
            })
        };
        let children = thread.items.iter().filter_map(child);
        children.filter(asks).collect()
    }

    /// What the row of a subagent says beside what is in it: one it started, or one that ended.
    pub(super) fn agent_told(&self, item: &Item) -> Option<subagent::Told> {
        match &item.kind {
            Kind::Agent(agent) => Some(self.told(agent)),
            Kind::Wake(wake) => wake.report.as_ref().map(|report| self.told(&report.agent)),
            _ => None,
        }
    }

    fn told(&self, agent: &Agent) -> subagent::Told {
        let child = agent.thread.as_deref();
        let child = child.and_then(|thread| self.view.shell.thread(thread));
        let attention = child.and_then(|child| match child.shown_state() {
            ThreadState::NeedsApproval => Some("Needs approval"),
            ThreadState::NeedsInput => Some("Needs input"),
            _ => None,
        });
        let provider = self.catalog().provider(&agent.instance);
        let model = if agent.model.is_empty() {
            String::new()
        } else {
            let name = agent_model::name(provider, &agent.model);
            let chosen = provider.zip(agent.selection.as_ref());
            let effort = chosen.and_then(|(provider, selection)| {
                agent_model::effort(provider, selection, &agent.model)
            });
            match effort {
                Some(effort) => format!("{name} {effort}"),
                None => name,
            }
        };
        // What one that has a thread of this app's was started with is that thread's, unless the
        // record says.
        let selection = agent.selection.as_ref().or_else(|| {
            let ours = child.filter(|child| child.runs_under.is_none());
            ours.map(|child| &child.selection)
        });
        let instance = selection.map_or(&agent.instance, |selection| &selection.instance_id);
        let about = agent_model::hover_model(
            self.catalog().provider(instance),
            instance,
            &agent.model,
            selection,
        );
        let places = self.thread_row().zip(child).map_or_else(Vec::new, |pair| {
            agent_model::elsewhere(place(pair.0), place(pair.1))
        });
        // A linked machine's accounts are not known here.
        let account = match agent.remote {
            Some(_) => None,
            None => agent_sign::plain(&self.catalog().list, instance).map(Account::keep),
        };
        subagent::Told {
            account,
            attention,
            model,
            title: child.map_or_else(|| agent.title.clone(), |child| title(&child.title)),
            about,
            places,
        }
    }

    /// Closes it if it is open.
    pub(crate) fn fold(&mut self, key: &str) {
        if self.open.contains(key) {
            self.toggle(key);
        }
    }

    /// Opens or closes a fold or a tool call.
    pub fn toggle(&mut self, key: &str) {
        // What the press opens or closes moves the rows by itself.
        self.work_closes = None;
        let open = !self.open.remove(key);
        if open {
            self.open.insert(key.to_owned());
        }
        let is_step = |entry: &Entry| {
            entry.row.key() == key
                && matches!(&entry.row, Row::Item(item) | Row::Member(item)
                    if matches!(item.kind, Kind::Tool(_) | Kind::Reasoning { .. }))
        };
        if self.rows.iter().any(is_step) {
            let item = key.to_owned();
            self.act_details(item, open);
        }
        self.refold();
        // A tool's row is the same row, drawn in another way.
        let version = self.revision;
        if let Some(entry) = { self.rows.iter_mut() }.find(|entry| entry.row.key() == key) {
            entry.version = version;
        }
    }

    /// True when it asked for them.
    pub fn load_older(&mut self) -> bool {
        let older = self.thread().map(|thread| thread.older);
        let asks = matches!(older, Some(Older::More | Older::Failed));
        if asks {
            match self.selected.clone() {
                Some(thread) if !self.is_front() => self.act(Action::LoadOlderOf(thread)),
                _ => self.act(Action::LoadOlder),
            }
        }
        asks
    }
}
