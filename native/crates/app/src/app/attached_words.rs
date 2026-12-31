//! A picture or a file stands in the words of the message it goes with, as a chip at the place
//! where it was put (`insertAttachmentReferences` in `useComposerAttachmentIntake.ts`). The words
//! carry its link; what it is stays with the message's other attachments.
//!
//! The chip and the attachment are one thing to the person: with the chip taken out of the words
//! the attachment goes, and with the chip back, after an undo or a paste, it is back.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use rune::{Icon, PillStyle, Pixels, TextEdit};
use talia_native_client::attached::{bytes, words};
use talia_native_client::browser_draw;
use talia_native_client::forks::aside;
use talia_native_client::places::files::{File, Upload};
use talia_native_client::quotes::{labelled, reference_insertion};
use talia_native_client::raw_audio::voice_duration;
use talia_native_client::send::Picture;
use talia_native_client::shell::ThreadRow;

use super::Main;
use super::answer_files::is_answer_key;
use super::notices::Notice;
use super::quotes::{written, written_before};
use super::turns::is_edit_key;
use crate::look::Look;
use crate::project_setup_view::icon as project_icon;
use crate::{file_icons, icons};
use talia_native_client::report_box::WRITING;

/// How many attachments whose chips were deleted are kept for an undo.
const GONE: usize = 20;
/// The longest name on a chip (`middleTruncateAttachmentName`).
const NAME: usize = 36;
const NAME_END: usize = 14;

/// An attachment that left the message with its chip.
pub(crate) struct Gone {
    thread: String,
    /// Where it stood among its like.
    at: usize,
    what: What,
}

#[derive(Clone)]
enum What {
    Picture(Picture),
    File(File),
}

impl What {
    fn id(&self) -> String {
        match self {
            Self::Picture(picture) => words::picture_id(picture),
            Self::File(file) => words::file_id(file),
        }
    }
}

/// What this app knows of an attachment that words name.
struct Known {
    label: String,
    /// Its chip has stood in a field, so that one without it was taken out.
    placed: bool,
}

thread_local! {
    /// By the id in the link. A field shows words in many places that know nothing of the
    /// message's attachments, and the chip is to say the same in all of them.
    static KNOWN: RefCell<HashMap<String, Known>> = RefCell::default();
}

/// A long name without its middle: the end tells what kind of file it is.
fn shortened(name: &str) -> String {
    let letters: Vec<char> = name.chars().collect();
    if letters.len() <= NAME {
        return name.to_owned();
    }
    let start: String = letters[..NAME - 1 - NAME_END].iter().collect();
    let end: String = letters[letters.len() - NAME_END..].iter().collect();
    format!("{start}…{end}")
}

fn label(name: &str, size: u64) -> String {
    format!("{} · {}", shortened(name), bytes(size))
}

fn note(id: String, label: String) {
    KNOWN.with_borrow_mut(|known| {
        let placed = known.get(&id).is_some_and(|one| one.placed);
        known.insert(id, Known { label, placed });
    });
}

fn note_picture(picture: &Picture) {
    if !picture.id.is_empty() {
        let size = picture.bytes.len() as u64;
        note(words::picture_id(picture), label(&picture.name, size));
    }
}

fn note_file(file: &File) {
    if !file.id.is_empty() {
        let voice = voice_duration(&file.name, file.mime, file.bytes.len()).is_some();
        let label = if voice {
            "Voice".to_owned()
        } else {
            label(&file.name, file.size())
        };
        note(words::file_id(file), label);
    }
}

/// Attachments that were read from disk: said before the words that name them are shown.
pub(crate) fn note_all(pictures: &[Picture], files: &[File]) {
    pictures.iter().for_each(note_picture);
    files.iter().for_each(note_file);
}

/// What the chip of this link says, if it stands for a picture or a file of a message; it is in a
/// field from now on.
pub(crate) fn chip_label(link: &str) -> Option<String> {
    let id = words::named(link)?;
    KNOWN.with_borrow_mut(|known| {
        let one = known.get_mut(id)?;
        one.placed = true;
        Some(one.label.clone())
    })
}

