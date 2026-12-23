//! Dictating into a markdown field of a pull request's page: a new comment or review summary, a
//! reply, and a comment on a line (`useTextFieldSpeech`). A recording belongs to the field as it
//! was; where the field is no longer shown, it is dropped.

use talia_native_client::Action;
use talia_native_client::dictation::{Ask, Draft, change};

use super::{Dictating, Phase, Run};
use crate::app::Main;
use crate::app::comment_help::Field;
use crate::app::notices::Notice;
use crate::app::pull_code::Tab;

const HIDDEN: &str = "The field you were dictating into is gone. The words were not added.";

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
    /// What was pressed while it recorded, done once the words are there.
    then: Option<Press>,
    /// The project of the pull request, whose words are known to the transcription.
    pub(super) project: String,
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
}

impl Main {
    /// Whether the field takes dictation, as in the web app.
    #[must_use]
    pub fn field_takes_speech(field: Field) -> bool {
        matches!(field, Field::Line | Field::Draft | Field::Reply)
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
        let what = match field {
            Field::Line => self.pull_writing()?.place(),
            Field::Reply => self.pull_replying()?.to_owned(),
            Field::Draft => self.pull_reviewing().to_string(),
            Field::Rewrite | Field::Gone | Field::Body => return None,
        };
        Some(At {
            page: self.pull_key()?,
            tab: self.pull_tab(),
            what,
        })
    }

    fn field_run(&self, field: Field) -> Option<&Run> {
        let run = self.dictation.run.as_ref()?;
        let aimed = run.aimed.as_ref()?;
        (aimed.field == field && self.field_at(field).as_ref() == Some(&aimed.at)).then_some(run)
    }

    /// The field's recording.
    #[must_use]
    pub fn dictating_field(&self, field: Field) -> Option<Dictating<'_>> {
        self.field_run(field).map(Run::shown)
    }

    /// The field holds still while its words are recorded and written.
    #[must_use]
    pub fn field_is_held(&self, field: Field) -> bool {
        self.field_run(field).is_some_and(Run::is_busy)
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
                if let Some(run) = &mut self.dictation.run {
                    run.phase = Phase::Transcribing;
                    let number = run.number;
                    self.act(Action::Voice(Ask::Again { number }));
                }
            }
            _ => self.start_field_dictation(field),
        }
    }

    fn start_field_dictation(&mut self, field: Field) {
        let busy = self.dictation.run.as_ref().is_some_and(Run::is_busy);
        let (false, Some(way), Some(at)) = (busy, self.voice_way(), self.field_at(field)) else {
            return;
        };
        let project = self
            .shown_pull()
            .and_then(|shown| Some(shown.payload.get("projectId")?.as_str()?.to_owned()));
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
        let thread = format!("pull:{}", at.page);
        let aimed = Aimed {
            field,
            at,
            then: None,
            project,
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
                if let Some(aimed) = self
                    .dictation
                    .run
                    .as_mut()
                    .and_then(|run| run.aimed.as_mut())
                {
                    aimed.then = Some(press);
                }
                self.finish_dictation();
                true
            }
            _ => false,
        }
    }

    /// Whether a recording runs for a field that the screen no longer shows.
    pub(super) fn field_recording_hidden(&self) -> bool {
        let run = self.dictation.run.as_ref();
        let aimed = run.and_then(|run| run.aimed.as_ref());
        aimed.is_some_and(|aimed| self.field_at(aimed.field).as_ref() != Some(&aimed.at))
    }

    /// The words of a field are here.
    pub(super) fn field_dictated(&mut self, mut run: Run, transcript: &str) {
        let Some(mut aimed) = run.aimed.take() else {
            return;
        };
        if self.field_at(aimed.field).as_ref() != Some(&aimed.at) {
            self.notify(Notice::error(HIDDEN));
            return;
        }
        if transcript.trim().is_empty() {
            if aimed.then.take().is_some() {
                self.notify(Notice::error("Not sent: no speech was heard."));
            }
            run.phase = Phase::Silent { until: None };
            run.aimed = Some(aimed);
            self.dictation.run = Some(run);
            return;
        }
        let Some(edit) = self.help_edit_mut(aimed.field) else {
            return;
        };
        let (start, end) = edit.range();
        let current = Draft {
            text: edit.text.to_string(),
            start,
            end,
        };
        let Some(change) = change(&run.captured, &current, transcript, "auto") else {
            aimed.then = None;
            run.phase = Phase::Failed {
                message: "The draft changed while voice input was running. The transcript was \
                          not added."
                    .to_owned(),
                again: false,
            };
            run.aimed = Some(aimed);
            self.dictation.run = Some(run);
            return;
        };
        edit.set_selection(change.replaced.start, change.replaced.end);
        edit.insert(&change.inserted);
        edit.set_selection(change.start, change.end);
        match aimed.then {
            None => {}
            Some(Press::Review { mode, .. }) if self.pull_mode() != Some(mode) => {
                self.notify(Notice::error(
                    "Not sent: the kind of review changed while you spoke.",
                ));
            }
            Some(Press::Review { page, mode, head }) => {
                self.send_pull_review(&page, mode, head.as_deref());
            }
            Some(Press::Reply { page, thread }) => self.send_pull_reply(&page, &thread),
            Some(Press::Hold) => self.hold_pull_comment(),
        }
    }

    /// The words could not be had: nothing is sent, and where the field is gone it is said.
    pub(super) fn field_dictation_failed(&mut self, message: &str) {
        let run = self.dictation.run.as_mut();
        if let Some(aimed) = run.and_then(|run| run.aimed.as_mut()) {
            aimed.then = None;
        }
        if self.field_recording_hidden() {
            self.cancel_dictation();
            self.notify(Notice::error(format!("Voice input was lost: {message}")));
        }
    }
}
