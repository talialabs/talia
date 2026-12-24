//! Comments on lines of a pull request's diff: the one being written, those that wait for the
//! review (kept on disk with its draft), and where they and the host's conversations stand.

use std::collections::{HashMap, HashSet};

use rune::TextEdit;
use rune_kit::diff::{Annotation, DiffState, FileDiff, LineKind, LineRange, LineRef, Side};
use talia_native_client::pull_code::comments::{self, Held, Position};
use talia_native_client::pull_talk::{self, Item, Thread};
use talia_native_client::review::{self, Change, Excerpt, Hunk, Spot};

use super::comment_help::Field;
use super::notices::Notice;
use super::pull_code::Withheld;
use super::{Main, PaneId};

/// What the annotation of the comment being written is called.
pub const WRITING: &str = "writing";

pub struct Writing {
    pub path: String,
    old_path: Option<String>,
    position: Position,
    start: Option<Position>,
    /// The lines as "+" found them, for "Add to agent".
    excerpt: Option<Excerpt>,
    /// The head of the diff that "+" was pressed on.
    pub head: Option<String>,
    pub text: TextEdit,
}

impl Writing {
    /// Where it will sit, in words.
    #[must_use]
    pub fn place(&self) -> String {
        self.held(String::new()).place()
    }

    fn held(&self, id: String) -> Held {
        Held {
            id,
            path: self.path.clone(),
            old_path: self.old_path.clone(),
            position: self.position,
            start_position: self.start,
            body: self.text.text.trim().to_owned(),
            head: self.head.clone(),
            unsure: false,
            known: None,
        }
    }
}

#[derive(Default)]
pub struct State {
    /// The pages on which "Send them anyway" holds, and for what.
    accepted: HashMap<String, (Option<String>, Vec<String>)>,
    /// Pages with a refused review whose conversations have not been read since.
    pub(super) looking: HashSet<String>,
    /// The last number given to a held comment; none is given twice.
    numbered: u64,
    /// By page, so that going elsewhere does not lose the words.
    writing: HashMap<String, Writing>,
    pub orphans_open: bool,
    /// The review is open under the diff.
    pub review_open: bool,
}

/// What stands on no line of the diff that is shown.
#[derive(Default)]
pub struct Orphans {
    /// The one being written has no line in what is shown.
    pub writing: bool,
    pub threads: Vec<Thread>,
    pub held: Vec<Held>,
}

pub(super) fn hunks(patch: &FileDiff) -> Vec<Hunk> {
    let change = |kind| match kind {
        LineKind::Context => Change::Context,
        LineKind::Added => Change::Added,
        LineKind::Removed => Change::Removed,
    };
    { patch.hunks.iter() }
        .map(|hunk| Hunk {
            old_start: hunk.old_start,
            old_count: hunk.old_count,
            new_start: hunk.new_start,
            new_count: hunk.new_count,
            lines: { hunk.lines.iter() }
                .map(|line| (change(line.kind), line.text.clone()))
                .collect(),
        })
        .collect()
}

pub(super) fn spot(at: LineRef) -> Spot {
    match at.side {
        Side::Old => Spot::Old(at.line),
        Side::New => Spot::New(at.line),
    }
}

pub(super) fn line(spot: Spot) -> LineRef {
    match spot {
        Spot::Old(line) => LineRef::new(Side::Old, line),
        Spot::New(line) => LineRef::new(Side::New, line),
    }
}

/// The line a conversation stands under.
fn thread_spot(thread: &Thread) -> Option<Spot> {
    let line = u32::try_from(thread.line?).ok()?;
    Some(if thread.side.as_deref() == Some("left") {
        Spot::Old(line)
    } else {
        Spot::New(line)
    })
}

impl Main {
    fn pull_diff_mut(&mut self) -> Option<&mut DiffState> {
        let key = self.pull_key()?;
        self.pull_code.code.get_mut(&key).map(|code| &mut code.diff)
    }

