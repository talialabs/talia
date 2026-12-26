//! The list of threads by what they need: which section a thread is in, the order of each section
//! and of the sections, the mark of a row and what its second line says. Rules only; nothing here
//! draws, and the time is given. The other list, by the user's own order, is [`super::across`].
//!
//! The rules are those of the `refurnish` fork of the web app at `121103fdb0` (`partitionThreadList`,
//! `useSidebarInbox` in `Sidebar.tsx`, `Sidebar.logic.ts`, `resolveInboxReason` in
//! `SidebarThreadRow.tsx`, `unreadExpiry.ts`); `tests/upstream/inbox.mjs` records what they answer.
//!
//! The rows are those of views that were asked to look ([`super::ShellFold::observe`]) and to wake
//! what is due ([`super::ShellView::wake`]) at the same time that is given here. So a thread that
//! only just stopped is still among the working ones, by the one wait there is (`returns.rs`).

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::across::Placed;
use super::{Section as Shelf, ThreadRow};
use crate::glance::{self, Link, Mark as Word};
use crate::pull_code::order::collate;
use crate::requests::Waiting;
use crate::secret;
use crate::thread::{Item, Kind as ItemKind};
use crate::thread_groups::{Group, sort_pinned, together};
use crate::time::Millis;

/// After this long without use, what is unread stops asking to be seen (`UNREAD_EXPIRY_GAP_MS`).
pub const EXPIRY_GAP: Millis = 6 * 60 * 60 * 1_000;
/// Use is written down at most this often (`ACTIVITY_WRITE_INTERVAL_MS`).
const USE_WRITTEN_EVERY: Millis = 60 * 1_000;
/// The longest a line taken from an error or a request is, in UTF-16 units.
const LINE_MAX: usize = 160;

/// How this device was last used, and what is no longer lifted because of it. A device's own: the
/// threads stay unread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Expiry {
    pub last_used: Millis,
    /// Results up to this moment are not lifted.
    pub before: Millis,
}

impl Expiry {
    /// The app is used at `now` (a press, a key, the window in front). What to keep from then on;
    /// none where what is kept stands (`noteUnreadExpiryActivity`).
    #[must_use]
    pub fn used(kept: Option<Self>, now: Millis) -> Option<Self> {
        let Some(kept) = kept else {
            return Some(Self {
                last_used: now,
                before: 0,
            });
        };
        let unused = now - kept.last_used;
        if unused >= EXPIRY_GAP {
            return Some(Self {
                last_used: now,
                before: now,
            });
        }
        (unused >= USE_WRITTEN_EVERY).then_some(Self {
            last_used: now,
            ..kept
        })
    }
}

/// How the list is cut up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    /// By sections. `working`: with one of its own for what works; without, that is in Idle.
    Sections { working: bool },
    /// By project folders: they take the place of the groups, Needs you, Idle and Working.
    Folders,
}

/// Where a thread is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Pinned,
    Group,
    NeedsYou,
    Idle,
    /// The threads that are in folders, in the order each folder has its own.
    Folders,
    Drafts,
    Working,
    Snoozed,
    Settled,
}

/// Why a thread is lifted out of Idle (`SidebarLift`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Lift {
    /// It waits for the user, or failed.
    Needs,
    /// It has a result that the user has not seen, or woke.
    Unread,
}

/// Whether the row's status is one that waits for the user (`INBOX_ATTENTION_STATUSES`), or a plan
/// is ready.
fn needs(row: &ThreadRow, word: Option<Word>) -> bool {
    match word {
        Some(
            Word::Approval
            | Word::Input
            | Word::NeedsYou
            | Word::Request
            | Word::Failed
            | Word::Limited,
        ) => true,
        word => is_ready(word) && row.plan_mode && row.glance.plan,
    }
}

/// Nothing goes on in it and nothing is asked: the status is `ready`.
fn is_ready(word: Option<Word>) -> bool {
    matches!(word, None | Some(Word::Woke | Word::Done))
}

