//! Dictating into a markdown field of a pull request's page: a new comment or review summary, a
//! reply, and a comment on a line (`useTextFieldSpeech`); and into a comment on lines of the
//! thread's changes or of a file. A recording belongs to the field as it
//! was; where the field is no longer shown, it is dropped.

use talia_native_client::dictation::{Ask, Draft, change};
use talia_native_client::pull_talk::{self, Item, Talk};
use talia_native_client::time::Millis;

use super::{Dictating, Phase, Run};
use crate::app::Main;
use crate::app::PaneId;
use crate::app::comment_help::Field;
use crate::app::notices::Notice;
use crate::app::pull_code::Tab;
use crate::app::pull_lines::Writing;
use crate::app::review::Place;

const HIDDEN: &str = "The field you were dictating into is gone. The words were not added.";
const WORDS: &str = "The field you were dictating into is gone. Your words:";
const UNSENT_WORDS: &str = "Not sent: the field you were dictating into is gone. Your words:";
/// A Send waits this long for the words; after that they only go into the field.
const SEND_WAITS: Millis = 60_000;

/// What the field was when the recording began.
#[derive(Clone, PartialEq, Eq)]
struct At {
    page: String,
    tab: Tab,
    /// The thread replied to, the line commented on, or what the summary is of.
    what: String,
}

pub(super) struct Aimed {
    field: Field,
    at: At,
    /// What was pressed while it recorded, and when; done once the words are there.
    then: Option<(Press, Millis)>,
    /// The project of the pull request, whose words are known to the transcription.
    pub(super) project: String,
    /// The pane the field is in.
    pane: PaneId,
    /// A read of the host took the field: the words are still written down, and said.
    pub(super) lost: bool,
    /// Its server lost the keyboard: what comes of the recording is kept wherever the field is.
    parted: bool,
    /// The message that offers to write the recording down again.
    offered: Option<u64>,
}

impl Aimed {
    /// Drops the Send that waits for the words. True when one did.
    pub(super) fn forget_send(&mut self) -> bool {
        self.then.take().is_some()
    }

    /// The message with "Try again", which is nothing once the recording is gone.
    pub(super) fn take_offer(&mut self) -> Option<u64> {
        self.offered.take()
    }
}

/// A button that sends what a field holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Press {
    Review {
        page: String,
        mode: &'static str,
        head: Option<String>,
    },
    Reply {
        page: String,
        thread: String,
    },
    Hold,
    /// "Close with comment" or "Reopen with comment", already confirmed.
    And {
        page: String,
        action: &'static str,
    },
    /// "Add to message" or "Send" of an annotation.
    Mark {
        send: bool,
    },
    /// "Done" or "Quote" of a comment on lines of the thread's changes or of a file.
    Note {
        place: Place,
        quote: bool,
    },
}

impl Main {
    /// Whether the field takes dictation, as in the web app.
    #[must_use]
    pub fn field_takes_speech(field: Field) -> bool {
        matches!(
            field,
            Field::Line | Field::Draft | Field::Reply | Field::Mark | Field::Note
        )
    }

    /// The field the caret is in, where it takes dictation.
    pub(in crate::app) fn speaking_field(&self) -> Option<Field> {
        self.help_focused_field()
            .filter(|field| Self::field_takes_speech(*field))
    }

    fn field_at(&self, field: Field) -> Option<At> {
        if self.settings_page().is_some() {
            return None;
        }
        // The annotation of a live page is not of a pull request's page.
        if field == Field::Mark {
            let (page, what) = self.mark_field_at()?;
            let tab = Tab::Summary;
            return Some(At { page, tab, what });
        }
        if field == Field::Note {
            let (page, what) = self.written_in_sight()?;
            let tab = Tab::Summary;
            return Some(At { page, tab, what });
        }
        let what = match field {
            Field::Line => {
                let writing = self.pull_writing();
                writing.filter(|one| self.line_drawn(one))?.place()
            }
            Field::Reply => {
                let thread = self.pull_replying();
                thread.filter(|id| self.reply_drawn(id))?.to_owned()
            }
            Field::Draft => (self.composer_drawn()).then(|| self.pull_reviewing().to_string())?,
            Field::Rewrite
            | Field::Gone
            | Field::Body
            | Field::Guide(_)
            | Field::Mark
            | Field::Note => return None,
        };
        Some(At {
            page: self.pull_key()?,
            tab: self.pull_tab(),
            what,
        })
    }