fn was_placed(id: &str) -> bool {
    KNOWN.with_borrow(|known| known.get(id).is_some_and(|one| one.placed))
}

/// The byte of the field at which `end` bytes of its written words stand before it.
fn in_field(edit: &TextEdit, end: usize) -> usize {
    let (mut field, mut words) = (0, 0);
    for (range, link) in edit.pills() {
        let plain = range.start - field;
        if end <= words + plain {
            return field + (end - words);
        }
        words += plain + link.len();
        field = range.end;
        if end <= words {
            return field;
        }
    }
    (field + (end - words)).min(edit.text.len())
}

/// Puts the chip of `link` into the field: behind the words `after` where the field still begins
/// with them, else at the caret. The caret stays with the words it was in. Returns the words that
/// stand before what comes next to it.
fn put_chip(edit: &mut TextEdit, link: &str, after: &str) -> String {
    let now = written(edit);
    let (start, end) = edit.range();
    let at = if now.starts_with(after) {
        in_field(edit, after.len())
    } else {
        start
    };
    let in_words = written_before(edit, at).len();
    let (range, lead) = reference_insertion(&now, in_words);
    let label = chip_label(link).unwrap_or_else(|| "file".to_owned());
    let before = edit.text.len();
    edit.set_selection(at, at + range.len());
    if !lead.is_empty() {
        edit.insert(lead);
    }
    edit.insert_pill(link.to_owned(), &label);
    edit.insert(" ");
    let (behind, _) = edit.range();
    let grown = edit.text.len() - before;
    let moved = |one: usize| match one {
        one if one < at => one,
        one if one == at => behind,
        one => (one + grown).max(behind),
    };
    let (start, end) = (moved(start), moved(end));
    edit.set_selection(start, end);
    written_before(edit, behind)
}

/// Takes every chip of `id` out of the field, as one deletes them by hand.
fn take_chips(edit: &mut TextEdit, id: &str) {
    let of_it = |link: &str| words::named(link) == Some(id);
    let chips: Vec<Range<usize>> = { edit.pills() }
        .filter(|(_, link)| of_it(link))
        .map(|(range, _)| range)
        .collect();
    let (mut start, mut end) = edit.range();
    for chip in chips.into_iter().rev() {
        let cut = words::cut(&edit.text, chip);
        let moved = |one: usize| match one {
            one if one >= cut.end => one - cut.len(),
            one => one.min(cut.start),
        };
        (start, end) = (moved(start), moved(end));
        edit.set_selection(cut.start, cut.end);
        edit.insert("");
    }
    edit.set_selection(start, end);
}

/// Writes the plain names of these attachments in place of their chips, and returns them.
fn chips_to_names(edit: &mut TextEdit, lost: &HashSet<String>) -> Vec<String> {
    let chips: Vec<(Range<usize>, String)> = { edit.pills() }
        .filter(|(_, link)| words::named(link).is_some_and(|id| lost.contains(id)))
        .map(|(range, link)| (range, labelled(link)))
        .collect();
    let (mut start, mut end) = edit.range();
    for (chip, name) in chips.iter().rev() {
        let moved = |one: usize| match one {
            one if one >= chip.end => one - chip.len() + name.len(),
            one => one.min(chip.start),
        };
        (start, end) = (moved(start), moved(end));
        edit.set_selection(chip.start, chip.end);
        edit.insert(name);
    }
    edit.set_selection(start, end);
    chips.into_iter().map(|(_, name)| name).collect()
}

/// How the chips of a message's attachments look now, for one drawing of its field.
#[derive(Default)]
pub(crate) struct Signs {
    /// By the id of the picture or the file.
    attached: HashMap<String, Sign>,
    /// Those of threads.
    threads: Vec<(Arc<ThreadRow>, Sign)>,
}

struct Sign {
    picture: Option<Pixels>,
    icon: &'static Icon,
    fg: Option<rune::Color>,
}

