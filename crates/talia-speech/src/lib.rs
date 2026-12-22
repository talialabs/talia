//! Speech (`apps/server/src/speech`): dictating into the message field and
//! reading an answer aloud. The HTTP routes are upstream's `voice` group, the
//! live dictation socket is `/ws/voice`.
//!
//! No local model runs: this server has no speech engine (see the as-built
//! note). The routes answer as upstream's do where no model is installed.

mod catalog;
mod cloud;
mod feature;
mod http;
mod local;
mod mp3;
mod platform;
mod post_process;
mod socket;
mod status;
mod store;
mod streams;
mod text;
mod upload;
mod words;

pub use feature::SpeechFeature;
