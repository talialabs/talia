//! "Raw audio": the microphone records a file that is attached to the message, and no
//! transcription service hears it. It is a recording like any other until it ends (one at a time,
//! the same ways to stop and cancel it).
//!
//! A person's voice. It is a file of the message: kept in the drafts on this machine, and sent to
//! the thread's server as every attached file is.
//!
//! Here too, of every attached file: when the person throws it away the server's copy, which no
//! message has claimed, is deleted ([`Main::release_uploads`]), unless something else still holds
//! it.

use std::collections::{HashMap, HashSet};

use serde_json::json;
use talia_native_client::Call;
use talia_native_client::places::files::{File, Upload};
use talia_native_client::raw_audio::{MOST_SAMPLES, accepts_audio, name, wav};

use super::{Main, Phase, Sending};
use crate::app::notices::Notice;
use crate::app::places::EXPIRED;
use crate::app::settings::Page;

const TOLD: &str = "This model accepts audio. You can turn on raw audio in Voice settings.";
const TOO_LONG: &str = "The recording reached the attachment size limit and was stopped.";
const LEFT: &str = "Not sent: you left the thread. The recording is attached to its message.";
const LOST: &str = "Could not finish voice recording.";
pub(super) const NOT_SENT: &str = LEFT;
const BEFORE_EDIT: &str = "The recording is attached to the thread's own message, \
                           not to the queued one.";
const NOT_OPEN: &str = "Nothing was recorded: the microphone was not open yet.";
const NO_SOUND: &str = "No speech heard: no recording was attached.";
const UNVERIFIED: &str = "Uploaded file could not be verified. Retry when the server reconnects.";

/// What is known of the files the server was given.
#[derive(Default)]
pub(super) struct Sent {
    /// The server's name for each, by the file's number: known before the bytes are there.
    ids: HashMap<u64, String>,
    /// Those thrown away. An upload of one that is still under way is not to stay.
    thrown: HashSet<u64>,
}

impl Main {
    /// The model of the open thread's next message hears a recording, and a file can go with it
    /// (`acceptsAudio`): not while a question is answered, nor while a queued message is edited
    /// (which takes no new files here), nor to several models at once.
    #[must_use]
    pub fn model_hears(&self) -> bool {
        self.asking.is_none()
            && self.editing_queued().is_none()
            && self.several_models().is_none()
            && self.selection().is_some_and(|chosen| {
                let config = self.settings.config().value();
                accepts_audio(config, &chosen.instance_id, &chosen.model)
            })
    }

    /// The microphone's button records a file: of the recording there is, else of the next one
    /// (`rawAudio`).
    #[must_use]
    pub fn attaches_audio(&self) -> bool {
        let run = self.dictation.run.as_ref().filter(|run| {
            run.note.is_none() && run.is_busy() && Some(run.thread.as_str()) == self.thread_id()
        });
        match run {
            Some(run) => run.audio.is_some(),
            None => self.next_attaches_audio(),
        }
    }

    pub(super) fn next_attaches_audio(&self) -> bool {
        self.dictation.source.is_some() && self.raw_audio() && self.model_hears()
    }

    /// The person has switched "Raw audio" on, on this device.
    #[must_use]
    pub fn raw_audio(&self) -> bool {
        self.dictation.device.raw_audio == Some(true)
    }

    /// Once: the first dictation to a model that hears says that it could be sent the recording.
    pub(super) fn tell_of_raw_audio(&mut self) {
        if self.dictation.device.raw_audio.is_some() || !self.model_hears() {
            return;
        }
        let keep = |device: &mut talia_native_client::dictation::VoiceDevice| {
            device.raw_audio.get_or_insert(false);
        };
        if let Some(store) = self.choices_store() {
            let (device, kept) = store.change_voice_device(keep);
            self.voice_device_is(device, kept);
        } else {
            keep(&mut self.dictation.device);
        }
        if !self.raw_audio() {
            let told = Notice::info(TOLD)
                .action("Voice settings", |main| main.open_settings(Page::Voice))
                .action_goes()
                .lasting(8_000);
            self.notify(told);
        }
    }

    /// The thread's draft is thrown away, or the thread is gone: so is what is being recorded
    /// for it, which would else keep the microphone open and, as a file, be sent afterwards.
    pub(in crate::app) fn drop_recording_of(&mut self, thread: &str) {
        if self.dictation.thread() == Some(thread) {
            self.cancel_dictation();
        }
    }

    /// The thread's draft moves away: what is being recorded for it goes into it first.
    pub(in crate::app) fn finish_recording_of(&mut self, thread: &str) {
        if self.records_for(thread) {
            self.finish_dictation();
        }
    }

