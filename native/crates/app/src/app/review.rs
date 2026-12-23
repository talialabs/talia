//! Comments on lines of the diff, which go with the message (`AnnotatableCodeView`,
//! `DiffReviewTray`). The message points at each with a chip; the record goes beside the words.

use std::collections::HashMap;

use rune::TextEdit;
use rune_kit::diff::{Annotation, FileDiff, LineKind, LineRange, LineRef, Side};
use serde_json::Value;
use talia_native_client::review::{self, Change, Excerpt, Hunk, Record, Section, Spot};

use super::Main;
use super::changes::Scope;
use super::quotes;
use super::right::Surface;

/// The annotation of the comment that is being written.
pub const WRITING: &str = "writing";

#[derive(Default)]
pub struct State {
    /// By thread. One counts while its chip is in the message.
    records: HashMap<String, Vec<Record>>,
    writing: Option<Writing>,
    /// Those added since the tray was last closed, by thread.
    added: HashMap<String, Vec<String>>,
}

/// A comment that is being written.
pub struct Writing {
    thread: String,
    section: Section,
    path: String,
    excerpt: Excerpt,
    /// The line of a file that was pressed first.
    anchor: usize,
    pub text: TextEdit,
}

impl Writing {
    #[must_use]
    pub fn range_label(&self) -> &str {
        &self.excerpt.range_label
    }

    /// The file whose lines these are, in its view and not in the diff.
    fn file(&self) -> Option<&str> {
        self.section.id.strip_prefix("file:")
    }

    /// The first and last of those lines, from 1.
    fn file_range(&self) -> (usize, usize) {
        (self.excerpt.start_index + 1, self.excerpt.end_index + 1)
    }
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

impl Main {
    /// The changes that are shown, as a comment names them.
    fn line_comment_section(&self) -> Option<Section> {
        let section = |id: String, title: String| Some(Section { id, title });
        match self.diff_scope() {
            Scope::Branch => section("branch".to_owned(), "Branch changes".to_owned()),
            Scope::Uncommitted => section("unstaged".to_owned(), "Working tree".to_owned()),
            Scope::Commit => {
                let sha = self.diff_commit()?;
                let short = || format!("Commit {}", sha.get(..7).unwrap_or(sha));
                let title = self.diff_subject().map_or_else(short, str::to_owned);
                section(format!("commit:{sha}"), title)
            }
            Scope::Turn(chosen) => {
                let turns = self.diff_turns();
                let turn = match chosen {
                    Some(ordinal) => turns.into_iter().find(|turn| turn.ordinal == ordinal),
                    None => turns.into_iter().next(),
                }?;
                let title = format!("Turn {}", turn.ordinal);
                section(format!("turn:{}", turn.run), title)
            }
        }
    }

    /// The comment that is being written on what is shown.
    #[must_use]
    pub fn writing_line_comment(&self) -> Option<&Writing> {
        let writing = self.review.writing.as_ref()?;
        if let Some(path) = writing.file() {
            let shown = matches!(self.surface(), Some(Surface::File(one)) if one == path);
            let here = Some(writing.thread.as_str()) == self.thread_id() && shown;
            return here.then_some(writing);
        }
        // By its id: a commit's subject, its title, comes later than the changes.
        let section = self.line_comment_section().map(|section| section.id);
        let here = Some(writing.thread.as_str()) == self.thread_id()
            && section.as_ref() == Some(&writing.section.id);
        here.then_some(writing)
    }

    /// The field of that comment, for what is typed.
    pub(crate) fn line_comment_field(&mut self) -> Option<&mut TextEdit> {
        self.review
            .writing
            .as_mut()
            .map(|writing| &mut writing.text)
    }

    /// "+" beside a line, or beside the last of the selected ones.
    pub fn start_line_comment(&mut self, lines: LineRange) {
        let Some((thread, section)) = self
            .thread_id()
            .map(str::to_owned)
            .zip(self.line_comment_section())
        else {
            return;
        };
        let Some(file) = self.diff_files().get(lines.file) else {
            return;
        };
        let path = file.entry.path.clone();
        let Some(excerpt) = file
            .drawn_patch()
            .and_then(|patch| review::excerpt(&hunks(patch), spot(lines.start), spot(lines.end)))
        else {
            return;
        };
        self.review.writing = Some(Writing {
            thread,
            section,
            path,
            excerpt,
            anchor: 0,
            text: TextEdit::new(""),
        });
        self.changes.diff.set_selection(None);
        self.mark_line_comments();
    }

