//! The excerpts of the review guide as diffs, and what is written under their lines: a comment
//! for the review, or a question for an agent (`GuideExcerpt`, `GuideCommentDraft`).

use std::collections::{HashMap, HashSet};

use rune::TextEdit;
use rune_kit::diff::{Annotation, DiffState, FileDiff, LineRange, LineRef, Side};
use talia_native_client::pull_code::comments::{self, Held, Position};
use talia_native_client::pull_guide::{self, Excerpt, Row, Stop};
use talia_native_client::review;

use super::Main;
use super::notices::Notice;
use super::pull_code::Tab;
use super::pull_lines::{hunks, line, spot};

/// The annotation of what is being written.
pub const DRAFT: &str = "draft";

/// One excerpt: the page, and the stop and lines it quotes.
pub type At = (String, String);

/// What an excerpt is called within a page, as the web app keys it.
#[must_use]
pub fn name(stop: usize, excerpt: &Excerpt) -> String {
    format!(
        "{stop}:{}:{}:{}-{}",
        excerpt.path, excerpt.side, excerpt.start, excerpt.end
    )
}

/// What a file that a stop lists without an excerpt of it is called within a page.
#[must_use]
pub fn file_name(stop: usize, path: &str) -> String {
    format!("{stop}:file:{path}")
}

/// One diff a stop can draw: an excerpt's, or that of a file unfolded under them.
struct Part {
    at: At,
    path: String,
    excerpt: Option<Excerpt>,
}

/// Lines added and removed in a file.
pub type Stat = (usize, usize);

/// The diff drawn for an excerpt, or a file.
pub struct Drawn {
    pub view: DiffState,
    file: FileDiff,
    /// Lines shown, of those the file's diff has.
    pub shown: usize,
    pub total: usize,
    /// The columns of its longest line: it is read by scrolling sideways.
    pub columns: usize,
}

pub struct Draft {
    /// Which draft this is, for what helps with writing in its field.
    pub id: u32,
    /// The ends, as they were chosen.
    range: (LineRef, LineRef),
    path: String,
    old_path: Option<String>,
    position: Position,
    start: Option<Position>,
    /// The head of the diff the lines were chosen in.
    head: Option<String>,
    quoted: review::Excerpt,
    pub text: TextEdit,
}

impl Draft {
    /// `path:line`.
    #[must_use]
    pub fn place(&self) -> String {
        let line = line(self.position.spot()).line;
        format!("{}:{line}", self.path)
    }
}

#[derive(Default)]
pub struct State {
    drawn: HashMap<At, Drawn>,
    /// The files that are unfolded.
    open: HashSet<At>,
    /// Of each file a stop lists, once the diff has it.
    stats: HashMap<At, Stat>,
    /// Kept while the page is elsewhere: what was typed is not lost.
    drafts: HashMap<At, Draft>,
    /// The number of the last draft.
    made: u32,
}

/// Columns a line takes, a tab to the next stop of four and a wide letter as two.
fn columns(text: &str) -> usize {
    text.chars().fold(0, |at, letter| match letter {
        '\t' => at + 4 - at % 4,
        letter if u32::from(letter) >= 0x2e80 => at + 2,
        _ => at + 1,
    })
}

/// An excerpt's diff, and how many lines of how many it shows.
type Cut = (FileDiff, usize, usize);

/// A line of a diff drawn here is shown whole, as in the web app (`lineDiffType: none`).
fn plain(file: &mut FileDiff) {
    for line in file.hunks.iter_mut().flat_map(|hunk| &mut hunk.lines) {
        line.changes.clear();
        line.pair = None;
    }
}