    fn file_folded(&self, path: &str) -> bool {
        self.pull_code().is_some_and(|code| {
            { code.files().iter() }.any(|file| file.path == path && file.folded)
        })
    }

    /// Whether the screen has the field of the comment on a line: a folded file takes it away.
    fn line_drawn(&self, writing: &Writing) -> bool {
        self.pull_tab() == Tab::Code
            && (self.pull_orphans().writing || !self.file_folded(&writing.path))
    }

    /// Whether the Summary's list has the thread opened: a resolved one is shut until asked for,
    /// and stands in the folded end, which is shut too.
    fn summary_draws(&self, talk: &Talk, id: &str) -> bool {
        let at = talk.items.iter().position(|item| {
            matches!(item, Item::Thread(one)
                if one.id == id && (!one.resolved || self.pull_unfolded(id)))
        });
        at.is_some_and(|at| {
            let arranged = self.pull_talk_arranged(talk);
            let in_end = || arranged.fold.iter().any(|fold| fold.shown.contains(&at));
            arranged.open.contains(&at)
                || arranged.recent.contains(&at)
                || self.pull_talk_fold_open() && in_end()
        })
    }

    /// Whether the screen has the reply field of the thread.
    fn reply_drawn(&self, id: &str) -> bool {
        let open = |resolved: bool| !resolved || self.pull_unfolded(id);
        self.pull_may_write()
            && match self.drawn_tab() {
                Tab::Summary => (self.pull_page())
                    .and_then(|page| page.talk.as_ref())
                    .is_some_and(|talk| self.summary_draws(talk, id)),
                Tab::Code => self.pull_thread(id).is_some_and(|thread| {
                    let orphans = self.pull_orphans();
                    let orphaned = orphans.threads.iter().any(|one| one.id == id);
                    let under_its_line = if orphaned {
                        self.pull_code.lines.orphans_open
                    } else {
                        !(thread.path.as_deref()).is_some_and(|path| self.file_folded(path))
                    };
                    open(thread.resolved) && under_its_line
                }),
                // Also one that is on no file.
                Tab::Timeline => { self.pull_page().and_then(|page| page.talk.as_ref()) }
                    .is_some_and(|talk| {
                        talk.items.iter().any(|item| {
                            matches!(item, Item::Thread(one) if one.id == id && open(one.resolved))
                        })
                    }),
                Tab::Guide | Tab::Artifacts => false,
            }
    }

    /// Whether the screen has the composer.
    fn composer_drawn(&self) -> bool {
        let detail = self.pull_page().and_then(|page| page.detail.as_ref());
        let offered = detail.is_some_and(|detail| !pull_talk::modes(detail).is_empty());
        offered
            && self.pull_may_write()
            && match self.drawn_tab() {
                Tab::Summary => true,
                Tab::Code => self.pull_code.lines.review_open && !self.pull_held().is_empty(),
                Tab::Guide | Tab::Timeline | Tab::Artifacts => false,
            }
    }

    fn field_run(&self, field: Field) -> Option<&Run> {
        let run = self.dictation.run.as_ref()?;
        let aimed = run.aimed.as_ref()?;
        (aimed.field == field && self.field_at(field).as_ref() == Some(&aimed.at)).then_some(run)
    }