    /// Whether a line can be commented on: by the host, by the person, and on the whole change.
    #[must_use]
    pub fn pull_takes_lines(&self) -> bool {
        let detail = self.pull_page().and_then(|page| page.detail.as_ref());
        detail.is_some_and(|detail| {
            detail.capabilities.review.inline_comment && detail.viewer_permissions.comment
        }) && self.pull_code().is_some_and(|code| code.commit().is_none())
            && self.pull_may_write()
    }

    /// The comments that wait for this page's review.
    #[must_use]
    pub fn pull_held(&self) -> &[Held] {
        let held = self
            .pull_key()
            .and_then(|key| self.pull_talk.held.get(&key));
        held.map_or(&[], Vec::as_slice)
    }

    pub(super) fn remove_pull_held(&mut self, page: &str, ids: &[String]) {
        if let Some(held) = self.pull_talk.held.get_mut(page) {
            held.retain(|one| !ids.contains(&one.id));
        }
        self.mark_pull_lines();
    }

    /// Takes one comment out, or all where none is named. Only of the page it was drawn for.
    pub fn discard_pull_held(&mut self, page: &str, id: Option<&str>) {
        if self.pull_key().as_deref() != Some(page) || self.pull_sending() {
            return;
        }
        let ids: Vec<String> = { self.pull_held().iter() }
            .filter(|one| id.is_none_or(|id| id == one.id))
            .map(|one| one.id.clone())
            .collect();
        self.remove_pull_held(page, &ids);
    }

    /// The comment being written on the shown page.
    #[must_use]
    pub fn pull_writing(&self) -> Option<&Writing> {
        self.pull_code.lines.writing.get(&self.pull_key()?)
    }

    pub(crate) fn pull_writing_mut(&mut self, pane: PaneId) -> Option<&mut TextEdit> {
        let key = self.with_pane(pane, Self::pull_key)??;
        let writing = self.pull_code.lines.writing.get_mut(&key)?;
        Some(&mut writing.text)
    }

    /// The patch of a file as the host sent it, which a view without white space differs from.
    pub(super) fn pull_source_of(&self, key: &str, path: &str) -> Option<FileDiff> {
        self.pull_sources(key, &[path]).pop()?
    }

    /// The same of several files, with the diff read through once.
    pub(super) fn pull_sources(&self, key: &str, paths: &[&str]) -> Vec<Option<FileDiff>> {
        let Some(code) = self.pull_code.code.get(key) else {
            return vec![None; paths.len()];
        };
        let parsed: Vec<FileDiff> = { code.slices.iter() }
            .flat_map(|(_, page)| rune_kit::diff::parse(&page.patch))
            .collect();
        let one = |path: &&str| {
            if let Some(Withheld::Read(whole)) = code.withheld(path) {
                return Some((**whole).clone());
            }
            parsed.iter().find(|file| file.path() == *path).cloned()
        };
        paths.iter().map(one).collect()
    }

    /// "+" beside a line, or beside the last of some.
    pub fn start_pull_comment(&mut self, lines: LineRange) {
        if !self.pull_takes_lines() {
            return;
        }
        let ranged = self
            .pull_page()
            .and_then(|page| page.detail.as_ref())
            .is_some_and(|detail| detail.capabilities.review.range_comment);
        let Some(key) = self.pull_key() else { return };
        let Some(file) = self
            .pull_code()
            .and_then(|code| code.files().get(lines.file))
        else {
            return;
        };
        let (path, old_path) = (file.path.clone(), file.old_path.clone());
        let (from, to) = (spot(lines.start), spot(lines.end));
        let found = self.pull_source_of(&key, &path).and_then(|source| {
            let hunks = hunks(&source);
            let anchor = comments::anchor(&hunks, from, to, ranged)?;
            Some((anchor, review::excerpt(&hunks, from, to)))
        });
        let Some(((position, start), excerpt)) = found else {
            self.notify(
                Notice::error("Can't comment on that selection")
                    .text("Only lines of the diff can be commented on."),
            );
            return;
        };
        self.pull_code.lines.writing.insert(
            key,
            Writing {
                path,
                old_path,
                position,
                start,
                excerpt,
                head: self
                    .pull_code()
                    .and_then(|code| code.read_head())
                    .map(str::to_owned),
                text: TextEdit::new(""),
            },
        );
        if let Some(diff) = self.pull_diff_mut() {
            diff.set_selection(None);
        }
        self.pull_field_appears(Field::Line);
        self.mark_pull_lines();
    }