impl Signs {
    fn of(&self, link: &str) -> Option<&Sign> {
        if let Some(id) = aside::linked(link) {
            let mut threads = self.threads.iter();
            let found = threads.find(|(row, _)| aside::names(id, &row.id));
            return found.map(|(_, sign)| sign);
        }
        self.attached.get(words::named(link)?)
    }

    pub(crate) fn picture(&self, link: &str) -> Option<Pixels> {
        self.of(link)?.picture.clone()
    }

    pub(crate) fn style(&self, link: &str) -> PillStyle {
        let Some(sign) = self.of(link) else {
            return PillStyle::new();
        };
        let style = PillStyle::new().icon(sign.icon);
        sign.fg.map_or(style, |fg| style.fg(fg))
    }
}

impl Main {
    /// The signs of the chips in `field`, which is that of `thread`: a picture is seen small, a file
    /// by its type, one that is on its way up is pale, and one that did not arrive is red. A thread
    /// has the icon of its project.
    pub(crate) fn attached_signs(&self, look: &Look, thread: &str, field: &TextEdit) -> Signs {
        let pictures = self.pictures_for(thread).iter().map(|picture| {
            let sign = Sign {
                picture: self.thumbnail(picture).cloned(),
                icon: &icons::PICTURE,
                fg: None,
            };
            (words::picture_id(picture), sign)
        });
        let files = self.files_for(thread).iter().map(|file| {
            let voice = voice_duration(&file.name, file.mime, file.bytes.len()).is_some();
            let (icon, fg) = match &file.upload {
                Upload::Failed(_) => (&icons::WARNING, Some(look.failed)),
                state => {
                    let icon = match voice {
                        true => &icons::AUDIO_LINES,
                        false => file_icons::sign_of(&file.name).unwrap_or(&icons::FILE),
                    };
                    (icon, (*state == Upload::UnderWay).then_some(look.muted))
                }
            };
            let sign = Sign {
                picture: None,
                icon,
                fg,
            };
            (words::file_id(file), sign)
        });
        let threads = field.pills().filter_map(|(_, link)| {
            let id = aside::linked(link)?;
            let mut rows = self.view.shell.threads.iter();
            let row = rows.find(|row| aside::names(id, &row.id))?;
            let picture = project_icon::mark(look, self, self.project_of_thread(&row.id)?);
            let sign = Sign {
                picture,
                icon: &icons::MESSAGES,
                fg: None,
            };
            Some((Arc::clone(row), sign))
        });
        Signs {
            threads: threads.collect(),
            attached: pictures.chain(files).collect(),
        }
    }

    /// A press on the chip of an attachment: a picture opens large, a file opens beside the
    /// conversation, and one that did not arrive is sent up again. False for another chip.
    pub fn open_attached(&mut self, thread: &str, link: &str) -> bool {
        let Some(id) = words::named(link) else {
            return false;
        };
        let mut pictures = self.pictures_for(thread).iter();
        if let Some(at) = pictures.position(|one| words::picture_id(one) == id) {
            self.open_draft_picture(thread, at);
            return true;
        }
        let mut files = self.files_for(thread).iter();
        let Some(file) = files.find(|one| words::file_id(one) == id) else {
            return false;
        };
        let (tag, name) = (file.tag, file.name.clone());
        match file.upload.clone() {
            Upload::Failed(_) => self.retry_file(thread, tag),
            Upload::Done(upload) => self.open_attachment(&upload, &name),
            Upload::UnderWay => {}
        }
        true
    }

    /// The words of the thread's message, and those before the caret in them.
    pub(crate) fn words_at_caret(&self, thread: &str) -> (String, String) {
        let shown = self.pane_of(thread).and_then(|pane| {
            self.with_pane(pane, |main| match main.words_aside() {
                Some(words) => (words.to_owned(), words.to_owned()),
                None => {
                    let (caret, _) = main.draft.range();
                    (main.draft_words(), written_before(&main.draft, caret))
                }
            })
        });
        if let Some(shown) = shown {
            return shown;
        }
        if let Some(words) = self.side_words_aside(thread) {
            return (words.to_owned(), words.to_owned());
        }
        if let Some(chat) = self.side_chat(thread) {
            let (caret, _) = chat.field.range();
            return (written(&chat.field), written_before(&chat.field, caret));
        }
        let words = self.drafts.get(thread).cloned().unwrap_or_default();
        (words.clone(), words)
    }

