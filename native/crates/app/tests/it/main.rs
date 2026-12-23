//! The app without a window: made-up threads, and one path through the real server.

use rune::{Env, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Store;

mod activity;
mod alerts;
mod background;
mod browser;
mod calls;
mod changes;
mod code_blocks;
mod commits;
mod conversation;
mod day;
mod devices;
mod dictation;
mod field;
mod find;
mod forks;
mod handoff;
mod issue_links;
mod issues;
mod keyboard;
mod keys;
mod machines;
mod pages;
mod palette;
mod places;
mod pulls;
mod quotes;
mod read_aloud;
mod requests;
mod rewind;
mod scheduled;
mod server;
mod settings;
mod sign_in;
mod subagent;
mod terminal;
mod text;
mod thread_pulls;
mod threads;
mod turns;
mod usage;
mod waits;
mod walk;
mod window;
mod workflows;

const FRAME: f64 = 1.0 / 60.0;

fn scene(name: &str) -> Runtime<App> {
    scene_timed(name, || scenes::NOW)
}

/// A scene whose clock the test moves.
fn scene_timed(name: &str, clock: fn() -> i64) -> Runtime<App> {
    let folder = std::env::temp_dir().join("talia-native-no-session-here");
    let host = host_with(Store::new(folder), clock);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == name)
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    runtime
}

/// Draws until nothing moves any more.
fn settle(runtime: &mut Runtime<App>) {
    // The first frame after a change always draws.
    runtime.update(|_, _| ());
    for _ in 0..600 {
        if !runtime.frame(FRAME) {
            return;
        }
    }
    panic!("the window never comes to rest");
}

fn enter(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    runtime.key(KeyEvent::from(Key::Enter));
}
