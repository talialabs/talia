//! The sounds a thread's alert makes, the web app's two (`sounds/NOTICE.md`). Only the app a user
//! starts plays them: a picture or a test leaves the order where it is.

use rune::{AudioClip, AudioClipPlayer};
use talia_native_client::alerts::Kind;

const COMPLETION: &[u8] = include_bytes!("sounds/notification-completion.mp3");
const INPUT: &[u8] = include_bytes!("sounds/notification-input.mp3");

/// What plays each sound, kept while it may still be heard.
#[derive(Default)]
pub struct Sounds {
    completion: Option<AudioClipPlayer>,
    input: Option<AudioClipPlayer>,
}

impl Sounds {
    /// Plays the sound of an alert. One that is still playing is not started again, as in the web
    /// app: a burst of alerts is one sound. A machine that cannot play says nothing.
    pub fn play(&mut self, kind: Kind) {
        let (kept, bytes) = match kind {
            Kind::Completion => (&mut self.completion, COMPLETION),
            Kind::Input => (&mut self.input, INPUT),
        };
        if kept.as_ref().is_some_and(AudioClipPlayer::is_playing) {
            return;
        }
        let clip = AudioClip::decode(bytes.to_vec()).ok();
        *kept = clip.and_then(|clip| AudioClipPlayer::open(clip).ok());
        if let Some(player) = kept {
            player.play();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sounds_can_be_read() {
        for bytes in [COMPLETION, INPUT] {
            let clip = AudioClip::decode(bytes.to_vec()).expect("an MP3");
            assert!(clip.total_frames() > 0);
        }
    }
}