    /// Where a picture that is attached now is to stand: behind these words. None where the
    /// message says nothing yet: the picture is then only shown with it, as in the web app.
    pub(crate) fn picture_place(&self, thread: &str) -> Option<String> {
        let (words, before) = self.words_at_caret(thread);
        words::says_something(&words).then_some(before)
    }

    /// Changes the words of the thread's message, wherever they are kept. A message that waits to
    /// be sent goes with the change, and so does one that came back.
    fn change_words_of(&mut self, thread: &str, change: impl FnOnce(&mut TextEdit)) {
        let before = self.words_at_caret(thread).0;
        if self.pane_of(thread).is_none() && self.side_chat(thread).is_some() {
            self.in_side_words(thread, change);
        } else {
            self.in_message_of(thread, |main| main.in_own_draft(change));
        }
        let after = self.words_at_caret(thread).0;
        self.held_says(thread, &before, &after);
        self.came_back_says(thread, &before, &after);
    }

    /// A picture that was attached without an id gets one, by which words can name it.
    pub(crate) fn name_picture(&mut self, picture: Picture) -> Picture {
        let id = match browser_draw::drawn(&picture.name) {
            _ if !picture.id.is_empty() => return picture,
            Some(id) => id.to_owned(),
            None => self.uuid(),
        };
        Picture { id, ..picture }
    }

    /// Puts the chip of a picture that has just been attached behind the words `after`. The mark
    /// of a drawing stands in the words already.
    pub(crate) fn place_picture(&mut self, thread: &str, picture: &Picture, after: Option<&str>) {
        note_picture(picture);
        if browser_draw::drawn(&picture.name).is_some() {
            return;
        }
        if let Some(after) = after {
            self.put_link(
                thread,
                &words::picture_link(&picture.id, &picture.name),
                after,
            );
        }
    }

    /// The same of a file, which always has a chip: without words to stand behind, at the caret.
    pub(crate) fn place_file(&mut self, thread: &str, file: &File, after: Option<&str>) {
        note_file(file);
        let link = words::file_link(file);
        match after {
            Some(after) => self.put_link(thread, &link, after),
            None => self.put_link(thread, &link, &self.words_at_caret(thread).1),
        }
    }

    fn put_link(&mut self, thread: &str, link: &str, after: &str) {
        // The edit of a queued message shows what it adds beside its words, which are no draft.
        // Neither has an answer or the report box, which show what is attached over their words.
        if is_edit_key(thread) || is_answer_key(thread) || thread == WRITING {
            return;
        }
        let mut then = String::new();
        self.change_words_of(thread, |edit| then = put_chip(edit, link, after));
        self.field.coming.moved(thread, after, &then);
    }

    /// Whether the field shows this file as a chip, which then says what a row would.
    pub(crate) fn stands_in_words(&self, thread: &str, file: &File) -> bool {
        let of_it = |edit: &TextEdit| {
            let id = words::file_id(file);
            let mut chips = edit.pills();
            chips.any(|(_, link)| words::named(link) == Some(&*id))
        };
        if self.thread_id() == Some(thread) {
            return self.words_aside().is_none() && of_it(&self.draft);
        }
        let chat = self.side_chat(thread);
        self.side_words_aside(thread).is_none() && chat.is_some_and(|chat| of_it(&chat.field))
    }

