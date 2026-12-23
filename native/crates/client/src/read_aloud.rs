//! Reading an answer aloud, as the web app's `speech/readAloud.ts` and its contracts: the words a
//! voice is given ([`speech`], [`pieces`]), the choice the user keeps ([`Settings`]), and the
//! speech a server makes with a provider's key.
//!
//! The app asks with [`Ask`] and hears [`Heard`]. The web app plays the server's MP3 while it is
//! made; this app's player takes a whole recording, so a piece is fetched whole before it is heard.

mod desk;
mod emoji;
mod math;
mod requests;
mod text;

use std::sync::Arc;

pub(crate) use desk::Desk;
pub use requests::{
    Catalog, Model, Provider, SPEEDS, Settings, audio_path, catalog_path, refusal, start,
};
pub use text::{pieces, speech, spoken};

/// The longest text a server takes at once (`SPEECH_SYNTHESIS_MAX_TEXT`).
pub const SERVED_PIECE: usize = 32_000;
/// The longest a system's voice is given at once (`splitReadAloudSpans`).
pub const SYSTEM_PIECE: usize = 3_500;

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// What a provider offers.
    Catalog { number: u64, provider: Provider },
    /// The speech of a text, as `settings` has it. The provider's catalog is asked for first: it
    /// has the model that is used where none is chosen.
    Make {
        number: u64,
        settings: Settings,
        text: String,
    },
    /// What was asked for is not wanted any more.
    Cancel { number: u64 },
}

/// The speech of a piece.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recording {
    pub mp3: Arc<[u8]>,
    /// The speed the provider made it at; the player does the rest.
    pub made_at: Speed,
}

/// A speed in hundredths, so that it can be compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Speed(pub u32);

impl Speed {
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a speed is between 0.5 and 2"
    )]
    pub fn of(speed: f32) -> Self {
        Self((speed * 100.0).round() as u32)
    }

    #[must_use]
    #[expect(clippy::cast_precision_loss, reason = "a small number")]
    pub fn value(self) -> f32 {
        self.0 as f32 / 100.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    Catalog(Result<Catalog, String>),
    Recording(Result<Recording, String>),
}
