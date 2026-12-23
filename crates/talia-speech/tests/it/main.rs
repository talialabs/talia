//! The speech feature as the server assembles it, with real settings and a
//! session check of its own. `../upstream/expected.json` is what upstream's
//! server answered to the same requests.

mod cleanup;
mod cloud;
mod dictation;
mod engine;
mod formulas;
mod models;
mod reading;
mod replay;
mod server;
mod socket;
mod tagger;
