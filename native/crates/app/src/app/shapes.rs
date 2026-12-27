//! How large the videos are that were shown. The server does not say it and it is known only once a
//! video has begun to load. So one that is shown for the first time has a room of a set shape, as in
//! the web app; one that is shown again has its own. Neither changes while it is on the screen:
//! what stands under it would move.

use std::collections::HashMap;

use super::Main;
use super::viewer::is_attached;

/// Of so many it is known.
const MOST: usize = 2_000;

/// By the thread that names the video, and by what `seen` keeps it under.
#[derive(Default)]
pub(super) struct Shapes(HashMap<(String, String), (u32, u32)>);

impl Shapes {
    fn learn(&mut self, of: (String, String), size: (u32, u32)) {
        if self.0.len() >= MOST && !self.0.contains_key(&of) {
            self.0.clear();
        }
        self.0.insert(of, size);
    }
}

impl Main {
    fn shape_key(&self, key: &str) -> (String, String) {
        // One that was sent is the same in every thread.
        let thread = (!is_attached(key)).then(|| self.shelf_of()).flatten();
        (thread.unwrap_or_default(), key.to_owned())
    }

    pub(super) fn shape_of(&self, key: &str) -> Option<(u32, u32)> {
        self.shapes.0.get(&self.shape_key(key)).copied()
    }

    pub(super) fn learn_shape(&mut self, key: &str, size: (u32, u32)) {
        let of = self.shape_key(key);
        self.shapes.learn(of, size);
    }
}
