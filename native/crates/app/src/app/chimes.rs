//! The two sounds of the web app's notifications (`playNotificationSound`), played by this app.

use rune::{AudioClip, AudioClipPlayer};
use talia_native_client::alerts::Kind;

const COMPLETION: &[u8] = include_bytes!("../../assets/notification-completion.mp3");
const INPUT: &[u8] = include_bytes!("../../assets/notification-input.mp3");

/// What has played each sound, once it was needed.
#[derive(Default)]
pub struct Chimes([Option<AudioClipPlayer>; 2]);

impl Chimes {
    pub(super) fn play(&mut self, kind: Kind) {
        let (slot, bytes) = match kind {
            Kind::Completion => (0, COMPLETION),
            Kind::Input => (1, INPUT),
        };
        let player = &mut self.0[slot];
        if player.is_none() {
            // A device that does not open is tried again at the next alert.
            let clip = AudioClip::decode(bytes.to_vec()).ok();
            *player = clip.and_then(|clip| AudioClipPlayer::open(clip).ok());
        }
        // A burst of one sound is one sound.
        if let Some(player) = player
            && !player.is_playing()
        {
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
            let clip = AudioClip::decode(bytes.to_vec()).expect("a sound");
            assert!(clip.total_frames() > 0);
        }
    }
}
