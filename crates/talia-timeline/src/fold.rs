//! Finished work that a client lets the server fold away: the first row of a
//! long run of work stands for all of it and says how to open it
//! (`threadHistoryPaging.ts`, `planDeferredWorkGroups`).

mod facts;
mod replies;
pub(crate) mod window;

use std::collections::{HashMap, HashSet};

use talia_contracts::{
    OrchestrationV2RunStatus as RunStatus, OrchestrationV2TurnItemAssistantMessagePhase as Phase,
    OrchestrationV2TurnItemNotificationDeferredWork as DeferredWorkRecord,
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2UserMessageInputIntent as Intent,
    TrimmedNonEmptyString, lit,
};

use crate::error::{Result, invalid};
use crate::paging::Cursor;
use crate::policy;
pub(crate) use facts::{Facts, FactsOf, ReplyFacts, latest_started_run, reply_facts, tool_facts};
use replies::Entry;

/// What a folded row says of the rows behind it.
pub type DeferredWork = DeferredWorkRecord;

/// Whether anything is folded at all. `false` answers every request as if the
/// client had not asked: whole, and `view=work` as an ordinary page.
pub const FOLDING: bool = true;

/// The tests of folds pass without looking when nothing folds, and this one says
/// so. Whoever turns folding off changes it too.
#[cfg(test)]
#[test]
fn folding_is_on() {
    assert!(
        std::hint::black_box(FOLDING),
        "nothing folds, and most tests of folds say nothing"
    );
}

/// How much a client lets the server fold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fold {
    /// Commands, thoughts, changes and other tool calls.
    Work,
    /// Also the replies, settled subagents and checkpoints between them.
    Turns,
}

impl Fold {
    /// What `deferWork` and `deferTurns` (or the subscription's
    /// `acceptDeferredWork` and `acceptDeferredTurns`) come to.
    pub fn asked(work: bool, turns: bool) -> Option<Self> {
        match (FOLDING && work, turns) {
            (false, _) => None,
            (true, false) => Some(Self::Work),
            (true, true) => Some(Self::Turns),
        }
    }
}

/// How a history page treats folded work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Work {
    #[default]
    Whole,
    Folded(Fold),
    /// The page is of the rows behind one fold.
    Opened,
}

impl Work {
    /// `opens` is `view=work`; a conversation folds no turns.
    pub fn asked(opens: bool, conversation: bool, work: bool, turns: bool) -> Self {
        if FOLDING && opens {
            return Self::Opened;
        }
        Fold::asked(work, turns && !conversation).map_or(Self::Whole, Self::Folded)
    }
}

/// The kinds of rows that the rules tell apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Command,
    DynamicTool,
    Reasoning,
    /// `file_change`, `file_search` and `web_search`.
    OtherWork,
    User,
    Assistant,
    Subagent,
    Checkpoint,
    /// `run_interrupt_request` and `run_interrupt_result`.
    Stop,
    Error,
    UserInput,
    /// The other cards that wait for a person.
    Pause,
    /// `system_notice` and `todo_list`.
    Silent,
    Other,
}

/// `DEFERRED_WORK_ITEM_TYPES`, as a list of SQL.
pub(crate) const WORK_TYPES: &str = "('command_execution', 'reasoning', 'file_change', \
     'file_search', 'web_search', 'dynamic_tool')";

impl Kind {
    fn of(kind: &str) -> Self {
        match kind {
            "command_execution" => Self::Command,
            "dynamic_tool" => Self::DynamicTool,
            "reasoning" => Self::Reasoning,
            "file_change" | "file_search" | "web_search" => Self::OtherWork,
            "user_message" => Self::User,
            "assistant_message" => Self::Assistant,
            "subagent" => Self::Subagent,
            "checkpoint" => Self::Checkpoint,
            "run_interrupt_request" | "run_interrupt_result" => Self::Stop,
            "error" => Self::Error,
            "user_input_request" => Self::UserInput,
            "approval_request" | "secret_request" | "link_request" | "feedback_request"
            | "handoff_request" => Self::Pause,
            "system_notice" | "todo_list" => Self::Silent,
            _ => Self::Other,
        }
    }