/// When its latest run ended.
fn ended(row: &ThreadRow) -> Option<Millis> {
    row.facts.completed_at().filter(|_| row.facts.has_run())
}

/// Since when it is back from a snooze that the user has not seen it after.
fn woke(row: &ThreadRow, now: Millis) -> Option<Millis> {
    let at = { row.facts.woke_at(row.asking.is_some(), now) }
        // One that woke here before its server knew of the snooze, or one of a picture.
        .or_else(|| glance::woke(row).then_some(row.at))?;
    let seen = row.facts.visited_at().is_some_and(|seen| seen >= at);
    (!row.settled && !seen).then_some(at)
}

/// Since when there is something unread, unless that has expired. Marked as unread by hand it never
/// does: that sets the visit to just before the end of the run (`isMarkedUnread`).
fn unread(row: &ThreadRow, word: Option<Word>, before: Millis, now: Millis) -> Option<Millis> {
    let by_hand = row.facts.visited_at().zip(ended(row));
    let by_hand = by_hand.is_some_and(|(seen, ended)| seen == ended - 1);
    let done = || {
        let unseen = row.glance.is_unseen() || word == Some(Word::Done);
        (unseen && is_ready(word)).then(|| ended(row).unwrap_or(row.at))
    };
    let at = woke(row, now).or_else(done)?;
    (by_hand || at > before).then_some(at)
}

/// Why the thread is lifted and since when, if it is (`resolveSidebarLift`). `before` is
/// [`Expiry::before`].
#[must_use]
pub fn lift(row: &ThreadRow, before: Millis, now: Millis) -> Option<(Lift, Millis)> {
    let word = glance::shown(row, None).mark;
    if needs(row, word) {
        let own = row.facts.request().and_then(|(_, at)| at);
        let below = || {
            let newest = row.newest_ask.as_ref().filter(|_| row.asking.is_some());
            newest.and_then(|newest| newest.at)
        };
        let since = own
            .or_else(below)
            .or_else(|| row.facts.asked_at())
            .or_else(|| ended(row))
            .or_else(|| row.facts.updated_at());
        return Some((Lift::Needs, since.unwrap_or(row.at)));
    }
    unread(row, word, before, now).map(|at| (Lift::Unread, at))
}

/// Whether a workflow's step has a row while it waits for the user. The fork shows none, so that
/// nothing in its list says that the step asks. The one place that decides it for this list.
pub const WAITING_STEPS: bool = true;

/// Whether the thread has a row. One that another machine delegated is shown where it was asked
/// for, and has a row only while it waits for the user (`listsOwnSidebarRow`).
#[must_use]
pub fn has_row(row: &ThreadRow) -> bool {
    has_row_with(row, WAITING_STEPS)
}

/// [`has_row`], with waiting steps or without.
#[must_use]
pub fn has_row_with(row: &ThreadRow, waiting_steps: bool) -> bool {
    // Of what the lists do not show, only a waiting step is in a section.
    if row.section == Shelf::Unlisted || !row.listed && !waiting_steps {
        return false;
    }
    !row.delegated
        || matches!(
            glance::shown(row, None).mark,
            Some(Word::Approval | Word::Input | Word::NeedsYou)
        )
}

/// The section a thread is in; the first that fits. `grouped`: it is in a group, on a server that
/// has groups switched on.
///
/// With folders a pinned thread takes the rest of its group along to Pinned, which one row does not
/// tell: [`sections`] sees to that.
#[must_use]
pub fn section_of(row: &ThreadRow, grouped: bool, list: List, before: Millis, now: Millis) -> Kind {
    let works = || row.section == Shelf::Working || row.glance.runs && row.asking.is_none();
    if row.section == Shelf::Snoozed {
        return Kind::Snoozed;
    }
    if row.settled {
        return Kind::Settled;
    }
    match list {
        List::Folders if row.pinned => Kind::Pinned,
        List::Folders => Kind::Folders,
        List::Sections { .. } if grouped => Kind::Group,
        List::Sections { .. } if row.pinned => Kind::Pinned,
        List::Sections { working: true } if works() => Kind::Working,
        List::Sections { .. } if lift(row, before, now).is_some() => Kind::NeedsYou,
        List::Sections { .. } => Kind::Idle,
    }
}