/// The lines of `source` that `excerpt` shows, as a file's diff of their own, and how many of
/// how many.
fn cut(source: &FileDiff, excerpt: &Excerpt) -> Option<Cut> {
    let rows: Vec<Row> = { source.hunks.iter().enumerate() }
        .flat_map(|(at, hunk)| hunk.lines.iter().map(move |line| (at, line)))
        .map(|(hunk, line)| Row {
            old: line.old.map(u64::from),
            new: line.new.map(u64::from),
            hunk,
        })
        .collect();
    let shown = pull_guide::excerpt_rows(&rows, excerpt);
    if shown.is_empty() {
        return None;
    }
    let mut file = source.clone();
    file.hunks = pull_guide::pieces(&hunks(source), &shown)
        .into_iter()
        .map(|piece| {
            let mut hunk = source.hunks[piece.hunk].clone();
            hunk.lines = hunk.lines[piece.lines].to_vec();
            hunk.old_start = piece.old_start;
            hunk.old_count = piece.old_count;
            hunk.new_start = piece.new_start;
            hunk.new_count = piece.new_count;
            hunk
        })
        .collect();
    plain(&mut file);
    Some((file, shown.len(), rows.len()))
}

/// All of a file's diff, where it has lines.
fn whole(mut file: FileDiff) -> Option<Cut> {
    let lines: usize = file.hunks.iter().map(|hunk| hunk.lines.len()).sum();
    plain(&mut file);
    (lines > 0).then_some((file, lines, lines))
}

impl Main {
    #[must_use]
    pub fn guide_drawn(&self, at: &At) -> Option<&Drawn> {
        self.pull_guide.lines.drawn.get(at)
    }

    pub(crate) fn guide_drawn_mut(&mut self, at: &At) -> Option<&mut Drawn> {
        self.pull_guide.lines.drawn.get_mut(at)
    }

    #[must_use]
    pub fn guide_draft(&self, at: &At) -> Option<&Draft> {
        self.pull_guide.lines.drafts.get(at)
    }

    pub(crate) fn guide_draft_mut(&mut self, at: &At) -> Option<&mut TextEdit> {
        Some(&mut self.pull_guide.lines.drafts.get_mut(at)?.text)
    }

    /// The field of the draft with this number, on the shown page.
    pub(crate) fn guide_field(&self, id: u32) -> Option<&TextEdit> {
        let page = self.pull_key()?;
        let mut drafts = self.pull_guide.lines.drafts.iter();
        let (_, draft) = drafts.find(|(at, draft)| at.0 == page && draft.id == id)?;
        Some(&draft.text)
    }

    pub(crate) fn guide_field_mut(&mut self, id: u32) -> Option<&mut TextEdit> {
        let page = self.pull_key()?;
        let mut drafts = self.pull_guide.lines.drafts.iter_mut();
        let (_, draft) = drafts.find(|(at, draft)| at.0 == page && draft.id == id)?;
        Some(&mut draft.text)
    }

    fn guide_stop_at(&self) -> Option<(usize, &Stop)> {
        let at = self.pull_guide_progress().position;
        let guide = self.pull_guide()?.answer.as_ref()?.guide.as_ref()?;
        let at = at.min(guide.stops.len().saturating_sub(1));
        Some((at, guide.stops.get(at)?))
    }

    #[must_use]
    pub fn guide_file_open(&self, at: &At) -> bool {
        self.pull_guide.lines.open.contains(at)
    }

    /// `None` while the diff does not have the file.
    #[must_use]
    pub fn guide_file_stat(&self, at: &At) -> Option<Stat> {
        self.pull_guide.lines.stats.get(at).copied()
    }

    /// Unfolds or folds a file of a stop, on the page it was drawn for.
    pub fn toggle_guide_file(&mut self, at: &At) {
        if self.pull_key().as_ref() != Some(&at.0) {
            return;
        }
        let open = &mut self.pull_guide.lines.open;
        if !open.remove(at) {
            open.insert(at.clone());
            self.draw_guide_lines();
        }
    }

    /// What the shown stop can draw, the files that are folded left out.
    fn guide_parts(&self, page: &str, at: usize, stop: &Stop) -> Vec<Part> {
        let excerpts = stop.excerpts.iter().map(|excerpt| Part {
            at: (page.to_owned(), name(at, excerpt)),
            path: excerpt.path.clone(),
            excerpt: Some(excerpt.clone()),
        });
        let files = pull_guide::other_files(stop)
            .map(|file| Part {
                at: (page.to_owned(), file_name(at, &file.path)),
                path: file.path.clone(),
                excerpt: None,
            })
            .filter(|part| self.guide_file_open(&part.at));
        excerpts.chain(files).collect()
    }

