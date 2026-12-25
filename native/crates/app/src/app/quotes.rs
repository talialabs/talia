//! Quoting a part of an answer into a reply: what "Cite" over a selection does, the chips it leaves
//! in the message field, and what is written about them.
//!
//! The words of a message carry a quote as its link, as in the web app, whose field shows the link
//! as a chip. So the field's text has a chip where the written words have the link: what is kept,
//! put back and sent is [`written`], what is shown is [`put`].

use crate::app::notices::Notice;
use rune::{Mark, MarkRange, TextEdit, Tx, WakeKey};
use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use talia_native_client::composer_tokens::{self, Kind as TokenKind};
use talia_native_client::quotes::{self, Part, Quote};
use talia_native_client::thread::{Item, Kind};

use super::*;

/// What a chip shows of a quote: the web app's is cut off at about this.
const CHIP: usize = 32;

/// How long after the last scroll the buttons over a selection come back, as in the web app.
pub(crate) const SCROLL_RESTS: Millis = 150;
pub(crate) const WAKE: WakeKey = WakeKey::new(32);

#[derive(Default)]
pub struct State {
    /// The id of the server, which a quote names.
    pub environment: String,
    /// What "Cite" would quote: the selected part of an answer of the open thread.
    cited: Option<Quote>,
    /// The last selection, and whether its buttons were closed.
    last: Option<Quote>,
    closed: bool,
    /// The step of the first selected text in its path.
    text: String,
    /// Where the pointer let go of the drag that selected it: the buttons show there.
    release: Option<[f32; 2]>,
    /// The conversation is scrolled: they show again at this time.
    scrolls: Option<Millis>,
    /// How far it is scrolled.
    offset: f32,
    /// The window's size when they first showed. They go when it changes.
    window: std::cell::Cell<Option<(f32, f32)>>,
    /// The selection was made backwards.
    pub backward: bool,
    /// Where the comment of a quote opens.
    pub at: std::cell::Cell<[f32; 2]>,
    pub editor: Option<Editor>,
    /// The chip of a comment on lines whose card is open, and where it was pressed.
    pub peek: Option<(String, [f32; 2])>,
}

impl State {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn release(&self) -> Option<[f32; 2]> {
        self.release
    }

    /// Whether the buttons over a selection show in a window of this size.
    pub(crate) fn shows(&self, window: (f32, f32)) -> bool {
        let first = self.window.get().unwrap_or(window);
        self.window.set(Some(first));
        self.scrolls.is_none() && first == window
    }
}

/// The comment of one chip, while it is written.
pub struct Editor {
    /// Which chip: the link it stands for.
    pub(super) link: String,
    pub quote: Quote,
    pub comment: TextEdit,
    /// Of a chip "Cite" has just made, so that "Cancel" takes it out again: whether a blank was put
    /// before it, and whether one after it.
    new: Option<(bool, bool)>,
    /// "Discard your comment?"
    pub confirming: bool,
    /// The point of the window it belongs to.
    pub at: [f32; 2],
}

impl Editor {
    /// Whether the field says something else than the chip.
    #[must_use]
    pub fn changed(&self) -> bool {
        self.comment.text.trim() != self.quote.comment.as_deref().unwrap_or("").trim()
    }

    #[must_use]
    pub fn too_long(&self) -> bool {
        self.comment.text.encode_utf16().count() > quotes::LONGEST
    }
}

/// What a chip says: the start of a long label.
pub(super) fn chip(label: &str) -> String {
    match label.char_indices().nth(CHIP) {
        Some((end, _)) => format!("{}…", label[..end].trim_end()),
        None => label.to_owned(),
    }
}