    /// The words being written on `page`, the file and the lines they are about.
    pub(super) fn pull_written(&self, page: &str) -> Option<(&str, &str, &Excerpt)> {
        let writing = self.pull_code.lines.writing.get(page)?;
        let excerpt = writing.excerpt.as_ref()?;
        let words = writing.text.text.trim();
        (!words.is_empty()).then_some((words, writing.path.as_str(), excerpt))
    }

    /// Where words are in a box of a pull request's page.
    pub(super) fn open_pull_comments(&self) -> impl Iterator<Item = String> {
        (self.pull_code.lines.writing.values())
            .filter(|one| !one.text.text.trim().is_empty())
            .map(Writing::place)
    }

    /// Takes the comment being written on `page` away: its words went elsewhere.
    pub(super) fn end_pull_comment(&mut self, page: &str) {
        self.pull_code.lines.writing.remove(page);
        self.mark_pull_lines();
    }

    pub fn cancel_pull_comment(&mut self) {
        if let Some(key) = self.pull_key() {
            self.pull_code.lines.writing.remove(&key);
        }
        self.mark_pull_lines();
    }

    /// "Add to review". Nothing is sent: it waits for the review.
    pub fn hold_pull_comment(&mut self) {
        let Some(key) = self.pull_key() else { return };
        let Some(writing) = self.pull_code.lines.writing.get(&key) else {
            return;
        };
        if writing.text.text.trim().is_empty() {
            return;
        }
        let held = writing.held(String::new());
        self.pull_code.lines.writing.remove(&key);
        self.keep_pull_held(&key, held);
    }

    /// A comment written anywhere on a page's diff waits for its review, under a number of
    /// its own.
    pub(super) fn keep_pull_held(&mut self, page: &str, mut one: Held) {
        let held = self.pull_talk.held.entry(page.to_owned()).or_default();
        let last = { held.iter() }
            .filter_map(|one| one.id.strip_prefix("held-")?.parse::<u64>().ok())
            .max();
        let number = self.pull_code.lines.numbered.max(last.unwrap_or(0)) + 1;
        self.pull_code.lines.numbered = number;
        one.id = format!("held-{number}");
        held.push(one);
        self.mark_pull_lines();
    }

    fn pull_threads(&self) -> Vec<Thread> {
        let activity = self
            .pull_key()
            .and_then(|key| self.pull_code.activity.get(&key));
        let talk = activity.map(pull_talk::read).unwrap_or_default();
        let threads = talk.items.into_iter().filter_map(|item| match item {
            Item::Thread(thread) if thread.path.is_some() => Some(thread),
            _ => None,
        });
        threads.collect()
    }

    /// The conversation on a line that an annotation names.
    #[must_use]
    pub fn pull_thread(&self, id: &str) -> Option<Thread> {
        self.pull_threads().into_iter().find(|one| one.id == id)
    }

    /// Whether the file of `path` shows the line, and which file it is.
    fn placed(&self, path: &str, at: Spot) -> Option<usize> {
        let code = self.pull_code()?;
        // A commit's diff counts its lines another way.
        if code.commit().is_some() {
            return None;
        }
        let index = code.files().iter().position(|file| file.path == path)?;
        comments::shows(&hunks(&code.files()[index].patch), at).then_some(index)
    }

    /// The file that shows a line written on `head`: only the diff of that head has it there.
    fn placed_of(&self, head: Option<&str>, path: &str, at: Spot) -> Option<usize> {
        if self.pull_code()?.read_head() != head || head.is_none() {
            return None;
        }
        self.placed(path, at)
    }

    /// The head a review of the shown page names.
    #[must_use]
    pub fn pull_review_head(&self) -> Option<&str> {
        self.pull_page()?.seen_head()
    }

