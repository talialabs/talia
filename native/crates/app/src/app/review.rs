//! Comments on lines of the diff or of a file, which go with the message (`AnnotatableCodeView`,
//! `FilePreviewPanel`). The message points at each with a chip; the record goes
//! beside the words.

use std::collections::HashMap;
use std::sync::Arc;

use rune::TextEdit;
use rune_kit::diff::{Annotation, FileDiff, LineKind, LineRange, LineRef, Side};
use serde_json::Value;
use talia_native_client::review::{self, Change, Excerpt, Hunk, Record, Section, Spot};

use super::Main;
use super::changes::{File, Phase, Scope};
use super::comment_help::Field;
use super::quotes;
use super::right::Surface;

/// The annotation of the comment that is being written.
pub const WRITING: &str = "writing";

#[derive(Default)]
pub struct State {
    /// By thread. One counts while its chip is in the message.
    records: HashMap<String, Vec<Record>>,
    /// The comments that are being written: each stays while its tab is away.
    writing: HashMap<Place, Writing>,
}

/// Where a comment is written: the thread, and the id of its section, which is of a file or of the
/// changes that are shown. Two can be beside each other, and each keeps its words.
pub type Place = (String, String);

/// A comment that is being written.
pub struct Writing {
    section: Section,
    path: String,
    excerpt: Excerpt,
    pub text: TextEdit,
}

impl Writing {
    /// On lines of a file rather than of the diff.
    fn on_file(&self) -> bool {
        self.section.id.starts_with("file:")
    }

    #[must_use]
    pub fn range_label(&self) -> &str {
        &self.excerpt.range_label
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

/// Whether the patch has the line.
fn shows(patch: &FileDiff, at: Spot) -> bool {
    patch.hunks.iter().any(|hunk| {
        let (line, start, count) = match at {
            Spot::Old(line) => (line, hunk.old_start, hunk.old_count),
            Spot::New(line) => (line, hunk.new_start, hunk.new_count),
        };
        line >= start && line - start < count
    })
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
            Scope::Call => {
                let (thread, item) = self.diff_call()?;
                section(format!("tool-call:{thread}:{item}"), "Tool call".to_owned())
            }
        }
    }

    /// Where a comment on what the pane shows is written.
    #[must_use]
    pub fn writing_key(&self) -> Option<Place> {
        // By its id: a commit's subject, its title, comes later than the changes.
        let section = match self.surface() {
            Some(Surface::File(path)) => review::file_section(path).id,
            _ => self.line_comment_section()?.id,
        };
        Some((self.thread_id()?.to_owned(), section))
    }

    /// The comment that is being written on what is shown.
    #[must_use]
    pub fn writing_line_comment(&self) -> Option<&Writing> {
        self.review.writing.get(&self.writing_key()?)
    }

    /// The same where its box is on the screen: a folded file takes it away, changes without its
    /// line, and what stands in the place of a file's lines.
    pub(super) fn written_in_sight(&self) -> Option<Place> {
        let writing = self.writing_line_comment()?;
        let path = &writing.path;
        let drawn = match self.surface()? {
            Surface::File(_) => {
                self.editing(path).is_some()
                    && !(self.one_at_a_time.get() && self.browsing.as_ref() == Some(path))
                    && !self.renders_markdown(path)
                    && !self.renders_page(path)
                    && !self.renders_table(path)
                    && !self.renders_notebook(path)
            }
            Surface::Diff => {
                let end = writing.excerpt.end;
                !matches!(self.diff_phase(), None | Some(Phase::Failed(_))) && {
                    self.diff_files().iter()
                }
                .find(|file| file.entry.path == *path && file.open)
                .and_then(File::patch)
                .is_some_and(|patch| shows(patch, end))
            }
            _ => false,
        };
        self.writing_key().filter(|_| drawn)
    }

    /// The comment written there, as the file and the lines.
    pub(super) fn written_at(&self, place: &Place) -> Option<String> {
        let writing = self.review.writing.get(place)?;
        Some(format!("{} {}", writing.path, writing.range_label()))
    }