    /// Words were spoken for this thread that are not written down yet, so that only this server
    /// can still do it. A recording that goes as a file is not one of them.
    pub(in crate::app) fn awaits_spoken_words(&self, thread: &str) -> bool {
        let run = self.dictation.run.as_ref();
        let asking = run.is_some_and(|run| {
            let kept = matches!(run.phase, Phase::Failed { again: true, .. });
            run.thread == thread && run.audio.is_none() && (run.is_busy() || kept)
        });
        let going = self.dictation.send_now.as_ref();
        asking || going.is_some_and(|send| send.thread == thread && !send.recorded)
    }

    /// Something is being said for this thread's message, and is not yet in it.
    pub(in crate::app) fn is_dictating_for(&self, thread: &str) -> bool {
        let run = self.dictation.run.as_ref();
        let going = self.dictation.send_now.as_ref();
        run.is_some_and(|run| run.thread == thread && run.is_busy())
            || going.is_some_and(|send| send.thread == thread)
    }

    /// A queued message is taken up to be written anew: what is being recorded goes into the
    /// thread's own message first, where it began, and is not sent.
    pub(in crate::app) fn finish_recording_before_edit(&mut self, thread: &str) {
        let recorded = |send: &mut Sending| send.recorded && send.thread == thread;
        if self.dictation.send_now.take_if(recorded).is_some() {
            self.notify(Notice::error(BEFORE_EDIT));
        } else if self.records_for(thread) {
            let had = self.files_for(thread).len();
            let run = self.dictation.run.as_ref();
            let asking = run.is_some_and(|run| run.phase == Phase::Preparing);
            self.finish_dictation();
            // Said as it went: only a file that is there was attached.
            let phase = self.dictation.run.as_ref().map(|run| &run.phase);
            let said = if self.files_for(thread).len() > had {
                Notice::info(BEFORE_EDIT)
            } else if matches!(phase, Some(Phase::Failed { .. })) {
                Notice::error(LOST)
            } else if asking && phase.is_none() {
                Notice::info(NOT_OPEN)
            } else {
                Notice::info(NO_SOUND)
            };
            self.notify(said);
        }
    }

    /// The app goes: what is being recorded goes into its draft first, which is kept.
    pub(crate) fn keep_recording(&mut self) {
        let thread = self.dictation.run.as_ref().map(|run| run.thread.clone());
        if let Some(thread) = thread {
            self.finish_recording_of(&thread);
        }
    }

    fn records_for(&self, thread: &str) -> bool {
        let run = self.dictation.run.as_ref();
        run.is_some_and(|run| run.audio.is_some() && run.thread == thread && run.is_busy())
    }

    /// The recording has as much sound as a file may have: it ends here.
    pub(super) fn end_a_long_recording(&mut self) -> bool {
        let audio = self
            .dictation
            .run
            .as_ref()
            .and_then(|run| run.audio.as_ref());
        if audio.is_none_or(|audio| audio.len() < MOST_SAMPLES) {
            return false;
        }
        self.notify(Notice::warning(TOO_LONG));
        self.finish_dictation();
        true
    }

    /// The microphone is closed: what it heard goes into the message of the thread it was
    /// recorded in, and the message goes if Send was pressed.
    pub(super) fn attach_recording(&mut self) {
        let Some(mut run) = self.dictation.run.take() else {
            return;
        };
        // The tick is what sends the message, or takes the note away.
        if let Some(waker) = &self.dictation.waker {
            waker();
        }
        let mut samples = run.audio.take().unwrap_or_default();
        samples.truncate(MOST_SAMPLES);
        if samples.is_empty() {
            if run.send.take().is_some() || run.left {
                self.notify(Notice::error("Not sent: no speech was heard."));
            }
            run.phase = Phase::Silent { until: None };
            self.dictation.run = Some(run);
            return;
        }
        let name = name(self.ways.now);
        let attached = self.attach_typed(&run.thread, &name, wav(&samples), Some("audio/wav"));
        if attached.is_none() {
            run.send = None;
            run.phase = Phase::Failed {
                message: LOST.to_owned(),
                again: false,
            };
            self.dictation.run = Some(run);
            return;
        }
        if run.left {
            self.notify(Notice::error(LEFT));
        }
        self.dictation.send_now = run.send.map(|queue| Sending {
            recorded: true,
            queue,
            thread: run.thread,
            aim: run.aim,
        });
    }

    /// The server has named an upload. False when its file was thrown away meanwhile: its bytes
    /// are not sent.
    pub(in crate::app) fn upload_named(&mut self, tag: u64, id: &str) -> bool {
        let sent = &mut self.dictation.sent;
        let before = sent.ids.insert(tag, id.to_owned());
        let wanted = !sent.thrown.contains(&tag);
        // Sent again after a try whose end was not heard: what that one left goes.
        if let Some(before) = before.filter(|before| before != id) {
            self.delete_unheld(&before);
        }
        if !wanted {
            self.delete_upload(id);
        }
        wanted
    }