    /// The held comments that go only after a yes of their own: written on other commits than a
    /// review would name, or perhaps posted already.
    #[must_use]
    pub fn pull_stale(&self) -> Vec<&Held> {
        let head = self.pull_review_head();
        { self.pull_held().iter() }
            .filter(|one| one.unsure || comments::stale(one.head.as_deref(), head))
            .collect()
    }

    /// What a yes to sending them was said to: the comments and the head.
    fn pull_stale_now(&self) -> (Option<String>, Vec<String>) {
        let stale = self.pull_stale();
        let ids = stale.iter().map(|one| one.id.clone()).collect();
        (self.pull_review_head().map(str::to_owned), ids)
    }

    /// Whether what may have been posted cannot be told yet: the conversations are to be read.
    #[must_use]
    pub fn pull_looking(&self) -> bool {
        let Some(key) = self.pull_key() else {
            return false;
        };
        let doubted = self.pull_summary_doubted() || self.pull_held().iter().any(|one| one.unsure);
        self.pull_code.lines.looking.contains(&key)
            || (doubted && !self.pull_code.activity.contains_key(&key))
    }

    #[must_use]
    pub fn pull_stale_accepted(&self) -> bool {
        let key = self.pull_key();
        let said = key.and_then(|key| self.pull_code.lines.accepted.get(&key));
        said == Some(&self.pull_stale_now())
    }

    /// "Send them anyway", of the page and head that it was drawn for; again takes it back.
    pub fn accept_pull_stale(&mut self, page: &str, head: Option<&str>) {
        if self.pull_key().as_deref() != Some(page)
            || self.pull_review_head() != head
            || self.pull_looking()
        {
            return;
        }
        if self.pull_stale_accepted() {
            self.pull_code.lines.accepted.remove(page);
        } else {
            let now = self.pull_stale_now();
            self.pull_code.lines.accepted.insert(page.to_owned(), now);
        }
    }

    /// The review waits for that yes.
    #[must_use]
    pub fn pull_review_held_back(&self) -> bool {
        let asks = !self.pull_stale().is_empty() || self.pull_summary_doubted();
        self.pull_looking() || (asks && !self.pull_stale_accepted())
    }

    /// A yes is for one press.
    pub(super) fn spend_pull_yes(&mut self, page: &str) {
        self.pull_code.lines.accepted.remove(page);
    }

    /// The conversations of a page, where all of them were read.
    fn pull_known(&self, page: &str) -> Option<Vec<String>> {
        let activity = self.pull_code.activity.get(page)?;
        let cut = |key: &str| activity[key].as_bool() == Some(true);
        if !activity["reviewThreads"].is_array()
            || cut("commentsTruncated")
            || cut("reviewThreadsTruncated")
        {
            return None;
        }
        let items = pull_talk::read(activity).items.into_iter();
        Some(
            items
                .filter_map(|item| match item {
                    Item::Thread(thread) => Some(thread.id),
                    Item::Comment(_) => None,
                })
                .collect(),
        )
    }

    /// Marks what goes to a host that may take only a part. Gives those that were not marked
    /// before: only they are cleared again if nothing left.
    pub(super) fn doubt_pull_held(&mut self, page: &str, ids: &[String]) -> Vec<String> {
        let known = self.pull_known(page);
        let mut newly = Vec::new();
        if let Some(held) = self.pull_talk.held.get_mut(page) {
            for one in held.iter_mut() {
                if ids.contains(&one.id) && !one.unsure {
                    one.unsure = true;
                    one.known.clone_from(&known);
                    newly.push(one.id.clone());
                }
            }
        }
        newly
    }

    pub(super) fn trust_pull_held(&mut self, page: &str, ids: &[String]) {
        if let Some(held) = self.pull_talk.held.get_mut(page) {
            for one in held.iter_mut().filter(|one| ids.contains(&one.id)) {
                one.unsure = false;
                one.known = None;
            }
        }
    }