    /// The person has changed the words in the field of `thread`: the attachments whose chips
    /// they took out go, and those of chips that are there again come back.
    pub(crate) fn follow_chips(&mut self, thread: &str) {
        let of_field = |edit: &TextEdit| {
            let named: HashSet<String> = { edit.pills() }
                .filter_map(|(_, link)| words::named(link).map(str::to_owned))
                .collect();
            (named, written(edit), edit.history_len().1 > 0)
        };
        // An answer and a queued message's words are not the message.
        let named = if self.thread_id() == Some(thread) {
            self.words_aside().is_none().then(|| of_field(&self.draft))
        } else {
            let chat = self.side_chat(thread);
            let chat = chat.filter(|_| self.side_words_aside(thread).is_none());
            chat.map(|chat| of_field(&chat.field))
        };
        let Some((named, said, undone)) = named else {
            return;
        };
        // A link that is no chip, as one in a block of code, still names what it stands for.
        let left = |id: &str| was_placed(id) && !said.contains(id);
        let mut gone = Vec::new();
        for (at, picture) in self.pictures_for(thread).iter().enumerate() {
            if left(&words::picture_id(picture)) {
                gone.push((at, What::Picture(picture.clone())));
            }
        }
        for (at, file) in self.files_for(thread).iter().enumerate() {
            if left(&words::file_id(file)) {
                gone.push((at, What::File(file.clone())));
            }
        }
        for (at, what) in gone.into_iter().rev() {
            self.attachment_aside(thread, at, what);
        }
        let here: HashSet<String> = (self.pictures_for(thread).iter().map(words::picture_id))
            .chain(self.files_for(thread).iter().map(words::file_id))
            .collect();
        let mut lost = named;
        lost.retain(|id| !here.contains(id) && !self.fetch_attached(thread, id));
        // After an undo the words stay as they were taken back to, else one could not go further.
        if !lost.is_empty() && !undone {
            self.name_only(thread, &lost);
        }
    }

    /// The chips of these attachments, which this app does not have, become their plain names: a
    /// chip says that something goes with the message.
    fn name_only(&mut self, thread: &str, lost: &HashSet<String>) {
        let mut names = Vec::new();
        self.change_words_of(thread, |edit| names = chips_to_names(edit, lost));
        let what = format!("Not attached: {}", names.join(", "));
        self.notify(Notice::error(what).text("Only the name is left in your message."));
    }

    /// Takes an attachment out of the message and keeps it for an undo.
    fn attachment_aside(&mut self, thread: &str, at: usize, mut what: What) {
        match &mut what {
            What::Picture(_) => {
                if let Some(kept) = self.field.pictures.get_mut(thread) {
                    kept.remove(at);
                }
            }
            What::File(file) => {
                self.drop_file(thread, file.tag);
                // The server's copy goes now, as when it is taken away for good. What comes back is
                // sent up anew; without its bytes that copy is the only one, and stays until then.
                self.release_sent_anew(std::slice::from_ref(file));
                if !file.bytes.is_empty() {
                    file.upload = Upload::UnderWay;
                }
            }
        }
        let id = what.id();
        self.field.gone.retain(|one| one.what.id() != id);
        self.field.gone.push(Gone {
            thread: thread.to_owned(),
            at,
            what,
        });
        if self.field.gone.len() > GONE {
            let oldest = self.field.gone.remove(0);
            self.let_attachment_go(oldest);
        }
    }

    fn let_attachment_go(&mut self, one: Gone) {
        if let What::File(file) = one.what {
            self.release_uploads(&[file]);
        }
    }

    /// The thread is gone: nothing of its message comes back.
    pub(crate) fn forget_gone(&mut self, thread: &str) {
        let gone = &mut self.field.gone;
        let of_it: Vec<Gone> = gone.extract_if(.., |one| one.thread == thread).collect();
        for one in of_it {
            self.let_attachment_go(one);
        }
    }

    /// The files that an undo can still bring back.
    pub(crate) fn gone_files(&self) -> impl Iterator<Item = &File> {
        self.field.gone.iter().filter_map(|one| match &one.what {
            What::File(file) => Some(file),
            What::Picture(_) => None,
        })
    }