    fn is_work(self) -> bool {
        matches!(
            self,
            Self::Command | Self::DynamicTool | Self::Reasoning | Self::OtherWork
        )
    }
}

/// One row as the rules see it.
#[derive(Clone, Debug)]
pub(crate) struct Row<'a> {
    pub thread: &'a str,
    pub id: &'a str,
    pub ordinal: u64,
    pub run: Option<&'a str>,
    pub message: Option<&'a str>,
    pub intent: Option<Intent>,
    pub facts: &'a Facts,
    /// `facts.run_status`, or what it is taken for.
    pub run_status: Option<RunStatus>,
    /// Read only of the runs whose replies are looked at.
    pub reply: Option<&'a ReplyFacts>,
}

/// A run, in the thread it belongs to.
pub(crate) type RunKey<'a> = (&'a str, &'a str);

impl<'a> Row<'a> {
    pub fn run_key(&self) -> Option<RunKey<'a>> {
        self.run.map(|run| (self.thread, run))
    }

    fn superseded(&self) -> bool {
        self.facts
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.superseded)
    }

    fn attempt(&self) -> Option<&'a str> {
        self.facts.attempt.as_ref().map(|attempt| &*attempt.id)
    }

    /// `isDeferrableWorkItem`
    pub fn is_finished_work(&self) -> bool {
        self.facts.status == ItemStatus::Completed
            && !self.facts.persistent_output
            && self.facts.kind.is_work()
    }

    /// `isFoldableWorkItem`: folds when its run is not blocked and its group
    /// is large enough.
    pub fn is_foldable_work(&self) -> bool {
        self.run.is_some()
            && (self.run_status == Some(RunStatus::Completed) || self.superseded())
            && self.is_finished_work()
    }

    /// `isFoldableTurnItemCandidate`
    pub fn is_foldable_beside_work(&self) -> bool {
        self.run.is_some()
            && self.run_status == Some(RunStatus::Completed)
            && !self.superseded()
            && matches!(
                self.facts.kind,
                Kind::Assistant | Kind::Subagent | Kind::Checkpoint
            )
    }

    fn is_terminal(&self) -> bool {
        matches!(
            self.facts.status,
            ItemStatus::Completed
                | ItemStatus::Failed
                | ItemStatus::Cancelled
                | ItemStatus::Interrupted
        )
    }

    fn text(&self) -> &'a str {
        self.reply
            .and_then(|reply| reply.text.as_deref())
            .unwrap_or_default()
    }

    fn asks(&self, what: impl Fn(&ReplyFacts) -> bool) -> bool {
        self.reply.is_some_and(what)
    }

    /// Whether a reply says nothing (`isBlankSettledAssistantItem`).
    fn is_blank_reply(&self) -> bool {
        self.facts.kind == Kind::Assistant
            && !self.asks(|reply| reply.streaming || reply.attachments)
            && talia_prims::js::trim(self.text()).is_empty()
    }

    /// `isWithdrawnAssistantItem`
    fn is_withdrawn_reply(&self) -> bool {
        self.facts.kind == Kind::Assistant
            && self.facts.status == ItemStatus::Cancelled
            && self.text().is_empty()
            && !self.asks(|reply| reply.attachments)
    }

    /// `rowToTurnFoldReplyEntry`
    fn entry(&self) -> Option<Entry<'a>> {
        let tool = |unread| Entry::Work {
            tool: self.reply.and_then(|reply| reply.tool.as_deref()),
            unread,
        };
        match self.facts.kind {
            Kind::Command | Kind::DynamicTool if self.asks(|reply| reply.unread) => {
                Some(tool(true))
            }
            Kind::User => matches!(
                self.intent,
                Some(Intent::Steer | Intent::PromotedQueuedToSteer)
            )
            .then_some(Entry::Steer),
            Kind::Assistant if self.is_withdrawn_reply() || self.is_blank_reply() => None,
            Kind::Assistant => Some(Entry::Assistant {
                text: self.text(),
                phase: self.reply.and_then(|reply| reply.phase),
                asynchronous: self.asks(|reply| reply.asynchronous),
            }),
            Kind::Checkpoint | Kind::Silent => None,
            _ if self.asks(|reply| reply.prepares_workspace) => None,
            Kind::UserInput if self.asks(|reply| reply.answered) => Some(Entry::QuestionAnswer),
            Kind::UserInput | Kind::Pause => Some(Entry::InteractivePause),
            Kind::Reasoning => Some(Entry::Reasoning),
            Kind::DynamicTool => Some(tool(false)),
            _ => Some(Entry::Work {
                tool: None,
                unread: false,
            }),
        }
    }
}