/// Where in an answer one of its texts stands, from the keys on the text's path: the Markdown's
/// own (`text:<item>`, or `text:<item>:<n>` behind the `n`th table), the block `b<n>`, the list
/// items `i<n>`, and in a table the row and the cell `c<n>`.
fn place(path: &str, item: &str, text: &str) -> Vec<usize> {
    let key = format!("text:{item}");
    let mut steps = path.split('/');
    let Some(rest) = steps
        .by_ref()
        .find_map(|step| step.strip_prefix(key.as_str()))
    else {
        return Vec::new();
    };
    // An answer with tables is drawn in parts that count their blocks anew.
    let part = rest
        .strip_prefix(':')
        .and_then(|part| part.parse::<usize>().ok());
    let before = part
        .and_then(|part| crate::answer::texts(text).get(part).copied())
        .map_or(0, |words| {
            // The part is a slice of the answer: what stands before it is counted as one text.
            let at = words.as_ptr() as usize - text.as_ptr() as usize;
            quotes::blocks(&text[..at])
        });
    let number = |step: &str, kind: &str| step.strip_prefix(kind)?.parse::<usize>().ok();
    let Some(block) = steps.by_ref().find_map(|step| number(step, "b")) else {
        return Vec::new();
    };
    let mut place = vec![before + block];
    let mut row = None;
    for step in steps {
        // The head of a table, then the rows under it, whether in view or not.
        let body = number(step, "r").or_else(|| number(step, "vr"));
        if step == "th" {
            row = Some(0);
        } else if let Some(body) = body {
            row = Some(body + 1);
        } else if let Some(cell) = number(step, "c") {
            if let Some(row) = row.take() {
                place.extend([row, cell]);
            }
        } else if let Some(item) = number(step, "i") {
            place.push(item);
        }
    }
    place
}

/// The written words of the field: each chip as the link it stands for.
#[must_use]
pub fn written(edit: &TextEdit) -> String {
    written_before(edit, edit.text.len())
}

/// The same of what stands before byte `end` of the field.
pub(super) fn written_before(edit: &TextEdit, end: usize) -> String {
    let mut out = String::with_capacity(end);
    let mut at = 0;
    for (range, link) in edit.pills().filter(|(range, _)| range.end <= end) {
        out.push_str(&edit.text[at..range.start]);
        out.push_str(link);
        at = range.end;
    }
    out.push_str(&edit.text[at..end]);
    out
}

/// What a skill's chip says, for a name the provider offers; none otherwise.
type Skills<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The places of raw words that are chips, in order: each with what its chip says, and whether the
/// words name a file or a skill.
fn chips_of(words: &str, skills: Skills) -> Vec<(Range<usize>, String, bool)> {
    let mut chips: Vec<_> = (quotes::chips(words).into_iter())
        .map(|(range, label)| {
            let quote = quotes::collect(&words[range.clone()]).into_iter().next();
            // A picture or a file of the message says how large it is too.
            let attached = attached_words::chip_label(&words[range.clone()]);
            let label =
                attached.unwrap_or_else(|| chip(&quote.map_or(label, |found| found.quote.label())));
            (range, label, false)
        })
        .collect();
    let quoted = chips.len();
    for token in composer_tokens::tokens(words) {
        let label = match &token.kind {
            TokenKind::File(path) => Some(composer_tokens::base_name(path).to_owned()),
            TokenKind::Skill(name) => skills(name),
        };
        let apart = { chips[..quoted].iter() }
            .all(|(range, ..)| range.end <= token.range.start || range.start >= token.range.end);
        if let Some(label) = label.filter(|_| apart) {
            chips.push((token.range, chip(&label), true));
        }
    }
    chips.sort_by_key(|(range, ..)| range.start);
    chips
}

/// Shows written words in a field: each link to a quote, a file or what else goes with the words
/// as its chip. The caret goes to the end.
pub fn put(edit: &mut TextEdit, words: &str) {
    let mut text = String::with_capacity(words.len());
    let mut chips = Vec::new();
    let mut at = 0;
    // The end of sent words was trimmed: a link to a file may stand at it (`restoreTrailingTokenSpace`).
    let ended = format!("{words} ");
    let found = chips_of(&ended, &|_| None).into_iter();
    for (range, label, _) in found.filter(|(range, ..)| range.end <= words.len()) {
        text.push_str(&words[at..range.start]);
        let from = text.len();
        text.push_str(&label);
        let link = words[range.clone()].to_owned();
        chips.push(MarkRange::new(from..text.len(), Mark::Pill(link)));
        at = range.end;
    }
    text.push_str(&words[at..]);
    edit.replace_text(text);
    if !chips.is_empty() {
        edit.set_marks(chips);
    }
}

