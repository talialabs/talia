//! Speech (`apps/server/src/speech`): dictating into the message field and
//! reading an answer aloud. The HTTP routes are upstream's `voice` group, the
//! live dictation socket is `/ws/voice`.
//!
//! Dictation models are downloaded or linked on this machine; the engine that
//! runs them is a child process (see the as-built note).

mod catalog;
mod cleanup;
mod cloud;
mod dictation;
#[cfg(test)]
mod download_tests;
mod engine;
mod feature;
mod fetch;
mod http;
mod live;
mod local;
mod m4a;
mod math;
mod mp3;
mod platform;
mod post_process;
mod reading;
mod recognizer;
mod slot;
mod socket;
mod status;
mod store;
mod streams;
mod text;
mod upload;
mod words;

pub use feature::SpeechFeature;
// Codex's audio attachments are measured the same way (`talia-codex`).
pub use mp3::{Duration as Mp3Duration, frame_from as mp3_frame_at};
