//! Dictating the comment on a quote. The recording belongs to the quote's chip: with the popover
//! open the words go into its field, without it into the comment the chip carries.

use rune::Tx;
use talia_native_client::Action;
use talia_native_client::dictation::{Ask, Draft, change};
use talia_native_client::quotes::Quote;

use super::{Dictating, LEFT, Phase, Run, appended};
use crate::app::Main;
use crate::app::notices::Notice;

/// The chip the words are for.
pub(super) struct Note {
    pub(super) quote: Quote,
    /// The link the chip stands for, which changes with its comment.
    pub(super) link: String,
    pub(super) then: Then,
}

/// What waits for the words.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Then {
    Stay,
    /// "Save", or a press beside the popover.
    Save,
    /// "Save and send".
    Send,
}

const GONE: &str = "The quote is gone. The words are in the message field.";

impl Run {
    pub(super) fn is_busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Preparing | Phase::Recording | Phase::Transcribing
        )
    }
}

impl Main {
    /// The recording of this thread's comment, and the chip it is for.
    fn note_run(&self) -> Option<(&Run, &Note)> {
        let run = self.dictation.run.as_ref()?;
        let note = run.note.as_ref()?;
        (Some(run.thread.as_str()) == self.thread_id()).then_some((run, note))
    }

