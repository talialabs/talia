//! "Raw audio" on the settings page "Voice".

use rune::El;

use crate::app::{App, Main};
use crate::look::Look;
use crate::settings_page::card;
use crate::voice_words_view::toggle;

/// None when this app cannot record.
pub fn section(look: &Look, main: &Main) -> Option<El> {
    main.has_microphone().then(|| {
        let on = main.raw_audio();
        let row = toggle(
            look,
            "voice-raw-audio",
            "Raw audio",
            "Attach a recording instead of transcribing it when the model supports audio.",
            on,
            move |app: &mut App| {
                app.choose_voice_device(|device| device.raw_audio = Some(!on));
            },
        );
        card(look, vec![row]).key("voice-raw-audio-card")
    })
}