    /// The last line, counted from zero, of the comment that is being written on this file.
    pub(super) fn writing_file_comment(&self, path: &str) -> Option<usize> {
        let writing = self.writing_line_comment()?;
        (writing.on_file() && writing.path == path).then_some(writing.excerpt.end_index)
    }

    /// The field of a comment, for what is typed.
    pub(crate) fn line_comment_field(&mut self, place: &Place) -> Option<&mut TextEdit> {
        let writing = self.review.writing.get_mut(place)?;
        Some(&mut writing.text)
    }

    /// "+" beside a line, or beside the last of the selected ones. While one is being written
    /// here there is no other (the web app takes its "+" away); one begun elsewhere waits there.
    pub fn start_line_comment(&mut self, lines: LineRange) {
        if self.writing_line_comment().is_some() {
            return;
        }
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
        let place = (thread, section.id.clone());
        let writing = Writing {
            section,
            path,
            excerpt,
            text: TextEdit::new(""),
        };
        self.review.writing.insert(place, writing);
        self.diff_mut().view.set_selection(None);
        self.mark_line_comments();
    }

    /// A press on the line numbers of a file: a comment on the lines `first` to `last`.
    pub fn start_file_comment(&mut self, path: &str, first: u32, last: u32) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(contents) = self.file_as_shown(path) else {
            return;
        };
        self.comment_on_file(thread, path, &contents, first, last);
    }

    /// [`Main::start_file_comment`] with the file's text at hand.
    pub(crate) fn comment_on_file(
        &mut self,
        thread: String,
        path: &str,
        contents: &str,
        first: u32,
        last: u32,
    ) {
        let section = review::file_section(path);
        let place = (thread, section.id.clone());
        if self.review.writing.contains_key(&place) {
            return;
        }
        let writing = Writing {
            section,
            path: path.to_owned(),
            excerpt: review::file_excerpt(contents, first, last),
            text: TextEdit::new(""),
        };
        self.review.writing.insert(place, writing);
        self.mark_line_comments();
    }

    /// Shift and a press on another number: the comment being written reaches to that line, and
    /// what was typed stays.
    pub fn widen_file_comment(&mut self, path: &str, line: u32) {
        let shown =
            { self.writing_line_comment() }.is_some_and(|one| one.on_file() && one.path == path);
        let Some(contents) = self.file_as_shown(path).filter(|_| shown) else {
            return;
        };
        let writing = { self.writing_key() }.and_then(|at| self.review.writing.get_mut(&at));
        let Some(writing) = writing else {
            return;
        };
        let number = |at: usize| u32::try_from(at + 1).unwrap_or(u32::MAX);
        let first = number(writing.excerpt.start_index).min(line);
        let last = number(writing.excerpt.end_index).max(line);
        writing.excerpt = review::file_excerpt(&contents, first, last);
        self.mark_line_comments();
    }

    /// The text of a file as it is on the screen: the editor's, where it is in one.
    fn file_as_shown(&self, path: &str) -> Option<Arc<str>> {
        match self.editing(path) {
            Some(editing) => Some(Arc::from(editing.edit.text.as_str())),
            None => self.whole_file(path),
        }
    }

    /// The comments on the file at `path` whose chips are in the message. Lines quoted with
    /// nothing said are not shown on the file.
    #[must_use]
    pub fn file_comments(&self, path: &str) -> Vec<&Record> {
        let records = self.thread_id().and_then(|id| self.review.records.get(id));
        { records.into_iter().flatten() }
            .filter(|record| record.on_file() == Some(path) && !record.text.is_empty())
            .filter(|record| self.chip_is_there(record))
            .collect()
    }

    /// The text of the file was typed in: its comments stay with their lines.
    pub(super) fn follow_file_comments(&mut self, path: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let on_it = |record: &Record| record.on_file() == Some(path);
        let records = self.review.records.get(&thread);
        if !records.is_some_and(|records| records.iter().any(on_it)) {
            return;
        }
        let Some(contents) = self.file_as_shown(path) else {
            return;
        };
        let records = self.review.records.get_mut(&thread);
        for record in records.into_iter().flatten().filter(|one| on_it(one)) {
            let now = review::file_relocate(&contents, record);
            (record.start_index, record.end_index) = (now.start_index, now.end_index);
            (record.range_label, record.diff) = (now.range_label, now.diff);
        }
    }

    pub fn cancel_line_comment(&mut self) {
        self.cancel_field_dictation(Field::Note);
        if let Some(place) = self.writing_key() {
            self.review.writing.remove(&place);
        }
        self.mark_line_comments();
    }

    /// "Done", or "Quote", which also takes the lines with nothing said about them.
    pub fn add_line_comment(&mut self, quote: bool) {
        if let Some(place) = self.writing_key() {
            self.add_comment_at(place, quote);
        }
    }

    /// The same for the comment written there, which need not be on the screen any more.
    pub(super) fn add_comment_at(&mut self, place: Place, quote: bool) {
        let Some(writing) = self.review.writing.get(&place) else {
            return;
        };
        if !quote && writing.text.text.trim().is_empty() {
            return;
        }
        let Some(writing) = self.review.writing.remove(&place) else {
            return;
        };
        let (thread, _) = place;
        // Its own letters only: the id stands in a link.
        let id = self.new_id("comment").replace(':', "-");
        let record = Record::new(
            &id,
            &writing.section,
            &writing.path,
            &writing.excerpt,
            &writing.text.text,
        );
        self.in_message_of(&thread, |main| {
            main.in_own_draft(|draft| insert_chip(draft, &record));
            main.say_kept_aside();
        });
        let records = self.review.records.entry(thread).or_default();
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
    pub(crate) fn restore_line_comments(&mut self, thread: &str, comments: Vec<Record>) {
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
    pub(super) fn keep_line_comment(&mut self, thread: &str, mut record: Record) {
        // A longer one is dropped without a word by the server and by the web app.
        record.text = review::clamped(&record.text, review::TEXT_MAX);
        let records = self.review.records.entry(thread.to_owned()).or_default();
        records.retain(|one| one.context_id != record.context_id);
        records.push(record);
    }

    /// The comments that leave with a thread's draft, and that its way back puts in place again:
    /// those that `words` link to. The thread keeps those of a message that is on its way, and
    /// of the field where it holds a queued message.
    pub(super) fn take_line_comments(&mut self, thread: &str, words: &str) -> Vec<Record> {
        let taken = self.linked_line_comments(thread, &[words]);
        let field = self.pane_of(thread).and_then(|pane| {
            self.with_pane(pane, |main| {
                let other = main.own_words_while_editing().is_some();
                other.then(|| main.draft_words())
            })
        });
        let mut staying: Vec<&str> = self.sending_words(thread).collect();
        let field = field.flatten();
        staying.extend(field.as_deref());
        let staying = self.linked_line_comments(thread, &staying);
        if staying.is_empty() {
            self.review.records.remove(thread);
        } else {
            self.review.records.insert(thread.to_owned(), staying);
        }
        taken
    }

    /// The boxes that hold words and were not added, on a diff, a file, a pull request's
    /// page or its guide, each as the file and the lines.
    pub(super) fn open_comments(&self) -> Vec<String> {
        let of_diffs = (self.review.writing.values())
            .filter(|one| !one.text.text.trim().is_empty())
            .map(|one| format!("{} {}", one.path, one.range_label()));
        let of_pulls = (self.open_pull_comments()).chain(self.open_guide_comments());
        let mut open: Vec<String> = of_diffs.chain(of_pulls).collect();
        open.sort();
        open
    }

    /// Words are in the field of a comment of the thread that is not added yet.
    pub(super) fn writes_line_comment(&self, thread: &str) -> bool {
        let mut writing = self.review.writing.iter();
        writing.any(|((of, _), one)| of == thread && !one.text.text.trim().is_empty())
    }

    /// Those of a thread that is gone.
    pub(super) fn forget_line_comments(&mut self, thread: &str) {
        self.review.records.remove(thread);
        self.review.writing.retain(|(of, _), _| of != thread);
    }

    /// Whether the message of the open thread has this comment's chip.
    fn chip_is_there(&self, record: &Record) -> bool {
        let Some(thread) = self.thread_id() else {
            return false;
        };
        let link = record.link();
        match self.pane_of(thread) {
            Some(pane) => {
                let there = self.with_pane(pane, |main| {
                    main.draft.pills().any(|(_, id)| id == link)
                        || main
                            .words_aside()
                            .is_some_and(|words| words.contains(&link))
                });
                there == Some(true)
            }
            // Its conversation is not on the screen.
            None => { self.drafts.get(thread) }.is_some_and(|words| words.contains(&link)),
        }
    }

    /// A comment of the open thread whose chip is in the message.
    #[must_use]
    pub fn line_comment(&self, id: &str) -> Option<&Record> {
        let records = self.review.records.get(self.thread_id()?)?;
        let record = records.iter().find(|record| record.context_id == id)?;
        self.chip_is_there(record).then_some(record)
    }

    /// A press on a comment's chip in the message field: its card, where it was pressed.
    pub(super) fn peek_line_comment(&mut self, link: &str, at: [f32; 2]) -> bool {
        let records = self.thread_id().and_then(|id| self.review.records.get(id));
        let found = { records.into_iter().flatten() }.find(|record| record.link() == link);
        let Some(id) = found.map(|record| record.context_id.clone()) else {
            return false;
        };
        self.close_comment();
        self.quotes.peek = Some((id, at));
        true
    }

    /// The comment whose card is open, while its chip is in the message.
    #[must_use]
    pub fn peeked_line_comment(&self) -> Option<(&Record, [f32; 2])> {
        let (id, at) = self.quotes.peek.as_ref()?;
        Some((self.line_comment(id)?, *at))
    }

    /// The bin of a comment's card.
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
        // From the field, and from the draft that waits beside it.
        self.in_message_of(&thread, |main| {
            remove_chip(&mut main.draft, &link);
            if main.words_aside().is_some() {
                main.in_own_draft(|draft| remove_chip(draft, &link));
            }
        });
        self.mark_line_comments();
    }

    /// Puts each comment on the shown changes under its last line, wherever its lines are now.
    pub(crate) fn mark_line_comments(&mut self) {
        let section = self.line_comment_section();
        let thread = self.thread_id().map(str::to_owned);
        let files = self.changes.of(thread.as_deref()).files();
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
        // The diff's own, also while a file's tab is in front of the diff.
        let own = { self.thread_id().map(str::to_owned) }.zip(section);
        let writing =
            own.and_then(|(thread, section)| self.review.writing.get(&(thread, section.id)));
        if let Some(writing) = writing {
            let at = { files.iter() }.position(|file| file.entry.path == writing.path);
            if let Some(index) = at {
                marks.push(Annotation::new(index, line(writing.excerpt.end), WRITING));
            }
        }
        let thread = self.thread_id().map(str::to_owned);
        if let Some(open) = self.changes.open_in(thread.as_deref()) {
            open.view.set_annotations(marks);
        }
    }

    /// The records that a message with these words takes along.
    pub(crate) fn review_context(&self, thread: &str, words: &str) -> Option<Value> {
        review::context(words, self.review.records.get(thread)?)
    }
}

fn insert_chip(draft: &mut TextEdit, record: &Record) {
    let (_, end) = draft.range();
    draft.set_selection(end, end);
    let before = &draft.text[..end];
    if !before.is_empty() && !before.ends_with(char::is_whitespace) {
        draft.insert(" ");
    }
    draft.insert_pill(record.link(), &quotes::chip(&record.label));
    draft.insert(" ");
}

fn remove_chip(draft: &mut TextEdit, link: &str) {
    let found = draft.pills().find(|(_, id)| *id == link);
    if let Some(range) = found.map(|(range, _)| range) {
        let blank = draft.text[range.end..].starts_with(' ');
        draft.set_selection(range.start, range.end + usize::from(blank));
        draft.insert("");
    }
}