/// The runs that a stop or a failure keeps open (`blockedTurnFoldRunIds`).
pub(crate) fn blocked_runs<'a>(rows: &[Row<'a>]) -> HashSet<&'a str> {
    rows.iter()
        .filter(|row| match row.facts.kind {
            Kind::Stop => row.facts.status != ItemStatus::Cancelled,
            Kind::Error => row.facts.status == ItemStatus::Failed && !row.facts.has_parent,
            _ => false,
        })
        .filter_map(|row| row.run)
        .collect()
}

/// What the rules find in the rows of one completed run.
#[derive(Default)]
struct RunReplies {
    streams: bool,
    has_live_subagent: bool,
    /// The last reply, as an index into all rows.
    last_reply: Option<usize>,
    kept: HashSet<usize>,
}

/// `computeCompletedRunTurnFoldInfo`, of the rows of one run.
fn run_replies(rows: &[Row<'_>], run: &[usize], unread: &mut dyn FnMut(usize)) -> RunReplies {
    let mut found = RunReplies::default();
    let mut has_async_reply = false;
    let mut last_blank = None;
    let mut entries = Vec::new();
    // The row of each entry.
    let mut places = Vec::new();
    for &at in run {
        let row = &rows[at];
        if row.facts.kind == Kind::Assistant {
            found.streams |= row.asks(|reply| reply.streaming);
            if row.asks(|reply| reply.phase == Some(Phase::FinalAnswer)) {
                found.kept.insert(at);
            }
            if !row.is_withdrawn_reply() {
                if row.asks(|reply| reply.asynchronous) {
                    has_async_reply |= !row.is_blank_reply();
                } else {
                    last_blank = Some(at);
                }
            }
        } else if row.facts.kind == Kind::Subagent && !row.is_terminal() {
            found.has_live_subagent = true;
        }
        if let Some(entry) = row.entry() {
            entries.push(entry);
            places.push(at);
        }
    }
    found.last_reply = replies::terminal(&entries)
        .map(|entry| places[entry])
        .or(last_blank.filter(|_| !has_async_reply));
    let mut unread = |entry: usize| unread(places[entry]);
    let kept = replies::retained(&entries, &mut unread);
    let answers = replies::steer_answers(&entries, &mut unread);
    found
        .kept
        .extend(kept.into_iter().chain(answers).map(|entry| places[entry]));
    found.kept.extend(found.last_reply);
    found
}

/// Which subagents fold with their turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Subagents {
    /// Settled ones, those of the newest run aside.
    #[default]
    Settled,
    /// As a cursor says that its fold was made.
    Included,
    Excluded,
}

#[derive(Clone, Debug)]
pub(crate) struct Options<'a> {
    /// Work of up to this many rows stays.
    pub limit: usize,
    pub fold: Fold,
    pub latest_run: Option<&'a str>,
    pub subagents: Subagents,
    /// The runs whose turns fold, where not every one is known well enough.
    pub runs: Option<HashSet<RunKey<'a>>>,
}

