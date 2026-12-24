//! This machine's microphone, through Rune. It is open while a [`Recording`] lives, and no longer.

use std::sync::{Arc, Mutex, PoisonError};

use rune::{
    AudioInputConfig, AudioInputError, AudioInputState, AudioInputStream, MicPermission, Recorder,
    Waker, list_audio_input_devices,
};
use talia_native_client::dictation::{ChosenMicrophone, RATE};

/// Takes the sound, one channel, from the thread that records.
pub type Hear = Box<dyn FnMut(&[f32]) + Send>;

/// Rune's stream, closed when it is dropped. Rune's own drop does not do it: what captures holds
/// the stream too, so without `stop` the microphone stays open until the app ends, and goes on
/// being heard.
struct Open(AudioInputStream);

impl Open {
    fn lost(&self) -> bool {
        matches!(self.0.state(), AudioInputState::DeviceLost(_))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // Nothing is heard from here on, however long the closing takes.
        self.0.set_callback(None);
        // It waits for a read that may go on for long, as of an input that gives no sound. The
        // window must not wait with it.
        let stream = self.0.clone();
        let closing = std::thread::Builder::new()
            .name("microphone-close".to_owned())
            .spawn(move || stream.stop());
        if closing.is_err() {
            self.0.stop();
        }
    }
}

/// An open microphone.
pub struct Recording {
    /// Samples a second.
    pub rate: u32,
    /// Whether the input went away while it recorded. Dropping this closes the microphone.
    pub lost: Box<dyn Fn() -> bool>,
}

// The web app's words.
const NONE: &str = "No microphone found.";
pub(crate) const REFUSED: &str = if cfg!(target_os = "macos") {
    "Microphone access is required for voice input. Allow it in System Settings → Privacy & \
     Security → Microphone."
} else {
    "Microphone access is required for voice input. Allow access in your system settings and \
     try again."
};
const FAILED: &str = "Could not start voice recording.";

/// What the system says to a wish to record.
pub enum Opened {
    Recording(Recording),
    /// The person is being asked. Answers nothing until they have said whether it may.
    Asking(Box<dyn Fn() -> Option<bool>>),
}

/// The inputs of this machine.
#[must_use]
pub fn list() -> Vec<ChosenMicrophone> {
    let devices = list_audio_input_devices().into_iter();
    devices
        .map(|one| ChosenMicrophone {
            id: one.id,
            name: one.name,
        })
        .collect()
}

/// The chosen input, or the system's when it is not there (the web app's order of microphones
/// ends with the system's).
fn there<'a>(chosen: Option<&'a str>, found: &[ChosenMicrophone]) -> Option<&'a str> {
    chosen.filter(|id| found.iter().any(|one| one.id == *id))
}

/// Records from the input `device`, or this machine's default one. `waker` is told of new sound and of its end.
///
/// # Errors
/// What to tell the user.
pub fn open(device: Option<&str>, hear: Hear, waker: Option<Waker>) -> Result<Opened, String> {
    // Asked of a microphone it refuses, macOS gives silence and no error.
    let permission = Recorder::permission();
    if matches!(
        permission,
        MicPermission::Denied | MicPermission::Restricted
    ) {
        return Err(REFUSED.to_owned());
    }
    // A stream opened before the person has answered records nothing and says nothing of it.
    if permission == MicPermission::Undetermined {
        let answer = Arc::new(Mutex::new(None));
        let kept = Arc::clone(&answer);
        Recorder::request_permission(move |said| {
            *kept.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(said == MicPermission::Granted);
            if let Some(waker) = waker {
                waker();
            }
        });
        return Ok(Opened::Asking(Box::new(move || {
            *answer.lock().unwrap_or_else(PoisonError::into_inner)
        })));
    }
    let device = device.and_then(|id| there(Some(id), &list()));
    record(hear, waker, |config| {
        AudioInputStream::open(match device {
            Some(id) => config.device_id(id),
            None => config,
        })
    })
    .map(Opened::Recording)
}