    /// Cuts the diffs of the shown stop out of the diff as it was last read.
    pub(crate) fn draw_guide_lines(&mut self) {
        if self.pull_tab() != Tab::Guide {
            return;
        }
        let (Some(page), Some((at, stop))) = (self.pull_key(), self.guide_stop_at()) else {
            return;
        };
        let parts = self.guide_parts(&page, at, stop);
        let others: Vec<&str> = pull_guide::other_files(stop)
            .map(|file| file.path.as_str())
            .collect();
        let paths: Vec<&str> = { parts.iter() }
            .map(|part| part.path.as_str())
            .chain(others.iter().copied())
            .collect();
        let mut sources = self.pull_sources(&page, &paths);
        let stats: Vec<(At, Option<Stat>)> = { others.iter() }
            .zip(sources.split_off(parts.len()))
            .map(|(path, source)| {
                let stat = source.map(|file| (file.additions(), file.deletions()));
                ((page.clone(), file_name(at, path)), stat)
            })
            .collect();
        let cuts: Vec<(At, Option<Cut>)> = { parts.into_iter() }
            .zip(sources)
            .map(|(part, source)| {
                let found = source.and_then(|source| match &part.excerpt {
                    Some(excerpt) => cut(&source, excerpt),
                    None => whole(source),
                });
                (part.at, found)
            })
            .collect();
        for (key, stat) in stats {
            match stat {
                Some(stat) => self.pull_guide.lines.stats.insert(key, stat),
                None => self.pull_guide.lines.stats.remove(&key),
            };
        }
        for (key, found) in cuts {
            let Some((file, shown, total)) = found else {
                self.pull_guide.lines.drawn.remove(&key);
                continue;
            };
            if (self.pull_guide.lines.drawn.get(&key)).is_some_and(|one| one.file == file) {
                continue;
            }
            let longest = { file.hunks.iter() }
                .flat_map(|hunk| hunk.lines.iter())
                .map(|line| columns(&line.text))
                .max();
            let drawn = Drawn {
                view: DiffState::new(vec![file.clone()]),
                file,
                shown,
                total,
                columns: longest.unwrap_or(0),
            };
            self.pull_guide.lines.drawn.insert(key, drawn);
        }
        self.mark_guide_lines();
    }

    /// Puts the letters of the notes, the waiting comments and what is being written under
    /// their lines.
    pub(crate) fn mark_guide_lines(&mut self) {
        let Some(page) = self.pull_key() else { return };
        let Some((at, stop)) = self.guide_stop_at() else {
            return;
        };
        let mut all = Vec::new();
        for part in self.guide_parts(&page, at, stop) {
            let key = part.at;
            let Some(drawn) = self.pull_guide.lines.drawn.get(&key) else {
                continue;
            };
            let shows = hunks(&drawn.file);
            let mut marks = Vec::new();
            // The letters stand in the excerpts alone, as in the web app.
            if let Some(excerpt) = &part.excerpt {
                let side = if excerpt.side == "old" {
                    Side::Old
                } else {
                    Side::New
                };
                let mut noted = Vec::new();
                for note in stop.notes.iter().filter(|note| note.path == part.path) {
                    let Ok(number) = u32::try_from(note.line) else {
                        continue;
                    };
                    if (excerpt.start..=excerpt.end).contains(&note.line)
                        && !noted.contains(&number)
                    {
                        noted.push(number);
                        let at = LineRef::new(side, number);
                        marks.push(Annotation::new(0, at, format!("note:{number}")));
                    }
                }
            }
            for one in self.pull_held() {
                let under = one.position.spot();
                if one.path == part.path && comments::shows(&shows, under) {
                    marks.push(Annotation::new(0, line(under), format!("held:{}", one.id)));
                }
            }
            if let Some(draft) = self.pull_guide.lines.drafts.get(&key) {
                // Where the lines have gone from the diff, under its first: the words are in
                // reach.
                let under = draft.position.spot();
                let under = if comments::shows(&shows, under) {
                    Some(line(under))
                } else {
                    first_line(&drawn.file)
                };
                if let Some(under) = under {
                    marks.push(Annotation::new(0, under, DRAFT));
                }
            }
            all.push((key, marks));
        }
        for (key, marks) in all {
            if let Some(drawn) = self.pull_guide.lines.drawn.get_mut(&key) {
                drawn.view.set_annotations(marks);
            }
        }
    }