    /// The attachment of a chip that is in the message without it: the one that was taken out, or
    /// a copy of the one another message has. False where this app has none by that id, or the
    /// message has no room for it.
    fn fetch_attached(&mut self, thread: &str, id: &str) -> bool {
        if !self.room_for(thread) {
            return false;
        }
        let mut gone = self.field.gone.iter();
        let (at, what) = if let Some(at) = gone.position(|one| one.what.id() == id) {
            let one = self.field.gone.remove(at);
            (one.at, one.what)
        } else {
            let mut pictures = self.field.pictures.values().flatten();
            let picture = pictures.find(|one| words::picture_id(one) == id);
            let mut files = self.attached_files().values().flatten();
            let file = files.find(|one| words::file_id(one) == id);
            let copy = file.map(|file| {
                let mut file = file.clone();
                // Each message has its own copy on the server, which one of them takes with it.
                if !file.bytes.is_empty() {
                    file.upload = Upload::UnderWay;
                }
                What::File(file)
            });
            let Some(what) = picture.cloned().map(What::Picture).or(copy) else {
                return false;
            };
            (usize::MAX, what)
        };
        match what {
            What::Picture(picture) => {
                self.make_thumbnail(&picture);
                let kept = self.field.pictures.entry(thread.to_owned()).or_default();
                kept.insert(at.min(kept.len()), picture);
            }
            What::File(mut file) => {
                let missing = !matches!(file.upload, Upload::Done(_));
                if missing {
                    self.tag_files(std::slice::from_mut(&mut file));
                }
                let tag = file.tag;
                self.insert_file(thread, at, file);
                if missing {
                    self.upload_when_connected(thread.to_owned(), tag);
                }
            }
        }
        true
    }

    /// The attachment is taken away by its tile or row: its chips go too, and an undo in the field
    /// brings both back. False where the words do not name it.
    fn take_out_chip(&mut self, thread: &str, at: usize, what: What) -> bool {
        let id = what.id();
        if !words::ids(&self.words_at_caret(thread).0).contains(&id) {
            return false;
        }
        self.attachment_aside(thread, at, what);
        self.change_words_of(thread, |edit| take_chips(edit, &id));
        true
    }

    pub(crate) fn take_out_picture(&mut self, thread: &str, at: usize) -> bool {
        let picture = self.pictures_for(thread).get(at).cloned();
        picture.is_some_and(|picture| self.take_out_chip(thread, at, What::Picture(picture)))
    }

