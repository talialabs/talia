//! Comments on lines of a pull request's diff: the one being written, those that wait for the
//! review (kept on disk with its draft), and where they and the host's conversations stand.

use std::collections::HashMap;

use rune::TextEdit;
use rune_kit::diff::{Annotation, FileDiff, LineKind, LineRange, LineRef, Side};
use talia_native_client::pull_code::comments::{self, Held, Position};
use talia_native_client::pull_talk::{self, Item, Thread};
use talia_native_client::review::{Change, Hunk, Spot};

use super::Main;
use super::notices::Notice;
use super::pull_code::Withheld;

/// What the annotation of the comment being written is called.
pub const WRITING: &str = "writing";

pub struct Writing {
    pub path: String,
    old_path: Option<String>,
    position: Position,
    start: Option<Position>,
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
        }
    }
}

#[derive(Default)]
pub struct State {
    /// By page, so that going elsewhere does not lose the words.
    writing: HashMap<String, Writing>,
    pub orphans_open: bool,
    /// The review is open under the diff.
    pub review_open: bool,
}

/// What stands on no line of the diff that is shown.
#[derive(Default)]
pub struct Orphans {
    pub threads: Vec<Thread>,
    pub held: Vec<Held>,
}

fn hunks(patch: &FileDiff) -> Vec<Hunk> {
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

fn spot(at: LineRef) -> Spot {
    match at.side {
        Side::Old => Spot::Old(at.line),
        Side::New => Spot::New(at.line),
    }
}

fn line(spot: Spot) -> LineRef {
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

    pub(crate) fn pull_writing_mut(&mut self) -> Option<&mut TextEdit> {
        let key = self.pull_key()?;
        let writing = self.pull_code.lines.writing.get_mut(&key)?;
        Some(&mut writing.text)
    }

    /// The patch of a file as the host sent it, which a view without white space differs from.
    fn pull_source(&self, path: &str) -> Option<FileDiff> {
        let code = self.pull_code()?;
        if let Some(Withheld::Read(whole)) = code.withheld(path) {
            return Some((**whole).clone());
        }
        { code.slices.iter() }
            .flat_map(|(_, page)| rune_kit::diff::parse(&page.patch))
            .find(|file| file.path() == path)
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
        let found = self.pull_source(&path).and_then(|source| {
            comments::anchor(&hunks(&source), spot(lines.start), spot(lines.end), ranged)
        });
        let Some((position, start)) = found else {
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
                text: TextEdit::new(""),
            },
        );
        self.pull_code.diff.set_selection(None);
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
        let held = self.pull_talk.held.entry(key.clone()).or_default();
        let last = { held.iter() }
            .filter_map(|one| one.id.strip_prefix("held-")?.parse::<u64>().ok())
            .max();
        held.push(writing.held(format!("held-{}", last.map_or(1, |last| last + 1))));
        self.pull_code.lines.writing.remove(&key);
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
            .filter(|one| whole && self.placed(&one.path, one.position.spot()).is_none())
            .cloned()
            .collect();
        Orphans { threads, held }
    }

    /// Puts the conversations and the comments under their lines.
    pub(crate) fn mark_pull_lines(&mut self) {
        let mut marks = Vec::new();
        for thread in self.pull_threads() {
            let path = thread.path.as_deref().unwrap_or_default();
            if let Some(at) = thread_spot(&thread)
                && let Some(file) = self.placed(path, at)
            {
                marks.push(Annotation::new(
                    file,
                    line(at),
                    format!("thread:{}", thread.id),
                ));
            }
        }
        for one in self.pull_held() {
            let at = one.position.spot();
            if let Some(file) = self.placed(&one.path, at) {
                marks.push(Annotation::new(file, line(at), one.id.clone()));
            }
        }
        if let Some(writing) = self.pull_writing() {
            let at = writing.position.spot();
            if let Some(file) = self.placed(&writing.path, at) {
                marks.push(Annotation::new(file, line(at), WRITING));
            }
        }
        self.pull_code.diff.set_annotations(marks);
    }
}