/// What of the raw words in a field is to become chips now: none of what is one already, and no
/// file or skill the caret is still in. With `ended` the words are finished, so that one may stand
/// at their end.
fn chips_due(edit: &TextEdit, skills: Skills, ended: bool) -> Vec<(Range<usize>, String)> {
    // After an undo the words stay as they were taken back to.
    if edit.history_len().1 > 0 {
        return Vec::new();
    }
    let text = &*edit.text;
    let may = text.contains(['@', '$', '€', '£', '¥']) || text.contains("](");
    if !may && !text.contains("never print it)") {
        return Vec::new();
    }
    let words = if ended {
        format!("{text} ")
    } else {
        text.to_owned()
    };
    let (caret, _) = edit.range();
    let pills: Vec<Range<usize>> = edit.pills().map(|(range, _)| range).collect();
    let mut due = chips_of(&words, skills);
    due.retain(|(range, _, token)| {
        let typing = *token && !ended && range.start < caret && caret <= range.end;
        let free = { pills.iter() }.all(|pill| pill.end <= range.start || pill.start >= range.end);
        range.end <= text.len() && free && !typing
    });
    due.into_iter()
        .map(|(range, label, _)| (range, label))
        .collect()
}

/// Makes chips of these places, each one step to undo; the selection stays on its words.
fn make_chips(edit: &mut TextEdit, chips: Vec<(Range<usize>, String)>) {
    if chips.is_empty() {
        return;
    }
    let (mut start, mut end) = edit.range();
    for (range, label) in chips.into_iter().rev() {
        let link = edit.text[range.clone()].to_owned();
        let moved = |at: usize| match at {
            at if at >= range.end => at + label.len() - range.len(),
            at if at > range.start => range.start + label.len(),
            at => at,
        };
        (start, end) = (moved(start), moved(end));
        edit.replace_with_pill(range.clone(), link, &label);
    }
    edit.set_selection(start, end);
}

impl Main {
    /// What is written in the message field, as it is kept and sent.
    #[must_use]
    pub fn draft_words(&self) -> String {
        written(&self.draft)
    }

    /// Shows written words in the message field.
    pub(crate) fn set_draft_words(&mut self, words: &str) {
        put(&mut self.draft, words);
        let due = chips_due(
            &self.draft,
            &|name| self.skill_chip(self.thread_row()?, name),
            true,
        );
        make_chips(&mut self.draft, due);
    }

    /// What the chip of `$name` says, if the thread's provider offers such a skill
    /// (`composerSkillMeta`).
    fn skill_chip(&self, thread: &ThreadRow, name: &str) -> Option<String> {
        let skill = self
            .skill_of(thread, name)
            .filter(|skill| skill.user_invocable)?;
        let display = skill.display.as_deref().map(str::trim);
        let label = display.filter(|one| !one.is_empty()).unwrap_or(&skill.name);
        Some(label.to_owned())
    }

    /// The thread's own draft while the field holds something else: a queued message's words, or
    /// the answer to the agent's question. None while the field is the draft.
    pub(super) fn words_aside(&self) -> Option<&str> {
        let answering = || self.asking.as_ref().map(|asking| asking.kept.as_str());
        self.own_words_while_editing().or_else(answering)
    }

    /// [`Main::words_aside`], to be changed.
    pub(super) fn words_aside_mut(&mut self) -> Option<&mut String> {
        if self.editing_queued().is_some() {
            return self.kept_while_editing();
        }
        self.asking.as_mut().map(|asking| &mut asking.kept)
    }

    /// The words of the thread's own draft, wherever they are.
    pub(super) fn own_draft_words(&self) -> String {
        match self.words_aside() {
            Some(words) => words.to_owned(),
            None => self.draft_words(),
        }
    }

    /// Changes the thread's own draft: what is added to the message from elsewhere never goes
    /// into an answer or a queued message's words.
    pub(super) fn in_own_draft(&mut self, change: impl FnOnce(&mut TextEdit)) {
        match self.words_aside_mut() {
            Some(words) => in_words(words, change),
            None => change(&mut self.draft),
        }
    }

    /// Says where something went that is not to be seen in the field.
    pub(super) fn say_kept_aside(&mut self) {
        let after = if self.editing_queued().is_some() {
            "It is kept apart from the queued message and is in the field again after the edit."
        } else if self.asking.is_some() {
            "It is kept apart from your answer and is in the field again after the question."
        } else {
            return;
        };
        self.notify(Notice::info("Added to your message").text(after));
    }