    pub(crate) fn take_out_file(&mut self, thread: &str, tag: u64) -> bool {
        let mut files = self.files_for(thread).iter();
        let Some(at) = files.position(|file| file.tag == tag) else {
            return false;
        };
        let file = self.files_for(thread)[at].clone();
        self.take_out_chip(thread, at, What::File(file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::quotes::put;

    const LINK: &str = "[a.txt](t3-context://v1/file/file_a)";

    fn field(words: &str) -> TextEdit {
        note("file_a".to_owned(), "a.txt · 3 B".to_owned());
        let mut edit = TextEdit::new("");
        put(&mut edit, words);
        edit
    }

    #[test]
    fn a_chip_stands_where_it_was_put_and_the_caret_stays_with_its_words() {
        // The words, the caret in them, behind which words, what is written then, and what stands
        // before the caret then.
        let cases = [
            ("", "", "", format!("{LINK} "), format!("{LINK} ")),
            (
                "Look",
                "Look",
                "Look",
                format!("Look {LINK} "),
                format!("Look {LINK} "),
            ),
            (
                "Look at this",
                "Look",
                "Look",
                format!("Look {LINK} at this"),
                format!("Look {LINK} "),
            ),
            // Typed on while the picture was made ready.
            (
                "Look at this",
                "Look at this",
                "Look",
                format!("Look {LINK} at this"),
                format!("Look {LINK} at this"),
            ),
            // The words before it are others by now: it stands at the caret.
            (
                "Now this",
                "Now",
                "Look",
                format!("Now {LINK} this"),
                format!("Now {LINK} "),
            ),
        ];
        for (words, caret, after, then, before) in cases {
            let mut edit = field(words);
            edit.set_selection(caret.len(), caret.len());
            put_chip(&mut edit, LINK, after);
            assert_eq!(written(&edit), then, "{words:?}");
            let (at, _) = edit.range();
            assert_eq!(written_before(&edit, at), before, "{words:?}");
            assert_eq!(edit.pills().count(), 1);
        }
    }

    #[test]
    fn a_chip_behind_another_is_found_by_the_written_words() {
        let first = format!("One {LINK} two");
        let mut edit = field(&first);
        let link = LINK.replace("file_a", "file_b");
        note("file_b".to_owned(), "b.txt · 9 B".to_owned());
        put_chip(&mut edit, &link, &first);
        assert_eq!(written(&edit), format!("{first} {link} "));
        assert_eq!(&*edit.text, "One a.txt · 3 B two b.txt · 9 B ");
        take_chips(&mut edit, "file_a");
        assert_eq!(written(&edit), format!("One two {link} "));
    }

    /// The app ends with a picture and a file in the words of a draft, and is started again.
    #[test]
    fn a_draft_has_its_chips_and_attachments_after_a_restart() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = talia_native_client::Store::new(folder.path().join("app"));
        let main = || Main::new(crate::app::Server::Scripted(Vec::new()));
        let mut first = main();
        first.selected = Some("one".to_owned());
        first.keep_unsent_of(&store, "server1", true);
        first.set_draft_words("Compare");
        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        assert!(first.take_picture("one", "shot.png", png, None));
        first.attach_file_to("one", "a.txt", b"some words".to_vec());
        let (words, shown) = (first.draft_words(), first.draft.text.to_string());
        assert_eq!(shown, "Compare shot.png · 7 B a.txt · 10 B ");
        first.flush_unsent();
        // Another run of the app knows nothing of them.
        KNOWN.with_borrow_mut(HashMap::clear);

        let mut again = main();
        again.selected = Some("one".to_owned());
        again.keep_unsent_of(&store, "server1", true);
        assert_eq!(again.draft_words(), words);
        assert_eq!(*again.draft.text, *shown);
        again.follow_chips("one");
        let (pictures, files) = (again.pictures_for("one"), again.files_for("one"));
        assert_eq!((pictures.len(), files.len()), (1, 1));
        assert!(words.contains(&words::picture_id(&pictures[0])));
        assert!(words.contains(&words::file_id(&files[0])));
        assert!(again.stands_in_words("one", &files[0]));
    }

    fn main_with(words: &str) -> Main {
        let mut main = Main::new(crate::app::Server::Scripted(Vec::new()));
        main.selected = Some("one".to_owned());
        main.set_draft_words(words);
        main
    }

    #[test]
    fn a_link_in_a_block_of_code_keeps_its_file() {
        let mut main = main_with("See");
        main.attach_file_to("one", "a.txt", b"some words".to_vec());
        let code = format!("```\n{}\n```", main.draft_words().trim_end());
        main.set_draft_words(&code);
        assert_eq!(main.draft.pills().count(), 0, "it is no chip there");
        main.follow_chips("one");
        assert_eq!(main.files_for("one").len(), 1);
        main.set_draft_words("See");
        main.follow_chips("one");
        assert_eq!(main.files_for("one").len(), 0);
    }

    #[test]
    fn a_chip_of_what_is_not_here_becomes_its_name() {
        let mut main = main_with("See");
        main.attach_file_to("one", "a.txt", b"some words".to_vec());
        let kept = main.draft_words();
        main.set_draft_words(&format!(
            "{kept}and [b.txt](t3-context://v1/file/file_nowhere) too"
        ));
        assert_eq!(main.draft.pills().count(), 2);
        let end = main.draft.text.len();
        main.draft.set_selection(end, end);
        main.follow_chips("one");
        assert_eq!(main.draft_words(), format!("{kept}and b.txt too"));
        let end = main.draft.text.len();
        assert_eq!(main.draft.range(), (end, end));
        assert_eq!(main.files_for("one").len(), 1);
    }

    #[test]
    fn a_long_name_loses_its_middle() {
        let name = format!("{}.tar.gz", "long ".repeat(12));
        let short = shortened(&name);
        assert_eq!(short.chars().count(), NAME);
        assert!(
            short.ends_with("g long .tar.gz") && short.contains('…'),
            "{short}"
        );
        assert_eq!(shortened("shot.png"), "shot.png");
    }
}