    /// The open popover's recording.
    #[must_use]
    pub fn dictating_comment(&self) -> Option<Dictating<'_>> {
        let (run, note) = self.note_run()?;
        let editor = self.quotes.editor.as_ref()?;
        (editor.link == note.link).then(|| run.shown())
    }

    /// The field of the popover holds still while its words are recorded and written.
    #[must_use]
    pub fn comment_is_held(&self) -> bool {
        self.dictating_comment().is_some_and(|shown| {
            matches!(
                shown.phase,
                Phase::Preparing | Phase::Recording | Phase::Transcribing
            )
        })
    }

    /// The popover's microphone: record, stop, or try again.
    pub fn press_comment_dictation(&mut self) {
        let phase = self.dictating_comment().map(|shown| shown.phase.clone());
        match phase {
            Some(Phase::Preparing) => self.cancel_dictation(),
            Some(Phase::Recording) => self.finish_dictation(),
            Some(Phase::Transcribing) => self.skip_cleanup(),
            Some(Phase::Failed { again: true, .. }) => {
                if let Some(run) = &mut self.dictation.run {
                    run.phase = Phase::Transcribing;
                    let number = run.number;
                    self.act(Action::Voice(Ask::Again { number }));
                }
            }
            _ => self.start_comment_dictation(),
        }
    }

    fn start_comment_dictation(&mut self) {
        let other = self.dictation.run.as_ref().is_some_and(Run::is_busy);
        let (false, Some(way), Some(thread)) =
            (other, self.voice_way(), self.thread_id().map(str::to_owned))
        else {
            return;
        };
        let Some(editor) = &self.quotes.editor else {
            return;
        };
        let (start, end) = editor.comment.range();
        let captured = Draft {
            text: editor.comment.text.to_string(),
            start,
            end,
        };
        let note = Note {
            quote: editor.quote.clone(),
            link: editor.link.clone(),
            then: Then::Stay,
        };
        self.cancel_dictation();
        self.begin(thread, way, captured.clone(), captured, Some(note), None);
    }

    /// "Save" and "Save and send" while the comment is being dictated: it is done once it has the
    /// words. False when nothing is being recorded or written down.
    pub fn comment_waits(&mut self, send: bool) -> bool {
        let preparing = self
            .dictating_comment()
            .is_some_and(|shown| *shown.phase == Phase::Preparing);
        // Nothing is recorded yet: it is saved as it is.
        if preparing {
            self.cancel_dictation();
        }
        if !self.comment_is_held() {
            return false;
        }
        let aim = self.aim();
        if let Some(run) = &mut self.dictation.run
            && let Some(note) = &mut run.note
        {
            note.then = if send { Then::Send } else { Then::Save };
            run.aim = aim;
        }
        self.finish_dictation();
        true
    }

    /// Escape or "Discard" in the popover: true when a recording of it was put away.
    pub fn cancel_comment_dictation(&mut self) -> bool {
        let shown = self.dictating_comment().is_some();
        if shown {
            self.cancel_dictation();
        }
        shown
    }

    /// The popover is closed by something else than the person's answer to it: a recording stops,
    /// and its words go to the chip.
    pub(crate) fn comment_closes(&mut self) {
        if self
            .dictating_comment()
            .is_some_and(|shown| *shown.phase == Phase::Preparing)
        {
            self.cancel_dictation();
        } else if self.comment_is_held() {
            self.finish_dictation();
        }
    }

    /// A saved comment made the chip stand for another link.
    pub(crate) fn comment_moved(&mut self, was: &str, quote: &Quote) {
        if let Some(run) = &mut self.dictation.run
            && let Some(note) = &mut run.note
            && note.link == was
        {
            note.link = quote.link();
            note.quote = quote.clone();
        }
    }

    /// The words of a comment are here.
    pub(super) fn comment_dictated(&mut self, mut run: Run, transcript: &str) {
        let Some(note) = run.note.take() else {
            return;
        };
        let nothing = transcript.trim().is_empty();
        let here = self.thread_id() == Some(run.thread.as_str());
        let open = self.quotes.editor.as_ref();
        let open = here && open.is_some_and(|editor| editor.link == note.link);
        if open && nothing {
            match note.then {
                Then::Stay => {}
                Then::Save => {
                    self.save_comment();
                }
                Then::Send => {
                    self.notify(Notice::error("Not sent: no speech was heard."));
                }
            }
            // The note that nothing was said is the popover's.
            if note.then != Then::Save {
                run.phase = Phase::Silent { until: None };
                run.note = Some(note);
                self.dictation.run = Some(run);
            }
        } else if nothing {
            // Nothing to put anywhere.
        } else if open {
            let Some(editor) = &mut self.quotes.editor else {
                return;
            };
            let (start, end) = editor.comment.range();
            let text = editor.comment.text.to_string();
            let current = Draft { text, start, end };
            match change(&run.captured, &current, transcript, "auto") {
                Some(change) => {
                    let comment = &mut editor.comment;
                    comment.set_selection(change.replaced.start, change.replaced.end);
                    comment.insert(&change.inserted);
                    comment.set_selection(change.start, change.end);
                }
                None => {
                    let all = appended(&current.text, transcript);
                    let end = editor.comment.text.len();
                    editor.comment.set_selection(0, end);
                    editor.comment.insert(&all);
                }
            }
            match note.then {
                Then::Stay => {}
                Then::Save => {
                    self.save_comment();
                }
                Then::Send => {
                    if self.save_comment() {
                        self.dictation.send_now = Some(super::Sending {
                            recorded: false,
                            queue: false,
                            thread: run.thread,
                            aim: run.aim,
                        });
                    }
                }
            }
        } else {
            self.comment_into_chip(&run.thread, &note, transcript);
            if run.left {
                self.notify(Notice::error(LEFT));
            }
        }
    }

    /// The popover is gone: the words join the comment the chip carries.
    fn comment_into_chip(&mut self, thread: &str, note: &Note, transcript: &str) {
        let comment = note.quote.comment.as_deref().unwrap_or("");
        let next = note.quote.with_comment(&appended(comment, transcript));
        if self.thread_id() == Some(thread) {
            if self.replace_chip(&note.link, &next) {
                return;
            }
        } else if let Some(words) = self.drafts.get_mut(thread)
            && words.contains(&note.link)
        {
            *words = words.replacen(&note.link, &next.link(), 1);
            return;
        }
        if self.thread_id() == Some(thread) {
            self.append_to_draft(transcript.trim());
        } else {
            let kept = self.drafts.entry(thread.to_owned()).or_default();
            *kept = appended(kept, transcript);
        }
        self.notify(Notice::error(GONE));
    }

    /// Return where no control takes it, while the popover records.
    pub(super) fn comment_takes_return(&mut self, tx: &mut Tx) -> bool {
        if !self.comment_is_held() {
            return false;
        }
        self.submit_comment(false, tx);
        true
    }
}