/// A group with its threads: those that need the user, then the pinned, then by activity.
#[derive(Clone, Debug)]
pub struct Gathered<'a> {
    pub group: &'a Group,
    pub rows: Vec<Placed<'a>>,
}

/// A section that is there.
#[derive(Clone, Debug)]
pub struct Section<'a> {
    pub kind: Kind,
    /// Of Pinned, the pinned groups, which stand above its rows; of [`Kind::Group`], the one it is.
    pub groups: Vec<Gathered<'a>>,
    pub rows: Vec<Placed<'a>>,
}

/// What the list is made with, besides its threads.
#[derive(Clone, Copy, Debug)]
pub struct How<'a> {
    pub list: List,
    /// The groups that the user pinned, in their order. A device's own.
    pub pinned_groups: &'a [String],
    /// [`Expiry::before`].
    pub before: Millis,
    /// Something is written in a new thread. The drafts are not threads yet, so their section comes
    /// back without rows.
    pub drafts: bool,
    /// A server has settled threads that it has not sent.
    pub older_settled: bool,
    pub now: Millis,
}

/// The sections that are there, from the top, each with its threads in order. `visible` are the
/// threads of every server that is not hidden, as [`super::across::merged`] puts them together;
/// `group` is a row's group, none where its server has groups switched off.
#[must_use]
pub fn sections<'a>(
    visible: &[Placed<'a>],
    group: impl Fn(&Placed<'a>) -> Option<&'a str>,
    how: &How<'_>,
) -> Vec<Section<'a>> {
    let mut parts: HashMap<Kind, Vec<Placed<'a>>> = HashMap::new();
    for it in visible.iter().filter(|it| has_row(it.row)) {
        let kind = section_of(it.row, group(it).is_some(), how.list, how.before, how.now);
        parts.entry(kind).or_default().push(*it);
    }
    if how.list == (List::Sections { working: false }) {
        // What works came after the others: of two with one time, the user's order decides.
        for kind in [Kind::NeedsYou, Kind::Idle, Kind::Group] {
            if let Some(rows) = parts.get_mut(&kind) {
                rows.sort_by(|a, b| {
                    let key = |it: &Placed<'a>| (&it.row.made_sort, it.row.id.as_str(), it.server);
                    key(a).cmp(&key(b))
                });
            }
        }
    }
    let mut of = |kind| parts.remove(&kind).unwrap_or_default();

    let mut pinned = of(Kind::Pinned);
    let mut folders = of(Kind::Folders);
    if how.list == List::Folders {
        let held: HashSet<&str> = pinned.iter().filter_map(&group).collect();
        let (with, rest): (Vec<_>, Vec<_>) =
            { folders.into_iter() }.partition(|it| group(it).is_some_and(|id| held.contains(id)));
        pinned.extend(with);
        folders = rest;
    }
    sort_pinned(&mut pinned, &group);
    let pinned = together(pinned, &group, false);
    by_send(&mut folders);

    let mut gathered: Vec<Gathered<'a>> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for it in of(Kind::Group) {
        let member = it.row.group.as_deref();
        let Some((id, member)) = group(&it).zip(member) else {
            continue;
        };
        let place = *at.entry(id).or_insert_with(|| {
            gathered.push(Gathered {
                group: &member.group,
                rows: Vec::new(),
            });
            gathered.len() - 1
        });
        gathered[place].rows.push(it);
    }
    for one in &mut gathered {
        one.rows = in_group(std::mem::take(&mut one.rows), &group, how);
        // Threads can carry one group under two names; the first says it.
        let first = one.rows.first().and_then(|it| it.row.group.as_deref());
        if let Some(first) = first {
            one.group = &first.group;
        }
    }
    let rank = |one: &Gathered<'_>| how.pinned_groups.iter().position(|id| *id == one.group.id);
    let (mut held, mut groups): (Vec<_>, Vec<_>) =
        gathered.into_iter().partition(|one| rank(one).is_some());
    held.sort_by_key(rank);
    groups.sort_by(|a, b| {
        collate(&padded(&a.group.name), &padded(&b.group.name))
            .then_with(|| a.group.id.cmp(&b.group.id))
    });

    let mut lifted: Vec<_> = { of(Kind::NeedsYou).into_iter() }
        .filter_map(|it| Some((lift(it.row, how.before, how.now)?, it)))
        .collect();
    lifted.sort_by_key(|((why, at), _)| (*why, Reverse(*at)));
    let mut idle = of(Kind::Idle);
    idle.sort_by_key(|it| Reverse(it.row.stirred));
    let mut working = of(Kind::Working);
    by_send(&mut working);
    // Both come in their order; the groups of the snoozed stand above the others. Those of the
    // settled are gathered by who draws a page of them.
    let snoozed = together(of(Kind::Snoozed), &group, true);
    let settled = of(Kind::Settled);

    let section = |kind, groups: Vec<Gathered<'a>>, rows: Vec<Placed<'a>>| {
        let there = match kind {
            Kind::Drafts => how.drafts,
            Kind::Settled => how.older_settled || !rows.is_empty(),
            _ => !groups.is_empty() || !rows.is_empty(),
        };
        there.then_some(Section { kind, groups, rows })
    };
    let mut found = vec![section(Kind::Pinned, held, pinned)];
    found.extend({ groups.into_iter() }.map(|one| section(Kind::Group, vec![one], Vec::new())));
    let needs = lifted.into_iter().map(|(_, it)| it).collect();
    found.extend([
        section(Kind::NeedsYou, Vec::new(), needs),
        section(Kind::Idle, Vec::new(), idle),
        section(Kind::Folders, Vec::new(), folders),
        section(Kind::Drafts, Vec::new(), Vec::new()),
        section(Kind::Working, Vec::new(), working),
        section(Kind::Snoozed, Vec::new(), snoozed),
        section(Kind::Settled, Vec::new(), settled),
    ]);
    found.into_iter().flatten().collect()
}