    /// The lines of this file that a comment is being written on, from 1.
    #[must_use]
    pub fn picked_lines(&self, path: &str) -> Option<(usize, usize)> {
        let writing = self.writing_line_comment()?;
        (writing.file() == Some(path)).then(|| writing.file_range())
    }

    /// A press on a line's number in a file's view begins a comment on that line. With shift, the
    /// lines from the first one pressed to this one are taken, and what was typed stays.
    pub fn start_file_comment(&mut self, path: &str, line: usize, extend: bool) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let before = self
            .review
            .writing
            .take()
            .filter(|one| extend && one.thread == thread && one.file() == Some(path));
        let (anchor, typed) = match before {
            Some(one) => (one.anchor, Some(one.text)),
            None => (line, None),
        };
        let (start, end) = (anchor.min(line), anchor.max(line));
        let range_label = if start == end {
            format!("L{start}")
        } else {
            format!("L{start} to L{end}")
        };
        self.review.writing = Some(Writing {
            thread,
            section: Section {
                id: format!("file:{path}"),
                title: "File comment".to_owned(),
            },
            path: path.to_owned(),
            excerpt: Excerpt {
                range_label,
                start_index: start.saturating_sub(1),
                end_index: end.saturating_sub(1),
                diff: String::new(),
                end: Spot::New(u32::try_from(end).unwrap_or(u32::MAX)),
            },
            anchor,
            text: typed.unwrap_or_else(|| TextEdit::new("")),
        });
        self.mark_line_comments();
    }

    pub fn cancel_line_comment(&mut self) {
        self.review.writing = None;
        self.mark_line_comments();
    }

    /// "Done", or "Quote", which also takes the lines with nothing said about them.
    pub fn add_line_comment(&mut self, quote: bool) {
        let Some(writing) = self.writing_line_comment() else {
            return;
        };
        if !quote && writing.text.text.trim().is_empty() {
            return;
        }
        let Some(writing) = self.review.writing.take() else {
            return;
        };
        // Its own letters only: the id stands in a link.
        let id = self.new_id("comment").replace(':', "-");
        let text = &writing.text.text;
        let record = match writing.file() {
            // The lines as the file has them now.
            Some(path) => {
                let lines = self.file_lines(path).unwrap_or_default();
                Record::of_file(&id, path, &lines, writing.file_range(), text)
            }
            None => Record::new(&id, &writing.section, &writing.path, &writing.excerpt, text),
        };
        self.insert_chip(&record);
        let added = self.review.added.entry(writing.thread.clone()).or_default();
        added.push(record.context_id.clone());
        let records = self.review.records.entry(writing.thread).or_default();
        records.push(record);
        self.mark_line_comments();
    }

    /// The comments of a thread that one of these texts links to: what its draft keeps.
    pub(super) fn linked_line_comments(&self, thread: &str, texts: &[&str]) -> Vec<Record> {
        let records = self.review.records.get(thread).into_iter().flatten();
        let linked = records.filter(|record| {
            let link = record.link();
            texts.iter().any(|text| text.contains(&link))
        });
        linked.cloned().collect()
    }

    /// Takes back the comments that were kept with a thread's draft.
    pub(super) fn restore_line_comments(&mut self, thread: &str, comments: Vec<Record>) {
        if comments.is_empty() {
            return;
        }
        let records = self.review.records.entry(thread.to_owned()).or_default();
        for comment in comments {
            if !records
                .iter()
                .any(|one| one.context_id == comment.context_id)
            {
                records.push(comment);
            }
        }
    }

    /// Keeps a comment whose chip is put into the message, in the place of an earlier one.
    pub(super) fn keep_line_comment(&mut self, thread: &str, record: Record) {
        let records = self.review.records.entry(thread.to_owned()).or_default();
        records.retain(|one| one.context_id != record.context_id);
        records.push(record);
    }

    /// Those of a thread that is gone.
    pub(super) fn forget_line_comments(&mut self, thread: &str) {
        self.review.records.remove(thread);
    }