    /// "+" beside a line of an excerpt or an unfolded file, or lines chosen there. One thing
    /// is written at a time under each.
    pub fn start_guide_comment(&mut self, at: &At, chosen: LineRange) {
        if self.pull_key().as_ref() != Some(&at.0) {
            return;
        }
        if let Some(drawn) = self.pull_guide.lines.drawn.get_mut(at) {
            drawn.view.set_selection(None);
        } else {
            return;
        }
        if self.pull_guide.lines.drafts.contains_key(at) {
            return;
        }
        let Some((index, stop)) = self.guide_stop_at() else {
            return;
        };
        let part = { self.guide_parts(&at.0, index, stop).into_iter() }.find(|one| one.at == *at);
        let Some(path) = part.map(|one| one.path) else {
            return;
        };
        let ranged = self
            .pull_page()
            .and_then(|page| page.detail.as_ref())
            .is_some_and(|detail| detail.capabilities.review.range_comment);
        let found = self.pull_source_of(&at.0, &path).and_then(|source| {
            let (from, to) = (spot(chosen.start), spot(chosen.end));
            let hunks = hunks(&source);
            let (position, start) = comments::anchor(&hunks, from, to, ranged)?;
            let quoted = review::excerpt(&hunks, from, to)?;
            Some((position, start, quoted, source.old_path.clone()))
        });
        let Some((position, start, quoted, old_path)) = found else {
            self.notify(
                Notice::error("Can't comment on that selection")
                    .text("Only lines of the diff can be commented on."),
            );
            return;
        };
        let head = self
            .pull_code()
            .and_then(|code| code.read_head())
            .map(str::to_owned);
        self.pull_guide.lines.made += 1;
        let draft = Draft {
            id: self.pull_guide.lines.made,
            range: (chosen.start, chosen.end),
            old_path: old_path.filter(|old| *old != path),
            path,
            position,
            start,
            head,
            quoted,
            text: TextEdit::new(""),
        };
        self.pull_guide.lines.drafts.insert(at.clone(), draft);
        self.mark_guide_lines();
    }

    pub fn cancel_guide_comment(&mut self, at: &At) {
        self.pull_guide.lines.drafts.remove(at);
        self.mark_guide_lines();
    }

    /// "Add to review". Nothing is sent: it waits for the review.
    pub fn hold_guide_comment(&mut self, at: &At) {
        if self.pull_key().as_ref() != Some(&at.0) || !self.pull_takes_lines() {
            return;
        }
        let Some(draft) = self.pull_guide.lines.drafts.get(at) else {
            return;
        };
        if draft.text.text.trim().is_empty() {
            return;
        }
        let held = Held {
            id: String::new(),
            path: draft.path.clone(),
            old_path: draft.old_path.clone(),
            position: draft.position,
            start_position: draft.start,
            body: draft.text.text.trim().to_owned(),
            head: draft.head.clone(),
            unsure: false,
            known: None,
        };
        self.pull_guide.lines.drafts.remove(at);
        self.keep_pull_held(&at.0, held);
    }

    /// "Ask agent": the lines and the words go to the thread's composer. They stay here where
    /// no thread could be had.
    pub fn ask_guide_lines(&mut self, at: &At) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == at.0) else {
            return;
        };
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        let Some(draft) = self.pull_guide.lines.drafts.get(at) else {
            return;
        };
        if draft.text.text.trim().is_empty() {
            return;
        }
        let (from, to) = draft.range;
        let (prompt, records) = pull_guide::lines_asked(
            detail,
            shown.number,
            &draft.path,
            &draft.quoted,
            (spot(from), spot(to)),
            &draft.text.text,
        );
        if self.ask_from_guide(&at.0, &prompt, records) {
            self.cancel_guide_comment(at);
        }
    }
}

fn first_line(file: &FileDiff) -> Option<LineRef> {
    let line = file.hunks.first()?.lines.first()?;
    line.new
        .map(|number| LineRef::new(Side::New, number))
        .or_else(|| line.old.map(|number| LineRef::new(Side::Old, number)))
}