/// The threads of one group (`arrangeSidebarGroups`). What is merely unread stays where it is.
fn in_group<'a>(
    rows: Vec<Placed<'a>>,
    group: &impl Fn(&Placed<'a>) -> Option<&'a str>,
    how: &How<'_>,
) -> Vec<Placed<'a>> {
    let mut asks = Vec::new();
    let mut pinned = Vec::new();
    let mut rest = Vec::new();
    for it in rows {
        match lift(it.row, how.before, how.now) {
            Some((Lift::Needs, at)) => asks.push((at, it)),
            _ if it.row.pinned => pinned.push(it),
            _ => rest.push(it),
        }
    }
    asks.sort_by_key(|(at, _)| Reverse(*at));
    sort_pinned(&mut pinned, group);
    rest.sort_by_key(|it| Reverse(it.row.stirred));
    { asks.into_iter().map(|(_, it)| it) }
        .chain(pinned)
        .chain(rest)
        .collect()
}

/// `sortWorkingThreadsBySend`.
fn by_send(rows: &mut [Placed<'_>]) {
    rows.sort_by(|a, b| {
        { b.row.sent.cmp(&a.row.sent) }
            .then_with(|| collate(&a.row.id, &b.row.id))
            .then_with(|| collate(a.server, b.server))
    });
}

/// A name whose numbers are of one length, so that they are compared as numbers.
fn padded(name: &str) -> String {
    const WIDTH: usize = crate::thread_groups::NAME_MAX;
    let mut padded = String::new();
    let mut digits = String::new();
    for sign in name.chars().chain(['\0']) {
        if sign.is_ascii_digit() {
            digits.push(sign);
            continue;
        }
        if !digits.is_empty() {
            padded.push_str(&format!("{digits:0>WIDTH$}"));
            digits.clear();
        }
        if sign != '\0' {
            padded.push(sign);
        }
    }
    padded
}

/// The groups that count as pinned on a device that has not kept any: those of two threads or more
/// that are all pinned, in the order of their pins (`initialPinnedGroupIds`). To be kept once every
/// server has sent its list.
#[must_use]
pub fn first_pinned_groups<'a>(
    visible: &[Placed<'a>],
    group: impl Fn(&Placed<'a>) -> Option<&'a str>,
) -> Vec<String> {
    let live = { visible.iter() }.filter(|it| it.row.section != Shelf::Snoozed && !it.row.settled);
    let mut pins: Vec<Placed<'a>> = Vec::new();
    // How many threads each has, and how many of them are pinned.
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for it in live {
        if let Some(id) = group(it) {
            let count = counts.entry(id).or_default();
            count.0 += 1;
            count.1 += usize::from(it.row.pinned);
        }
        if it.row.pinned {
            pins.push(*it);
        }
    }
    sort_pinned(&mut pins, &group);
    let mut found: Vec<String> = Vec::new();
    for id in pins.iter().filter_map(&group) {
        let whole = { counts.get(id) }.is_some_and(|(all, pinned)| *all > 1 && all == pinned);
        if whole && !found.iter().any(|known| known == id) {
            found.push(id.to_owned());
        }
    }
    found
}

/// The sign before a row's title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// The dots.
    Needs,
    Failed,
    Unread,
    /// The rings: at work, and one that waits or is being connected to for the first time.
    Working,
    Waiting,
    /// The server is not reached.
    NoWifi,
}

/// The word of the row's status, and the mark that goes with it.
fn marked(
    row: &ThreadRow,
    link: Option<Link>,
    before: Millis,
    now: Millis,
) -> (Option<Word>, Option<Mark>) {
    let word = glance::shown(row, link).mark;
    let mark = if row.pending {
        // What the user did to it is not sent yet, and says so in its corner.
        None
    } else if word == Some(Word::Failed) {
        Some(Mark::Failed)
    } else if needs(row, word) {
        Some(Mark::Needs)
    } else if unread(row, word, before, now).is_some() {
        Some(Mark::Unread)
    } else {
        match word {
            Some(Word::Reconnecting | Word::Offline) => Some(Mark::NoWifi),
            Some(Word::SettingUp | Word::Goal | Word::Working) => Some(Mark::Working),
            Some(Word::Waiting | Word::Connecting | Word::Unapproved) => Some(Mark::Waiting),
            _ => None,
        }
    };
    (word, mark)
}

/// The mark of a row, while its server is reached as `link` says.
#[must_use]
pub fn mark(row: &ThreadRow, link: Option<Link>, before: Millis, now: Millis) -> Option<Mark> {
    marked(row, link, before, now).1
}

/// What the age of a row that rests counts from: of a settled one, when it was settled
/// (`resolveSettledThreadTimestamp`).
#[must_use]
pub fn rested_at(row: &ThreadRow) -> Millis {
    if row.section == Shelf::Settled && !row.pinned {
        row.order
    } else {
        row.at
    }
}

/// What stands at the end of a row's title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock {
    /// What the user did to it is not sent yet.
    Pending,
    /// For how long it works or waits; nothing where that is not known.
    For(Option<Millis>),
    /// How old the newest thing in it is.
    Age,
}