    fn insert_chip(&mut self, record: &Record) {
        let (_, end) = self.draft.range();
        self.draft.set_selection(end, end);
        let before = &self.draft.text[..end];
        if !before.is_empty() && !before.ends_with(char::is_whitespace) {
            self.draft.insert(" ");
        }
        self.draft
            .insert_pill(record.link(), &quotes::chip(&record.label));
        self.draft.insert(" ");
    }

    fn remove_chip(&mut self, link: &str) {
        let found = self.draft.pills().find(|(_, id)| *id == link);
        if let Some(range) = found.map(|(range, _)| range) {
            let blank = self.draft.text[range.end..].starts_with(' ');
            self.draft
                .set_selection(range.start, range.end + usize::from(blank));
            self.draft.insert("");
        }
    }

    /// Whether the message of the open thread has this comment's chip.
    fn chip_is_there(&self, record: &Record) -> bool {
        let link = record.link();
        self.draft.pills().any(|(_, id)| id == link)
    }

    /// A comment of the open thread whose chip is in the message.
    #[must_use]
    pub fn line_comment(&self, id: &str) -> Option<&Record> {
        let records = self.review.records.get(self.thread_id()?)?;
        let record = records.iter().find(|record| record.context_id == id)?;
        self.chip_is_there(record).then_some(record)
    }

    /// The bin of a comment's card, and "Undo".
    pub fn delete_line_comment(&mut self, id: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(records) = self.review.records.get_mut(&thread) else {
            return;
        };
        let Some(at) = records.iter().position(|record| record.context_id == id) else {
            return;
        };
        let link = records.remove(at).link();
        self.remove_chip(&link);
        self.mark_line_comments();
    }

    /// Those the tray speaks of.
    fn tray(&self) -> Vec<String> {
        let added = self.thread_id().and_then(|id| self.review.added.get(id));
        { added.into_iter().flatten() }
            .filter(|id| self.line_comment(id).is_some())
            .cloned()
            .collect()
    }

    /// How many comments the tray says were added.
    #[must_use]
    pub fn added_line_comments(&self) -> usize {
        self.tray().len()
    }

    /// "Undo" of the tray.
    pub fn undo_line_comments(&mut self) {
        for id in self.tray() {
            self.delete_line_comment(&id);
        }
        self.keep_reviewing();
    }

    /// "Keep reviewing".
    pub fn keep_reviewing(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.review.added.remove(&thread);
        }
    }

    /// Puts each comment on the shown changes under its last line, wherever its lines are now.
    pub(crate) fn mark_line_comments(&mut self) {
        let section = self.line_comment_section();
        let thread = self.thread_id().map(str::to_owned);
        let files = self.changes.files();
        let mut marks = Vec::new();
        let records = thread.and_then(|thread| self.review.records.get_mut(&thread));
        for record in records.into_iter().flatten() {
            let here = section.as_ref().is_some_and(|s| s.id == record.section_id);
            // A comment with nothing said is a quote, which the diff does not show.
            if !here || record.text.is_empty() {
                continue;
            }
            let found = files.iter().enumerate().find_map(|(index, file)| {
                let patch = file.drawn_patch()?;
                (file.entry.path == record.file_path).then_some((index, patch))
            });
            let Some((index, patch)) = found else {
                continue;
            };
            let Some(now) = review::relocate(&hunks(patch), &record.diff, record.start_index)
            else {
                continue;
            };
            marks.push(Annotation::new(index, line(now.end), &record.context_id));
            if now.diff != record.diff {
                (record.start_index, record.end_index) = (now.start_index, now.end_index);
                (record.range_label, record.diff) = (now.range_label, now.diff);
            }
        }
        if let Some(writing) = { self.writing_line_comment() }.filter(|one| one.file().is_none()) {
            let at = { files.iter() }.position(|file| file.entry.path == writing.path);
            if let Some(index) = at {
                marks.push(Annotation::new(index, line(writing.excerpt.end), WRITING));
            }
        }
        self.changes.diff.set_annotations(marks);
    }

    /// The records that a message with these words takes along.
    pub(crate) fn review_context(&self, thread: &str, words: &str) -> Option<Value> {
        review::context(words, self.review.records.get(thread)?)
    }
}