fn record(
    hear: Hear,
    waker: Option<Waker>,
    stream: impl FnOnce(AudioInputConfig) -> Result<AudioInputStream, AudioInputError>,
) -> Result<Recording, String> {
    let hear = Mutex::new(hear);
    let mut config = AudioInputConfig::new(RATE, 1).on_samples(move |samples| {
        (hear.lock().unwrap_or_else(PoisonError::into_inner))(samples);
    });
    if let Some(waker) = waker {
        config = config.waker(waker);
    }
    let stream = stream(config).map_err(|error| {
        let words = match error {
            AudioInputError::DeviceNotFound(_) => NONE,
            AudioInputError::PermissionDenied(_) => REFUSED,
            _ => FAILED,
        };
        words.to_owned()
    })?;
    let open = Open(stream);
    Ok(Recording {
        rate: open.0.sample_rate(),
        lost: Box::new(move || open.lost()),
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use rune::AudioInputFeeder;

    use super::*;

    /// A stream that a test feeds: no device is opened.
    fn made_up() -> (Recording, AudioInputFeeder, Arc<Mutex<Vec<f32>>>) {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&heard);
        let hear: Hear = Box::new(move |samples| {
            let mut kept = kept.lock().expect("a lock");
            kept.extend_from_slice(samples);
        });
        let feeder = Rc::new(RefCell::new(None));
        let fed = Rc::clone(&feeder);
        let recording = record(hear, None, move |config| {
            let (stream, feeder) = AudioInputStream::open_synthetic(config)?;
            *fed.borrow_mut() = Some(feeder);
            Ok(stream)
        });
        let feeder = feeder.borrow_mut().take().expect("a feeder");
        (recording.expect("a stream"), feeder, heard)
    }

    #[test]
    fn the_sound_is_heard_until_the_recording_is_dropped() {
        let (recording, feeder, heard) = made_up();
        assert_eq!(recording.rate, 16_000);
        feeder.push_samples(&[0.5, -0.5]);
        assert_eq!(*heard.lock().expect("a lock"), [0.5, -0.5]);
        assert!(feeder.is_active());
        assert!(!(recording.lost)());
        drop(recording);
        // It is closed on a thread of its own.
        let start = std::time::Instant::now();
        while feeder.is_active() {
            assert!(start.elapsed().as_secs() < 10, "still open");
            std::thread::yield_now();
        }
        feeder.push_samples(&[0.25]);
        assert_eq!(heard.lock().expect("a lock").len(), 2);
    }

    /// What captures holds the stream as well, on Linux, macOS and Windows: the thread that reads
    /// it or the system's callback.
    #[test]
    fn a_dropped_recording_closes_a_stream_that_the_capture_still_holds() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&heard);
        let hear: Hear = Box::new(move |samples| {
            kept.lock().expect("a lock").extend_from_slice(samples);
        });
        let held = Rc::new(RefCell::new(None));
        let given = Rc::clone(&held);
        let recording = record(hear, None, move |config| {
            let (stream, feeder) = AudioInputStream::open_synthetic(config)?;
            *given.borrow_mut() = Some((stream.clone(), feeder));
            Ok(stream)
        });
        let (capture, feeder) = held.borrow_mut().take().expect("a stream");
        feeder.push_samples(&[0.5]);
        assert_eq!(heard.lock().expect("a lock").len(), 1);
        drop(recording.expect("a stream"));
        feeder.push_samples(&[0.25]);
        assert_eq!(heard.lock().expect("a lock").len(), 1, "still heard");
        let start = std::time::Instant::now();
        while capture.is_running() {
            assert!(start.elapsed().as_secs() < 10, "still open");
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_chosen_input_that_is_gone_gives_way_to_the_systems() {
        let found = [ChosenMicrophone {
            id: "desk".to_owned(),
            name: "Desk".to_owned(),
        }];
        assert_eq!(there(Some("desk"), &found), Some("desk"));
        assert_eq!(there(Some("headset"), &found), None);
        assert_eq!(there(None, &found), None);
    }

    #[test]
    fn an_input_that_goes_away_is_noticed() {
        let (recording, feeder, _) = made_up();
        feeder.disconnect("unplugged");
        assert!((recording.lost)());
    }

    #[test]
    fn what_goes_wrong_is_said_in_the_web_apps_words() {
        for (error, words) in [
            (AudioInputError::DeviceNotFound(String::new()), NONE),
            (AudioInputError::PermissionDenied(String::new()), REFUSED),
            (AudioInputError::Unsupported, FAILED),
        ] {
            let failed = record(Box::new(|_| {}), None, |_| Err(error));
            assert_eq!(failed.err().as_deref(), Some(words));
        }
    }
}