/// What the end of a row's title says. A lost connection changes only the mark.
#[must_use]
pub fn clock(row: &ThreadRow, link: Option<Link>, before: Millis, now: Millis) -> Clock {
    if row.pending {
        return Clock::Pending;
    }
    if matches!(
        mark(row, link, before, now),
        Some(Mark::Needs | Mark::Failed | Mark::Unread)
    ) {
        return Clock::Age;
    }
    let shown = glance::shown(row, None);
    match shown.mark {
        Some(Word::SettingUp | Word::Goal | Word::Working | Word::Waiting) => {
            Clock::For(shown.since)
        }
        _ => Clock::Age,
    }
}

/// The second line of a row, by where its words come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// What `thread` asks for, in the request's own words, which only that thread has. Until they
    /// are known, and where it says none, `fixed`.
    Asks {
        /// Its server, where that is not the row's own.
        server: Option<String>,
        thread: String,
        /// Its title, where it is not the row's own thread that asks but one below it.
        child: Option<String>,
        fixed: &'static str,
    },
    /// Words that the list has: an error, a task, how many messages of guests.
    Said(String),
    Fixed(&'static str),
    /// The name of the thread's project; where it has none to show, the word.
    Project {
        otherwise: &'static str,
    },
}

impl Line {
    /// The whole line. `asked` are the words of the request, as [`first_line`] makes them.
    #[must_use]
    pub fn words(&self, asked: Option<&str>, project: Option<&str>) -> String {
        let said = |words: Option<&str>| {
            let words = words.map(str::trim).filter(|words| !words.is_empty());
            words.map(str::to_owned)
        };
        match self {
            Self::Asks { child, fixed, .. } => {
                let asked = said(asked).unwrap_or_else(|| (*fixed).to_owned());
                match child {
                    Some(child) => format!("{child} · {asked}"),
                    None => asked,
                }
            }
            Self::Said(words) => words.clone(),
            Self::Fixed(words) => (*words).to_owned(),
            Self::Project { otherwise } => said(project).unwrap_or_else(|| (*otherwise).to_owned()),
        }
    }
}