    /// An upload ended: what arrived of a file that was thrown away meanwhile is deleted.
    pub(in crate::app) fn upload_arrived(&mut self, tag: u64) {
        let sent = &self.dictation.sent;
        if sent.thrown.contains(&tag)
            && let Some(id) = sent.ids.get(&tag).cloned()
        {
            self.delete_upload(&id);
        }
    }

    /// These files were taken out of a draft. The server's copy, which no message has claimed,
    /// is deleted too (`releaseDraftAttachment`).
    pub(in crate::app) fn release_uploads(&mut self, files: &[File]) {
        for file in files {
            let sent = &mut self.dictation.sent;
            sent.thrown.insert(file.tag);
            let id = match &file.upload {
                Upload::Done(id) => Some(id.clone()),
                _ => sent.ids.get(&file.tag).cloned(),
            };
            if let Some(id) = id {
                self.delete_unheld(&id);
            }
        }
    }

    /// These files are about to be uploaded anew: the copies the server has go. A file of which
    /// only the id was kept cannot be uploaded anew, so that copy is the only one, and stays.
    pub(in crate::app) fn release_sent_anew(&mut self, files: &[File]) {
        let anew = files.iter().filter(|file| !file.bytes.is_empty());
        self.release_uploads(&anew.cloned().collect::<Vec<_>>());
    }

    /// Deletes an upload that a file no longer names, unless something else does: a draft, a
    /// message that waits or is on its way, the stash, or what can still be brought back.
    fn delete_unheld(&mut self, id: &str) {
        if !self.holds_upload(id) {
            self.delete_upload(id);
        }
    }

    fn holds_upload(&self, id: &str) -> bool {
        let named = |file: &File| matches!(&file.upload, Upload::Done(held) if held == id);
        let attached = self.attached_files().values().flatten();
        let mut going = attached.filter(|file| {
            let sent = self.dictation.sent.ids.get(&file.tag);
            sent.is_some_and(|sent| sent == id)
        });
        going.next().is_some()
            || self.discarded_files().any(named)
            || self.gone_files().any(named)
            || self.unsent_now().iter().any(|one| {
                let messages = [Some(&one.written), one.asked.as_ref()];
                let mut messages = messages.into_iter().flatten().chain(&one.sending);
                messages.any(|message| message.files.iter().any(named))
            })
    }

    /// Asks the server whether it still has an upload (`verifyPersistedAttachmentUpload`): the
    /// file is sent again only if it does not.
    pub(in crate::app) fn verify_upload(&mut self, thread: String, tag: u64, id: String) {
        // Thrown away before the answer, it is deleted all the same.
        self.dictation.sent.ids.insert(tag, id.clone());
        let resource = json!({ "_tag": "attachment", "attachmentId": id });
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.upload_is(&thread, tag, Upload::Done(id)),
            Err(refusal) if refusal.tag == "AssetAttachmentNotFoundError" => {
                main.dictation.sent.ids.remove(&tag);
                let files = main.files_for(&thread);
                let bytes = files.iter().find(|file| file.tag == tag);
                match bytes.map(|file| file.bytes.is_empty()) {
                    Some(false) => main.upload_file(thread, tag),
                    Some(true) => main.upload_is(&thread, tag, Upload::Failed(EXPIRED.to_owned())),
                    None => {}
                }
            }
            Err(_) => main.upload_is(&thread, tag, Upload::Failed(UNVERIFIED.to_owned())),
        });
    }

    /// Silent when the server does not confirm it, as the web app is: it deletes an upload that
    /// no message names after a day by itself.
    fn delete_upload(&mut self, id: &str) {
        let call = Call::change("attachments.delete", json!({ "attachmentId": id }));
        self.call(call, |_, _| {});
    }
}

#[cfg(test)]
mod tests {
    use talia_native_client::Action;

    use super::*;
    use crate::app::Server;

    fn kept(tag: u64, bytes: &[u8], id: &str) -> File {
        let mut file = File::new(tag, "notes.txt", bytes.to_vec());
        file.upload = Upload::Done(id.to_owned());
        file
    }

    /// The ids `attachments.delete` was called with.
    fn deleted(main: &Main) -> Vec<String> {
        let Server::Scripted(acts) = &main.server else {
            panic!("a scripted server");
        };
        let calls = acts.iter().filter_map(|act| match act {
            Action::Call { call, .. } if call.method == "attachments.delete" => {
                call.payload["attachmentId"].as_str().map(str::to_owned)
            }
            _ => None,
        });
        calls.collect()
    }

    #[test]
    fn the_copy_of_a_file_that_cannot_be_sent_anew_stays() {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        // Only the second one's id was kept over a restart.
        main.release_sent_anew(&[kept(1, b"here", "a1"), kept(2, b"", "a2")]);
        assert_eq!(deleted(&main), ["a1"]);
    }
}