impl Options<'_> {
    pub fn new(fold: Fold) -> Self {
        Self {
            limit: policy::INLINE_WORK_ITEM_LIMIT as usize,
            fold,
            latest_run: None,
            subagents: Subagents::Settled,
            runs: None,
        }
    }
}

/// Rows that fold into the first of them.
#[derive(Clone, Debug)]
pub(crate) struct Group {
    /// Indexes of the planned rows, oldest first.
    pub rows: Vec<usize>,
    /// Not only of work.
    pub turn: bool,
    pub subagents: bool,
}

/// Rows of one run between two user messages and of one attempt fold together.
type GroupKey<'a> = (RunKey<'a>, usize, Option<&'a str>);

/// Values by a key, in the order the keys came.
struct Grouped<K, V> {
    at: HashMap<K, usize>,
    groups: Vec<V>,
}

impl<K: std::hash::Hash + Eq, V: Default> Grouped<K, V> {
    fn new() -> Self {
        Self {
            at: HashMap::new(),
            groups: Vec::new(),
        }
    }

    fn of(&mut self, key: K) -> &mut V {
        let next = self.groups.len();
        let at = *self.at.entry(key).or_insert(next);
        if at == next {
            self.groups.push(V::default());
        }
        &mut self.groups[at]
    }
}