    /// Takes out the doubted ones that stand in a new conversation as the person's own, and
    /// says which.
    pub(super) fn drop_posted_pull_held(&mut self, page: &str) {
        // While the review is on its way its answer says what happened.
        if self.pull_review_on_way(page) {
            return;
        }
        self.pull_code.lines.looking.remove(page);
        let shown = self.pull_page_of(page);
        let detail = shown.and_then(|page| page.detail.as_ref());
        let Some(viewer) = detail.and_then(|detail| detail.viewer.clone()) else {
            return;
        };
        let activity = self.pull_code.activity.get(page);
        let talk = activity.map(pull_talk::read).unwrap_or_default();
        let Some(held) = self.pull_talk.held.get_mut(page) else {
            return;
        };
        // One conversation answers for one comment.
        let mut taken: Vec<&str> = Vec::new();
        let mut posted = Vec::new();
        held.retain(|one| {
            let Some(known) = one.known.as_ref().filter(|_| one.unsure) else {
                return true;
            };
            let found = talk.items.iter().find_map(|item| match item {
                Item::Thread(thread)
                    if !known.contains(&thread.id)
                        && !taken.contains(&thread.id.as_str())
                        && thread.path.as_ref().is_some_and(|path| {
                            *path == one.path || Some(path) == one.old_path.as_ref()
                        })
                        && thread_spot(thread).is_some_and(|at| one.position.is_at(at))
                        && thread.comments.first().is_some_and(|first| {
                            first.author == viewer && first.body.trim() == one.body
                        }) =>
                {
                    Some(thread.id.as_str())
                }
                _ => None,
            });
            match found {
                Some(id) => {
                    taken.push(id);
                    posted.push(one.place());
                    false
                }
                None => true,
            }
        });
        if !posted.is_empty() {
            self.notify(
                Notice::warning("Already posted, taken out of the pending review")
                    .text(posted.join(", ")),
            );
        }
    }

    #[must_use]
    pub fn pull_orphans(&self) -> Orphans {
        let whole = self.pull_code().is_some_and(|code| code.commit().is_none());
        let threads = { self.pull_threads().into_iter() }
            .filter(|thread| {
                let path = thread.path.as_deref().unwrap_or_default();
                thread_spot(thread).is_none_or(|at| self.placed(path, at).is_none())
            })
            .collect();
        let held = { self.pull_held().iter() }
            .filter(|one| {
                let at = one.position.spot();
                whole && self.placed_of(one.head.as_deref(), &one.path, at).is_none()
            })
            .cloned()
            .collect();
        let writing = { self.pull_writing() }.is_some_and(|one| {
            let at = one.position.spot();
            self.placed_of(one.head.as_deref(), &one.path, at).is_none()
        });
        Orphans {
            writing,
            threads,
            held,
        }
    }

    /// Puts the conversations and the comments under their lines.
    pub(crate) fn mark_pull_lines(&mut self) {
        let mut marks = Vec::new();
        let mut notes = std::collections::HashMap::new();
        for thread in self.pull_threads() {
            let path = thread.path.as_deref().unwrap_or_default();
            if let Some(at) = thread_spot(&thread)
                && let Some(file) = self.placed(path, at)
            {
                *notes.entry(file).or_insert(0) += 1;
                marks.push(Annotation::new(
                    file,
                    line(at),
                    format!("thread:{}", thread.id),
                ));
            }
        }
        for one in self.pull_held() {
            let at = one.position.spot();
            if let Some(file) = self.placed_of(one.head.as_deref(), &one.path, at) {
                *notes.entry(file).or_insert(0) += 1;
                marks.push(Annotation::new(file, line(at), one.id.clone()));
            }
        }
        if let Some(writing) = self.pull_writing() {
            let at = writing.position.spot();
            let head = writing.head.as_deref();
            if let Some(file) = self.placed_of(head, &writing.path, at) {
                marks.push(Annotation::new(file, line(at), WRITING));
            }
        }
        if let Some(code) = self
            .pull_key()
            .and_then(|key| self.pull_code.code.get_mut(&key))
        {
            code.notes = notes;
            code.diff.set_annotations(marks);
        }
        self.mark_guide_lines();
    }
}