    /// The text selection changed: `parts` of the texts keyed in `paths`, or none while nothing is
    /// selected or the selection is still being dragged.
    ///
    /// `release` is where the pointer let go, if it was dragged. The window tells of an old
    /// selection anew when the texts are drawn again: then its buttons stay where they are, or
    /// closed.
    pub(crate) fn selected(
        &mut self,
        parts: &[(&str, Part)],
        dragging: bool,
        release: Option<[f32; 2]>,
    ) {
        let quote = self.quoted(parts);
        let state = &mut self.quotes;
        if dragging {
            state.last = None;
        }
        // An answer that is still written changes what stands around the selection.
        let place = |quote: &Quote| {
            let at = &quote.selector;
            (quote.message.clone(), at.start, at.end, at.text.clone())
        };
        let same = quote.as_ref().map(place) == state.last.as_ref().map(place);
        let again = release.is_none() && same;
        if quote.is_some() && !again {
            let path = parts.first().map_or("", |(path, _)| path);
            let step = path.split('/').find(|step| step.starts_with("text:"));
            step.unwrap_or_default().clone_into(&mut state.text);
            state.last.clone_from(&quote);
            state.closed = false;
            state.release = release;
            state.scrolls = None;
            state.window.set(None);
        }
        state.cited = quote.filter(|_| !state.closed);
    }

    /// The conversation of this pane is scrolled to `offset`, or only its length changed. When it
    /// moved, the buttons over a selection go until it rests, and then show beside the selection.
    /// True when they went just now.
    pub(crate) fn quote_scrolled(&mut self, offset: f32, now: Millis) -> bool {
        let moved = (offset - self.quotes.offset).abs() > 0.5;
        if moved {
            self.quotes.offset = offset;
        }
        if !moved || self.quotes.cited.is_none() {
            return false;
        }
        self.quotes.release = None;
        self.quotes.scrolls.replace(now + SCROLL_RESTS).is_none()
    }