/// What the second line of a row says (`resolveInboxReason`, and what the row does with it).
#[must_use]
pub fn line(row: &ThreadRow, link: Option<Link>, before: Millis, now: Millis) -> Line {
    let (word, mark) = marked(row, link, before, now);
    let project = || Line::Project {
        otherwise: word.map_or("Idle", Word::words),
    };
    let awaited = || row.glance.awaited.as_deref().map(str::to_owned);
    if !matches!(mark, Some(Mark::Needs | Mark::Failed | Mark::Unread)) {
        // One that lost its server still says what it waits for.
        let waits = glance::shown(row, None).mark == Some(Word::Waiting);
        let awaited = awaited().filter(|_| waits);
        return awaited.map_or_else(project, Line::Said);
    }
    match word {
        Some(Word::Approval | Word::Input) => asks(row, word == Some(Word::Approval)),
        Some(Word::NeedsYou) => match &row.glance.step {
            Some(step) => Line::Said(step.to_string()),
            None => Line::Fixed("Finish a step outside the thread"),
        },
        Some(Word::Request) => Line::Said(match row.facts.guests() {
            1 => "1 guest message to review".to_owned(),
            count => format!("{count} guest messages to review"),
        }),
        Some(Word::Failed) => {
            { row.error.as_deref().and_then(first_line) }.map_or(Line::Fixed("Failed"), Line::Said)
        }
        Some(Word::Limited) => Line::Fixed("Usage limit reached"),
        Some(Word::Waiting) => awaited().map_or(Line::Fixed(Word::Waiting.words()), Line::Said),
        Some(word @ (Word::Connecting | Word::Reconnecting | Word::Unapproved | Word::Offline)) => {
            Line::Fixed(word.words())
        }
        Some(Word::SettingUp | Word::Goal | Word::Working) => project(),
        None | Some(Word::Woke | Word::Done) => {
            if row.glance.plan {
                Line::Fixed("Plan ready")
            } else if row.glance.is_unseen() || word == Some(Word::Done) {
                project()
            } else {
                Line::Fixed(word.map_or("Idle", Word::words))
            }
        }
    }
}