    /// The field's recording.
    #[must_use]
    pub fn dictating_field(&self, field: Field) -> Option<Dictating<'_>> {
        self.field_run(field).map(|run| self.shown_of(run))
    }

    /// The field holds still while its words are recorded and written.
    #[must_use]
    pub fn field_is_held(&self, field: Field) -> bool {
        self.field_run(field).is_some_and(Run::is_busy)
    }

    /// The microphone is still being opened: there is nothing to send yet.
    #[must_use]
    pub fn field_prepares(&self, field: Field) -> bool {
        let phase = self.field_run(field).map(|run| &run.phase);
        matches!(phase, Some(Phase::Preparing))
    }

    /// What the field holds is on its way.
    #[must_use]
    pub fn field_submits(&self, field: Field) -> bool {
        match field {
            Field::Draft => self.pull_sending(),
            Field::Reply => (self.pull_replying()).is_some_and(|id| self.pull_thread_busy(id)),
            Field::Mark => self.mark_going(),
            _ => false,
        }
    }

    /// Another recording runs, so that none can begin here.
    #[must_use]
    pub fn field_waits_for_another(&self, field: Field) -> bool {
        self.field_run(field).is_none() && self.dictation.run.as_ref().is_some_and(Run::is_busy)
    }

    /// The field's microphone: record, stop, or try again.
    pub fn press_field_dictation(&mut self, field: Field) {
        let shown = self.dictating_field(field);
        let cleaning = shown.as_ref().is_some_and(|shown| shown.cleaning);
        match shown.map(|shown| shown.phase.clone()) {
            Some(Phase::Preparing) => self.cancel_dictation(),
            Some(Phase::Recording) => self.finish_dictation(),
            Some(Phase::Transcribing) if cleaning => self.skip_cleanup(),
            Some(Phase::Transcribing) => {}
            Some(Phase::Failed { again: true, .. }) => {
                if let Some(number) = self.dictation.run.as_ref().map(|run| run.number) {
                    self.try_field_again(number);
                }
            }
            _ => self.start_field_dictation(field),
        }
    }

    fn start_field_dictation(&mut self, field: Field) {
        if field == Field::Note {
            // The box is there to be pressed: the tree no longer stands in the file's place.
            self.browsing = None;
        }
        let busy =
            self.dictation.run.as_ref().is_some_and(Run::is_busy) || self.field_submits(field);
        let (false, Some(way), Some(at)) = (busy, self.voice_way(), self.field_at(field)) else {
            return;
        };
        let project = if matches!(field, Field::Mark | Field::Note) {
            self.thread_row().map(|row| row.project_id.clone())
        } else {
            self.shown_pull()
                .and_then(|shown| Some(shown.payload.get("projectId")?.as_str()?.to_owned()))
        };
        let (Some(edit), Some(project)) = (self.help_edit(field), project) else {
            return;
        };
        let (start, end) = edit.range();
        let captured = Draft {
            text: edit.text.to_string(),
            start,
            end,
        };
        self.cancel_dictation();
        self.close_model_test();
        let thread = format!("pull:{}", at.page);
        let aimed = Aimed {
            field,
            at,
            then: None,
            project,
            pane: self.pane(),
            lost: false,
            parted: false,
            offered: None,
        };
        self.begin(thread, way, captured.clone(), captured, None, Some(aimed));
    }

    /// The field whose recording the person can still drop. True when there was one.
    pub fn cancel_field_dictation(&mut self, field: Field) -> bool {
        let shown = self.field_run(field).is_some();
        if shown {
            self.cancel_dictation();
        }
        shown
    }

    /// The field's send button, or its keys, while it records: the send happens once the words are
    /// there. False when nothing is being recorded or written down, and the press is to be done
    /// now.
    pub fn field_send_waits(&mut self, field: Field, press: Press) -> bool {
        let phase = self.field_run(field).map(|run| run.phase.clone());
        match phase {
            // Nothing is recorded yet: the button is not to be pressed.
            Some(Phase::Preparing) => true,
            Some(Phase::Recording | Phase::Transcribing) => {
                let now = self.outbox_time();
                if let Some(aimed) = self
                    .dictation
                    .run
                    .as_mut()
                    .and_then(|run| run.aimed.as_mut())
                {
                    aimed.then = Some((press, now));
                }
                self.finish_dictation();
                true
            }
            _ => false,
        }
    }

    /// The pane of the field that is recorded for.
    pub(super) fn field_pane(&self) -> Option<PaneId> {
        let run = self.dictation.run.as_ref()?;
        Some(run.aimed.as_ref()?.pane)
    }

    /// The keyboard went to another pane than the field's: the words still go into the field, and
    /// are not sent from where nobody looks.
    pub(super) fn field_pane_left(&mut self) {
        let here = self.keyboard_pane();
        // A comment on lines goes into the message, which is where one goes on.
        let run = self.dictation.run.as_ref();
        let then = run.and_then(|run| run.aimed.as_ref()?.then.as_ref());
        if matches!(then, Some((Press::Note { .. }, _))) {
            return;
        }
        if self.field_pane().is_some_and(|pane| pane != here) {
            self.field_send_dropped("you went to another pane. The words go into the field.");
        }
    }

    /// Writes a field's recording down once more, if it is still the one that failed.
    fn try_field_again(&mut self, number: u64) {
        let Some(run) = &mut self.dictation.run else {
            return;
        };
        if run.number != number || !matches!(run.phase, Phase::Failed { again: true, .. }) {
            return;
        }
        run.phase = Phase::Transcribing;
        let at = run.at.clone();
        if let Some(offer) = run.aimed.as_mut().and_then(Aimed::take_offer) {
            self.dismiss_notice(offer);
        }
        self.ask_voice_at(at, Ask::Again { number });
    }

    /// The field's server loses the keyboard: the recording ends, and its words are still for its
    /// field. Nothing is sent from there.
    pub(super) fn field_server_left(&mut self) {
        self.field_send_dropped("you left this server.");
        let run = self.dictation.run.as_mut();
        if let Some(aimed) = run.and_then(|run| run.aimed.as_mut()) {
            aimed.parted = true;
        }
    }

    /// Whether the recording was ended that way. It is not dropped with its field.
    pub(in crate::app) fn field_server_was_left(&self) -> bool {
        let run = self.dictation.run.as_ref();
        let aimed = run.and_then(|run| run.aimed.as_ref());
        aimed.is_some_and(|aimed| aimed.parted)
    }

    /// The tab whose page is drawn: where guides are switched off, the summary stands in for
    /// theirs.
    fn drawn_tab(&self) -> Tab {
        match self.pull_tab() {
            Tab::Guide if !self.pull_guides() => Tab::Summary,
            tab => tab,
        }
    }

    /// Whether a recording runs for a field that the screen no longer shows.
    pub(super) fn field_recording_hidden(&self) -> bool {
        let run = self.dictation.run.as_ref();
        let aimed = run.and_then(|run| run.aimed.as_ref());
        aimed.is_some_and(|aimed| self.field_at(aimed.field).as_ref() != Some(&aimed.at))
    }

    /// The comment on lines that the recording is for. It keeps its words where its box is not on
    /// the screen, and so it takes the spoken ones too.
    fn spoken_note(&self, aimed: &Aimed) -> Option<Place> {
        let place = (aimed.at.page.clone(), aimed.at.what.clone());
        let kept = aimed.field == Field::Note && self.written_at(&place).is_some();
        kept.then_some(place)
    }

    /// The box of such a comment left the screen: the microphone closes, and what was said is
    /// written down. False for any other recording.
    pub(super) fn field_ends_kept(&mut self) -> bool {
        let run = self.dictation.run.as_ref().filter(|run| run.is_busy());
        let aimed = run.and_then(|run| run.aimed.as_ref());
        if aimed.and_then(|aimed| self.spoken_note(aimed)).is_none() {
            return false;
        }
        let run = self.dictation.run.as_mut();
        if let Some(aimed) = run.and_then(|run| run.aimed.as_mut()) {
            aimed.lost = true;
        }
        self.finish_dictation();
        true
    }

    /// What was read may take the field a recording is for, a reply's where its thread is now
    /// resolved. That recording is ended rather than dropped, so that the words are not lost.
    pub(crate) fn keeping_spoken(&mut self, read: impl FnOnce(&mut Self)) {
        let spoken = |main: &Self| {
            let run = main.dictation.run.as_ref();
            run.is_some_and(|run| run.aimed.is_some() && run.audio.is_none())
        };
        let there = spoken(self) && !self.field_recording_hidden();
        read(self);
        if there && spoken(self) && self.field_recording_hidden() {
            let run = self.dictation.run.as_mut();
            if let Some(aimed) = run.and_then(|run| run.aimed.as_mut()) {
                aimed.lost = true;
            }
            self.finish_dictation();
        }
    }

    /// The recording is about to be dropped: a Send that waits for its words will not happen,
    /// which is said.
    pub(super) fn field_send_dropped(&mut self, why: &str) {
        let run = self.dictation.run.as_mut();
        let aimed = run.and_then(|run| run.aimed.as_mut());
        if aimed.is_some_and(Aimed::forget_send) {
            self.notify(Notice::error(format!("Not sent: {why}")));
        }
    }

    /// The words of a field are here. Gives the recording back where it has something left to
    /// show; it is for the caller to say where that goes.
    pub(super) fn field_dictated(&mut self, mut run: Run, transcript: &str) -> Option<Run> {
        let mut aimed = run.aimed.take()?;
        let then = aimed.then.take();
        let note = self.spoken_note(&aimed);
        let hidden = self.field_at(aimed.field).as_ref() != Some(&aimed.at);
        if hidden && note.is_none() {
            let why = if then.is_some() {
                "Not sent: the field you were dictating into is gone."
            } else {
                HIDDEN
            };
            self.notify(if transcript.trim().is_empty() {
                Notice::error(why)
            } else {
                let title = if then.is_some() { UNSENT_WORDS } else { WORDS };
                Notice::error(title).text(transcript).stays()
            });
            return None;
        }
        if transcript.trim().is_empty() {
            if then.is_some() {
                self.notify(Notice::error("Not sent: no speech was heard."));
            }
            if hidden {
                return None;
            }
            run.phase = Phase::Silent { until: None };
            run.aimed = Some(aimed);
            return Some(run);
        }
        let edit = match &note {
            Some(place) => self.line_comment_field(place)?,
            None => self.help_edit_mut(aimed.field)?,
        };
        let (start, end) = edit.range();
        let current = Draft {
            text: edit.text.to_string(),
            start,
            end,
        };
        let Some(change) = change(&run.captured, &current, transcript, "auto") else {
            if then.is_some() {
                self.notify(Notice::error(
                    "Not sent: the draft changed while you spoke.",
                ));
            }
            run.phase = Phase::Failed {
                message: "The draft changed while voice input was running. The transcript was \
                          not added."
                    .to_owned(),
                again: false,
            };
            run.aimed = Some(aimed);
            return Some(run);
        };
        edit.set_selection(change.replaced.start, change.replaced.end);
        edit.insert(&change.inserted);
        edit.set_selection(change.start, change.end);
        let Some((press, pressed)) = then else {
            // Said where the words went to when nobody sees it.
            let about = note.filter(|_| hidden);
            if let Some(about) = about.and_then(|place| self.written_at(&place)) {
                self.notify(Notice::info("Your words are in the comment").text(about));
            }
            return None;
        };
        // Nobody is still waiting for what takes so long: it is for them to send.
        let sends = !matches!(press, Press::Note { .. });
        if sends && self.outbox_time() - pressed > SEND_WAITS {
            self.notify(Notice::error(
                "Not sent yet: the words took more than a minute. They are in the field.",
            ));
        } else {
            self.field_sends(press);
        }
        None
    }

    fn field_sends(&mut self, press: Press) {
        let tries = self.pull_talk_tries();
        match press {
            Press::Review { mode, .. } if self.pull_mode() != Some(mode) => {
                self.notify(Notice::error(
                    "Not sent: the kind of review changed while you spoke.",
                ));
                return;
            }
            Press::Review { page, mode, head } => {
                self.send_pull_review(&page, mode, head.as_deref());
            }
            Press::Reply { page, thread } => self.send_pull_reply(&page, &thread),
            Press::And { page, action } => self.post_comment_and(&page, action),
            // Added to the review here: nothing goes to the host.
            Press::Hold => return self.hold_pull_comment(),
            // The page is asked first; what comes of it is said there.
            Press::Mark { send } => return self.submit_marking(send, self.outbox_time()),
            // It goes into the message, not to a host.
            Press::Note { place, quote } => return self.add_comment_at(place, quote),
        }
        if self.pull_talk_tries() == tries {
            self.notify(Notice::error("Not sent. The words are in the field."));
        }
    }

    /// The words could not be had: nothing is sent, and where the field is gone it is said.
    pub(super) fn field_dictation_failed(&mut self, message: &str) {
        let run = self.dictation.run.as_mut();
        let aimed = run.and_then(|run| run.aimed.as_mut());
        let unsent = aimed.is_some_and(Aimed::forget_send);
        if self.field_server_was_left() {
            self.field_lost_after_leaving(message, unsent);
            return;
        }
        let hidden = self.field_recording_hidden();
        if hidden {
            self.cancel_dictation();
        } else if let Some(aimed) =
            { self.dictation.run.as_mut() }.and_then(|run| run.aimed.as_mut())
        {
            // It is on the screen again: from here on it goes with its field like any other.
            aimed.lost = false;
        }
        if unsent {
            self.notify(Notice::error(format!(
                "Not sent: voice input was lost: {message}"
            )));
        } else if hidden {
            self.notify(Notice::error(format!("Voice input was lost: {message}")));
        }
    }
}