    /// Whether they show again now, and when they will.
    pub(crate) fn quote_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let due = self.quotes.scrolls.filter(|due| *due > now);
        let rests = self.quotes.scrolls.is_some() && due.is_none();
        self.quotes.scrolls = due;
        (rests, due)
    }

    /// A quote of what is selected, if it is all of one answer.
    fn quoted(&self, parts: &[(&str, Part)]) -> Option<Quote> {
        let thread = self.thread()?;
        let (first, _) = parts.first()?;
        // The texts of an answer are keyed after its item.
        let of = |path: &str, item: &Item| {
            path.split('/').any(|step| {
                let rest = step.strip_prefix("text:").and_then(|key| {
                    let rest = key.strip_prefix(item.id.as_str())?;
                    (rest.is_empty() || rest.starts_with(':')).then_some(())
                });
                rest.is_some()
            })
        };
        let item = thread.items.iter().find(|item| of(first, item))?;
        let (Kind::Assistant { text, .. } | Kind::SentMessage(text)) = &item.kind else {
            return None;
        };
        if !parts.iter().all(|(path, _)| of(path, item)) {
            return None;
        }
        let places: Vec<Vec<usize>> = { parts.iter() }
            .map(|(path, _)| place(path, &item.id, text))
            .collect();
        let parts: Vec<Part> = { parts.iter().zip(&places) }
            .map(|((_, part), place)| Part { place, ..*part })
            .collect();
        Some(Quote {
            environment: self.quotes.environment.clone(),
            thread: thread.id.clone(),
            message: item.quoted_as()?.to_owned(),
            selector: self.selector(text, &parts)?,
            comment: None,
        })
    }

    /// What "Cite" would quote now.
    #[must_use]
    pub fn citable(&self) -> Option<&Quote> {
        let quote = self.quotes.cited.as_ref()?;
        (Some(quote.thread.as_str()) == self.thread_id()).then_some(quote)
    }

    /// The buttons over the selection go; the words stay selected.
    pub(crate) fn leave_selection(&mut self) {
        self.quotes.cited = None;
        self.quotes.closed = true;
    }

    /// "Cite selection in composer": the quote goes into the field at the caret, and its comment
    /// opens at `at`.
    pub fn cite(&mut self, at: [f32; 2]) {
        let Some(quote) = self.citable().filter(|quote| !quote.too_long()).cloned() else {
            return;
        };
        if !self.takes_quote() {
            let notice = Notice::warning("The composer is not ready");
            self.notify(notice.text(
                "Try citing the selection after the connection or pending input is resolved.",
            ));
            return;
        }
        self.quotes.cited = None;
        self.close_comment();
        let (caret, _) = self.draft.range();
        let words = self.draft_words();
        let in_words = written_before(&self.draft, caret).len();
        let (range, lead, link) = quotes::insertion(&words, in_words, &quote);
        // A blank that stood after the caret is taken over by the one after the chip.
        let replaces = range.len();
        self.draft.set_selection(caret, caret + replaces);
        if !lead.is_empty() {
            self.draft.insert(lead);
        }
        self.draft.insert_pill(link.clone(), &chip(&quote.label()));
        self.draft.insert(" ");
        self.quotes.editor = Some(Editor {
            link,
            quote,
            comment: TextEdit::new(""),
            new: Some((!lead.is_empty(), replaces == 0)),
            confirming: false,
            at,
        });
    }

    /// Puts a link into the message field at the caret, as a chip that says `label`.
    pub(super) fn insert_reference(&mut self, link: &str, label: &str) {
        self.close_comment();
        self.in_own_draft(|draft| {
            let (caret, _) = draft.range();
            let words = written(draft);
            let in_words = written_before(draft, caret).len();
            let (range, lead) = quotes::reference_insertion(&words, in_words);
            draft.set_selection(caret, caret + range.len());
            if !lead.is_empty() {
                draft.insert(lead);
            }
            draft.insert_pill(link.to_owned(), &chip(label));
            draft.insert(" ");
        });
        self.say_kept_aside();
    }

    /// Whether the field takes words now.
    pub(crate) fn takes_quote(&self) -> bool {
        let asked = self.question().zip(self.ask());
        let Some((asked, ask)) = asked else {
            return true;
        };
        let question = asked.questions.get(ask.index);
        !ask.responding && question.is_none_or(|one| one.allow_custom_answer != Some(false))
    }

    /// A press on a quote's chip opens its comment. False for a chip of something else.
    pub fn open_comment(&mut self, link: &str, at: [f32; 2]) -> bool {
        let Some(found) = quotes::collect(link).into_iter().next() else {
            return self.peek_line_comment(link, at) || self.peek_annotation(link, at);
        };
        self.close_comment();
        self.quotes.peek = None;
        let said = found.quote.comment.clone().unwrap_or_default();
        let mut comment = TextEdit::new(said.as_str());
        comment.set_caret(said.len());
        self.quotes.editor = Some(Editor {
            link: link.to_owned(),
            quote: found.quote,
            comment,
            new: None,
            confirming: false,
            at,
        });
        true
    }

    /// "Save": the chip takes the comment, and the caret stands after it. False while the comment
    /// is too long.
    pub fn save_comment(&mut self) -> bool {
        let Some(editor) = &self.quotes.editor else {
            return false;
        };
        if editor.too_long() {
            return false;
        }
        let next = editor.quote.with_comment(&editor.comment.text);
        let (was, changed) = (editor.link.clone(), editor.changed());
        let found = { self.draft.pills() }.find(|(_, link)| *link == editor.link);
        let range = found.map(|(range, _)| range);
        if let Some(range) = range
            && (editor.changed() || editor.new.is_some())
        {
            if editor.changed() {
                self.draft
                    .replace_with_pill(range.clone(), next.link(), &chip(&next.label()));
            }
            let end = self.draft.pills().find(|(one, _)| one.start == range.start);
            let end = end.map_or(range.end, |(one, _)| one.end);
            // After the blank that ends the words; in the middle of them, before it.
            let caret = end + usize::from(self.draft.text[end..] == *" ");
            self.draft.set_caret(caret);
        }
        self.quotes.editor = None;
        if changed {
            self.comment_moved(&was, &next);
        }
        true
    }

    /// Gives the chip with this link another comment. False when the field has no such chip.
    pub(super) fn replace_chip(&mut self, link: &str, next: &Quote) -> bool {
        let found = { self.draft.pills() }.find(|(_, one)| *one == link);
        let Some(range) = found.map(|(range, _)| range) else {
            return false;
        };
        let (start, end) = self.draft.range();
        let after = self.draft.text.len() - end.max(start).max(range.end);
        self.draft
            .replace_with_pill(range, next.link(), &chip(&next.label()));
        let caret = self.draft.text.len().saturating_sub(after);
        self.draft.set_caret(caret);
        true
    }

    /// "Cancel", or Escape: asks before it throws away what was written.
    pub fn cancel_comment(&mut self) {
        let Some(editor) = &mut self.quotes.editor else {
            return;
        };
        if editor.changed() && !editor.confirming {
            editor.confirming = true;
        } else {
            self.discard_comment();
        }
    }

    /// "Keep editing".
    pub fn keep_comment(&mut self) {
        if let Some(editor) = &mut self.quotes.editor {
            editor.confirming = false;
        }
    }

    /// "Discard": a chip that "Cite" has just made goes with it.
    pub fn discard_comment(&mut self) {
        self.cancel_comment_dictation();
        let Some(editor) = self.quotes.editor.take() else {
            return;
        };
        let Some((before, after)) = editor.new else {
            return;
        };
        let found = { self.draft.pills() }.find(|(_, link)| *link == editor.link);
        let Some((range, _)) = found else {
            return;
        };
        let text = &self.draft.text;
        let from = range.start - usize::from(before && text[..range.start].ends_with(' '));
        let to = range.end + usize::from(after && text[range.end..].starts_with(' '));
        self.draft.set_selection(from, to);
        self.draft.insert("");
    }

    /// A press beside the popover, or another thread: what was written is kept.
    pub fn close_comment(&mut self) {
        self.comment_closes();
        let Some(editor) = &self.quotes.editor else {
            return;
        };
        if !editor.changed() {
            self.quotes.editor = None;
        } else {
            // Too long a comment keeps the popover open.
            self.save_comment();
        }
    }

    /// A press beside the popover. While it is dictated, it stays until it has the words.
    pub fn dismiss_comment(&mut self) {
        if !self.comment_waits(false) {
            self.close_comment();
        }
    }

    /// "Save", and "Save and send".
    pub fn submit_comment(&mut self, send: bool, tx: &mut Tx) {
        if self.comment_waits(send) {
            return;
        }
        if send {
            self.send_comment(tx);
        } else {
            self.save_comment();
        }
    }

    /// Leaving the thread: what was written about a quote goes with the draft.
    pub(super) fn leave_quotes(&mut self) {
        self.close_comment();
        self.quotes.editor = None;
        self.quotes.cited = None;
        self.quotes.peek = None;
    }

    /// "Save and send".
    pub fn send_comment(&mut self, tx: &mut Tx) {
        if self.save_comment() && !self.holds_linked() {
            self.send(tx);
        }
    }

    /// Links, files and skills that stand in the field as words become chips, as in the web app's
    /// editor.
    pub(crate) fn chips_for_links(&mut self) {
        let due = chips_due(
            &self.draft,
            &|name| self.skill_chip(self.thread_row()?, name),
            false,
        );
        make_chips(&mut self.draft, due);
    }

    /// The same in the field of a side chat or a subagent.
    pub(crate) fn chips_in_side(&mut self, thread: &str) {
        let Some(field) = self.side_chat(thread).map(|chat| &chat.field) else {
            return;
        };
        let row = self.view.shell.thread(thread);
        let due = chips_due(field, &|name| self.skill_chip(row?, name), false);
        if let Some(field) = self.side_field(thread) {
            make_chips(field, due);
        }
    }
}

/// Changes written words that are in no field, as if they were in one.
pub(super) fn in_words(words: &mut String, change: impl FnOnce(&mut TextEdit)) {
    let mut edit = TextEdit::new("");
    put(&mut edit, words);
    change(&mut edit);
    *words = written(&edit);
}

thread_local! {
    /// The links of the chips this app has put on the clipboard.
    static COPIED: RefCell<HashSet<String>> = RefCell::default();
}

/// What a copy or a cut takes for a chip: its source, which pastes as a chip again.
pub(crate) fn copy_of(link: &str) -> Option<String> {
    COPIED.with_borrow_mut(|copied| copied.insert(link.to_owned()));
    Some(link.to_owned())
}

/// What stands in place of pasted words that another program wrote and that would hide something
/// in a chip. None where they are pasted as they are.
pub(crate) fn foreign(text: &str) -> Option<String> {
    let ours = |link: &str| COPIED.with_borrow(|copied| copied.contains(link));
    composer_tokens::foreign_paste(text, &ours)
}

/// The links in a field that are not chips yet become chips, where no skills are known.
pub(crate) fn links_to_chips(edit: &mut TextEdit) {
    let due = chips_due(edit, &|_| None, false);
    make_chips(edit, due);
}