/// Groups the rows that `takes` accepts, each group from its first work row on.
fn grouped<'a>(
    rows: &[Row<'a>],
    limit: usize,
    mut takes: impl FnMut(usize, &Row<'a>) -> bool,
) -> Vec<Vec<usize>> {
    let blocked = blocked_runs(rows);
    let mut segments: HashMap<RunKey<'a>, usize> = HashMap::new();
    let mut groups: Grouped<GroupKey<'a>, Vec<usize>> = Grouped::new();
    for (at, row) in rows.iter().enumerate() {
        let Some((thread, run)) = row.run_key() else {
            continue;
        };
        let segment = segments.entry((thread, run)).or_default();
        if row.facts.kind == Kind::User {
            *segment += 1;
        }
        if blocked.contains(run) || !takes(at, row) {
            continue;
        }
        let key = ((thread, run), *segment, row.attempt());
        groups.of(key).push(at);
    }
    let whole = groups.groups.into_iter().filter_map(|mut group| {
        // A client finds a fold on a work row alone, and opens it from there up.
        let anchor = group.iter().position(|at| rows[*at].is_foldable_work())?;
        group.drain(..anchor);
        (group.len() > limit).then_some(group)
    });
    whole.collect()
}

/// `planDeferredWorkGroups`. `unread` hears of each row whose unread details
/// could change the plan.
pub(crate) fn plan(
    rows: &[Row<'_>],
    options: &Options<'_>,
    unread: &mut dyn FnMut(usize),
) -> Vec<Group> {
    let turns = options.fold == Fold::Turns;
    let mut replies: HashMap<RunKey<'_>, RunReplies> = HashMap::new();
    if turns {
        let blocked = blocked_runs(rows);
        let mut of_run: HashMap<RunKey<'_>, Vec<usize>> = HashMap::new();
        for (at, row) in rows.iter().enumerate() {
            if let Some(key) = row.run_key()
                && row.run_status == Some(RunStatus::Completed)
                && !blocked.contains(key.1)
                && options.runs.as_ref().is_none_or(|runs| runs.contains(&key))
            {
                of_run.entry(key).or_default().push(at);
            }
        }
        for (key, run) in of_run {
            replies.insert(key, run_replies(rows, &run, unread));
        }
    }
    let folds_beside_work = |at: usize, row: &Row<'_>| {
        if row.superseded() {
            return false;
        }
        let Some(found) = row.run_key().and_then(|key| replies.get(&key)) else {
            return false;
        };
        if row.run_status != Some(RunStatus::Completed)
            || found.streams
            || found.last_reply.is_some_and(|last| at >= last)
        {
            return false;
        }
        match row.facts.kind {
            Kind::Assistant => {
                row.facts.status == ItemStatus::Completed
                    && !row.asks(|reply| reply.streaming || reply.asynchronous || reply.attachments)
                    && !found.kept.contains(&at)
            }
            Kind::Subagent => {
                let workflow = row.asks(|reply| reply.workflow);
                match options.subagents {
                    Subagents::Excluded => false,
                    Subagents::Included => !workflow,
                    Subagents::Settled => {
                        !found.has_live_subagent
                            && row.is_terminal()
                            && !workflow
                            && (options.latest_run.is_none() || row.run != options.latest_run)
                    }
                }
            }
            Kind::Checkpoint => found.last_reply.is_some(),
            _ => false,
        }
    };
    let groups = grouped(rows, options.limit, |at, row| {
        row.is_foldable_work() || (turns && folds_beside_work(at, row))
    });
    let groups = groups.into_iter().map(|group| Group {
        turn: group.iter().any(|at| !rows[*at].is_finished_work()),
        subagents: group
            .iter()
            .any(|at| rows[*at].facts.kind == Kind::Subagent),
        rows: group,
    });
    groups.collect()
}

/// What the row that stands for a fold says.
pub(crate) fn deferred_work(
    last: &Row<'_>,
    count: usize,
    turn: Option<bool>,
    hides_turn_content: bool,
) -> Result<DeferredWork> {
    let cursor = Cursor {
        snapshot_sequence: 0,
        source_thread_id: last.thread.to_owned(),
        source_item_id: last.id.to_owned(),
        position: last.ordinal,
        ordinal: None,
        inclusive: true,
        deferred_turn: turn.is_some(),
        deferred_subagents: turn,
    };
    Ok(DeferredWork {
        cursor: TrimmedNonEmptyString::new(cursor.encode()).map_err(invalid)?,
        item_count: count as u64,
        last_ordinal: last.ordinal,
        deferred_turn: hides_turn_content.then_some(lit::True),
    })
}

/// Which rows a page leaves out, and what stands for them.
#[derive(Debug, Default)]
pub(crate) struct Folded {
    pub omitted: HashSet<usize>,
    pub anchors: HashMap<usize, DeferredWork>,
}

/// `deferWorkHistoryRows`, of the groups that were planned. The row that
/// `retain` names stays in sight.
pub(crate) fn fold(
    rows: &[Row<'_>],
    groups: Vec<Group>,
    fold: Fold,
    retain: Option<&str>,
) -> Result<Folded> {
    let mut folded = Folded::default();
    for group in groups {
        let (Some(&anchor), Some(&last)) = (group.rows.first(), group.rows.last()) else {
            continue;
        };
        let mut hides_turn_content = false;
        for &at in &group.rows[1..] {
            if is_named(&rows[at], retain) {
                continue;
            }
            folded.omitted.insert(at);
            hides_turn_content |= matches!(rows[at].facts.kind, Kind::Assistant | Kind::Subagent);
        }
        let turn = group.turn.then_some(group.subagents);
        let work = deferred_work(
            &rows[last],
            group.rows.len(),
            turn,
            fold == Fold::Turns && hides_turn_content,
        )?;
        folded.anchors.insert(anchor, work);
    }
    Ok(folded)
}

/// Whether a client asked for this row, by its id or its message's.
pub(crate) fn is_named(row: &Row<'_>, name: Option<&str>) -> bool {
    name.is_some_and(|name| row.id == name || row.message == Some(name))
}

/// The groups that could fold, by columns alone: for each, its rows.
pub(crate) fn candidate_groups(rows: &[Row<'_>], limit: usize) -> Vec<Vec<usize>> {
    grouped(rows, limit, |_, row| {
        row.is_foldable_work() || row.is_foldable_beside_work()
    })
}