impl Main {
    /// Writing down failed for a recording whose server was left: nobody may be looking at the
    /// field, so a message says it and offers the same recording again.
    fn field_lost_after_leaving(&mut self, message: &str, unsent: bool) {
        let Some(run) = &self.dictation.run else {
            return;
        };
        let again = matches!(run.phase, Phase::Failed { again: true, .. });
        let number = run.number;
        let title = if unsent {
            "Not sent: voice input was lost"
        } else {
            "Voice input was lost"
        };
        let mut notice = Notice::error(title).text(message).stays();
        if again {
            notice = notice.action("Try again", move |main| main.try_field_again(number));
        }
        let said = self.notify(notice);
        if again {
            let run = self.dictation.run.as_mut();
            if let Some(aimed) = run.and_then(|run| run.aimed.as_mut()) {
                aimed.offered = Some(said);
            }
        } else if self.field_recording_hidden() {
            self.cancel_dictation();
        }
    }
}

#[cfg(test)]
mod tests {
    use talia_native_client::dictation::Heard;

    use super::super::{Aim, Way};
    use super::*;
    use crate::app::Server;

    /// A review summary that is being written down, with what was pressed meanwhile.
    fn run(number: u64, then: Option<(Press, Millis)>) -> Run {
        let empty = Draft {
            text: String::new(),
            start: 0,
            end: 0,
        };
        Run {
            number,
            thread: "pull:p".to_owned(),
            at: None,
            name: None,
            way: Way::Server,
            aim: Aim {
                asked: None,
                approvals: Vec::new(),
            },
            permission: None,
            captured: empty.clone(),
            captured_words: empty,
            phase: Phase::Transcribing,
            open: None,
            partial: None,
            words: super::super::LiveWords::default(),
            send: None,
            left: false,
            note: None,
            edit: None,
            line: Vec::new(),
            aimed: Some(Aimed {
                field: Field::Draft,
                at: At {
                    page: "p".to_owned(),
                    tab: Tab::Summary,
                    what: "false".to_owned(),
                },
                then,
                project: "p1".to_owned(),
                pane: Main::new(Server::Scripted(Vec::new())).pane(),
                lost: false,
                parted: false,
                offered: None,
            }),
            clean: None,
            raw: None,
            audio: None,
        }
    }

    #[test]
    fn a_send_that_waits_for_its_words_is_dropped_by_a_new_pairing() {
        let mut old = Main::new(Server::Scripted(Vec::new()));
        old.dictation.next = 4;
        let press = Press::Review {
            page: "p".to_owned(),
            mode: "approve",
            head: None,
        };
        old.dictation.run = Some(run(4, Some((press, 0))));
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        let said = new.notices_said();
        assert!(
            said.iter()
                .any(|(_, title, _)| title == "Not sent: the server was paired again."),
        );
        let behind = &new.dictation.behind[0].run;
        assert!(behind.aimed.as_ref().is_some_and(|one| one.then.is_none()));
        // Another recording since stays what it is.
        new.dictation.run = Some(run(5, None));
        new.voice_heard(4, Heard::Transcript(String::new()));
        assert_eq!(new.dictation.run.as_ref().map(|run| run.number), Some(5));
        assert!(new.dictation.behind.is_empty());
    }
}