fn asks(row: &ThreadRow, approval: bool) -> Line {
    let kind = row.facts.request().map(|(kind, _)| kind);
    let fixed = match kind {
        Some("command") if approval => "Approve a command",
        Some("file-change") if approval => "Approve file changes",
        Some("file-read") if approval => "Approve reading files",
        Some("permission") if approval => "Approve permissions",
        Some("mcp-elicitation") if approval => "Answer a tool request",
        _ if approval => "Needs approval",
        _ if row.glance.plan => "Plan ready",
        Some("auth_refresh") => "Sign in again",
        _ => "Answer a question",
    };
    // Its own request comes before one below it.
    let below = row.asking.as_ref().filter(|_| !row.facts.asks_itself());
    let below = below.map(|asking| match &row.newest_ask {
        Some(newest) => (newest.server.clone(), &newest.thread, &newest.title),
        None => (None, &asking.thread, &asking.title),
    });
    let (server, thread, child) = match below {
        Some((server, thread, title)) => (server, thread.clone(), Some(title.clone())),
        None => (None, row.id.clone(), None),
    };
    Line::Asks {
        server,
        thread,
        child,
        fixed,
    }
}

/// What a thread waits for, in the words of its latest request: a secret's name, the command or the
/// change to approve, or the question (`pendingAskText`).
#[must_use]
pub fn request_words(items: &[Arc<Item>]) -> Option<String> {
    let secret = items.iter().rev().find_map(|item| match &item.kind {
        ItemKind::Secret(asked) if asked.state == secret::State::Pending => Some(asked),
        _ => None,
    });
    if let Some(secret) = secret {
        return first_line(&secret.label);
    }
    // Of two of one moment the first.
    let newest = |of: &dyn Fn(&ItemKind) -> Option<&Waiting>| {
        let mut found: Option<(Millis, &ItemKind)> = None;
        for item in items {
            let Some(waiting) = of(&item.kind).filter(|waiting| waiting.pending) else {
                continue;
            };
            let since = waiting.since.unwrap_or_default();
            if found.is_none_or(|(latest, _)| since > latest) {
                found = Some((since, &item.kind));
            }
        }
        found
    };
    let approval = newest(&|kind| match kind {
        ItemKind::Approval(one) => Some(&one.waiting),
        _ => None,
    });
    let asked = newest(&|kind| match kind {
        ItemKind::Question(one) => Some(&one.waiting),
        _ => None,
    });
    match (approval, asked) {
        (Some((since, ItemKind::Approval(one))), asked)
            if asked.is_none_or(|(other, _)| since >= other) =>
        {
            first_line(&one.prompt).or_else(|| first_line(&one.reason))
        }
        (_, Some((_, ItemKind::Question(one)))) => first_line(&one.questions.first()?.question),
        _ => None,
    }
}

/// The first line of an error or a request that reads as text, without the Markdown it starts with
/// (`firstTextLine`).
#[must_use]
pub fn first_line(text: &str) -> Option<String> {
    let blank = |sign: char| sign.is_whitespace() && sign != '\u{85}' || sign == '\u{feff}';
    let lines = text.split('\n');
    lines
        .filter(|line| !line.trim_start_matches(blank).starts_with("```"))
        .find_map(|line| {
            let line = line.trim_start_matches(|sign| blank(sign) || "#>*+|`-".contains(sign));
            let line = line.replace("**", "").replace('`', "");
            let mut units = 0;
            let cut: String = { line.trim_matches(blank).chars() }
                .take_while(|sign| {
                    units += sign.len_utf16();
                    units <= LINE_MAX
                })
                .collect();
            (!cut.is_empty()).then_some(cut)
        })
}
