//! This machine's sound for reading aloud: the player of a server's recording, and the system's
//! voices. Only the app itself is given one; a picture or a test makes no sound.

use std::cell::OnceCell;
use std::rc::Rc;
use std::time::Duration;

use rune::{
    AudioClip, AudioClipPlayer, AudioOutputState, Speech, SpeechEvent, SpeechOptions, UtteranceId,
    Waker,
};
use talia_native_client::read_aloud::Settings;

/// Something that can be heard. It starts silent; dropping it silences it.
pub trait Playing {
    /// Starts, or goes on.
    fn play(&mut self);
    fn pause(&mut self);
    /// From now on at this speed. False when it cannot change what it has started.
    fn set_rate(&mut self, rate: f32) -> bool;
    /// Whether it has ended, and if it could not be heard, why.
    fn ended(&mut self) -> Option<Result<(), String>>;
    /// The byte of the text that is being said, when the voice says.
    fn word(&self) -> Option<usize> {
        None
    }
    /// Seconds of sound it has given out since it was made; 0 when it does not say.
    fn heard(&self) -> f32 {
        0.0
    }
    /// Goes to this second of a recording.
    fn seek(&mut self, _seconds: f32) {}
}

pub trait Speaker {
    /// A player of a recording, at `rate`.
    ///
    /// # Errors
    /// When the recording cannot be read, or nothing can be played.
    fn recording(
        &self,
        mp3: &[u8],
        rate: f32,
        waker: Option<Waker>,
    ) -> Result<Box<dyn Playing>, String>;

    /// The system's voice saying `text`.
    ///
    /// # Errors
    /// When this machine has no voice.
    fn voice(
        &self,
        text: &str,
        settings: &Settings,
        waker: Option<Waker>,
    ) -> Result<Box<dyn Playing>, String>;

    /// The system's voices: each one's id and name.
    fn voices(&self) -> Vec<(String, String)>;
}

#[derive(Default)]
struct Machine {
    speech: OnceCell<Speech>,
}

/// This machine's speaker.
#[must_use]
pub fn machine() -> Rc<dyn Speaker> {
    Rc::new(Machine::default())
}

const UNPLAYABLE: &str = "Could not play the generated speech.";
const NO_VOICE: &str = "System voices are not available on this computer.";

struct Clip(AudioClipPlayer);

impl Playing for Clip {
    fn play(&mut self) {
        self.0.play();
    }

    fn pause(&mut self) {
        self.0.pause();
    }

    fn set_rate(&mut self, rate: f32) -> bool {
        self.0.set_rate(rate);
        true
    }

    fn ended(&mut self) -> Option<Result<(), String>> {
        matches!(self.0.state(), AudioOutputState::Ended).then_some(Ok(()))
    }

    fn heard(&self) -> f32 {
        self.0.position().duration().as_secs_f32()
    }

    fn seek(&mut self, seconds: f32) {
        self.0.seek(Duration::from_secs_f32(seconds.max(0.0)));
    }
}

struct Said {
    speech: Speech,
    text: String,
    options: SpeechOptions,
    utterance: Option<UtteranceId>,
}

impl Playing for Said {
    fn play(&mut self) {
        match self.utterance {
            Some(_) => self.speech.resume(),
            None => {
                let text = self.text.clone();
                self.utterance = Some(self.speech.speak(text, &self.options));
            }
        }
    }

    fn pause(&mut self) {
        self.speech.pause();
    }

    fn set_rate(&mut self, _: f32) -> bool {
        false
    }

    fn ended(&mut self) -> Option<Result<(), String>> {
        let mine = self.utterance?;
        self.speech
            .take_events()
            .into_iter()
            .find_map(|event| match event {
                SpeechEvent::Finished { id } if id == mine => Some(Ok(())),
                SpeechEvent::Failed { id, .. } if id == mine => Some(Err(
                    "The system voice could not read this response.".to_owned(),
                )),
                _ => None,
            })
    }

    fn word(&self) -> Option<usize> {
        let (id, range) = self.speech.active_word()?;
        (Some(id) == self.utterance).then_some(range.start)
    }
}

impl Drop for Said {
    fn drop(&mut self) {
        if self.utterance.is_some() {
            self.speech.stop();
        }
    }
}

impl Speaker for Machine {
    fn recording(
        &self,
        mp3: &[u8],
        rate: f32,
        waker: Option<Waker>,
    ) -> Result<Box<dyn Playing>, String> {
        let clip = AudioClip::decode(mp3.to_vec()).map_err(|_| UNPLAYABLE.to_owned())?;
        let player = AudioClipPlayer::open(clip).map_err(|_| UNPLAYABLE.to_owned())?;
        if let Some(waker) = waker {
            player.set_waker(waker);
        }
        player.set_rate(rate);
        Ok(Box::new(Clip(player)))
    }

    fn voice(
        &self,
        text: &str,
        settings: &Settings,
        waker: Option<Waker>,
    ) -> Result<Box<dyn Playing>, String> {
        let speech = self.speech.get_or_init(Speech::new);
        if let Some(waker) = waker {
            speech.set_waker(waker);
        }
        if !speech.is_available() {
            return Err(NO_VOICE.to_owned());
        }
        let language = (settings.language != "auto").then(|| settings.language.clone());
        let options = SpeechOptions::new()
            .voice(settings.voice.clone())
            .language(language.unwrap_or_default())
            .rate(settings.speed);
        Ok(Box::new(Said {
            speech: speech.clone(),
            text: text.to_owned(),
            options,
            utterance: None,
        }))
    }

    fn voices(&self) -> Vec<(String, String)> {
        let speech = self.speech.get_or_init(Speech::new);
        let voices = speech.voices();
        let named = |voice: &rune::SpeechVoice| {
            let name = format!("{} ({})", voice.name, voice.language);
            (voice.id.clone(), name)
        };
        voices.iter().map(named).collect()
    }
}
