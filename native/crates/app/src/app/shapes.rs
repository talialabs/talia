//! How large the videos and pictures are that were shown: what stands under one moves when its room
//! changes.
//!
//! The server does not say it of a video, and it is known only once that has begun to load. So one
//! that is shown for the first time has a room of a set shape, as in the web app, and keeps it; one
//! that is shown again has its own. Of most pictures of an answer the server says it with the answer.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use super::Main;
use super::viewer::{is_attached, kept};

/// Of so many it is known.
const MOST: usize = 2_000;

/// By [`Main::shape_key`].
#[derive(Default)]
pub(super) struct Shapes(HashMap<u64, (u32, u32)>);

impl Shapes {
    fn learn(&mut self, of: u64, size: (u32, u32)) {
        if self.0.len() >= MOST && !self.0.contains_key(&of) {
            self.0.clear();
        }
        self.0.insert(of, size);
    }
}

impl Main {
    /// Of the thread that names it and what `seen` keeps it under, which can be a whole picture
    /// (`data:`).
    fn shape_key(&self, key: &str) -> u64 {
        // One that was sent is the same in every thread.
        let thread = (!is_attached(key)).then(|| self.shelf_of()).flatten();
        let mut hasher = DefaultHasher::new();
        (thread, key).hash(&mut hasher);
        hasher.finish()
    }

    pub(crate) fn shape_of(&self, key: &str) -> Option<(u32, u32)> {
        self.shapes.0.get(&self.shape_key(key)).copied()
    }

    /// How large the picture is that the answer `item` names by `source`, before it is here and when
    /// it cannot be had.
    pub(crate) fn picture_shape(
        &self,
        beside: Option<&str>,
        item: &str,
        source: &str,
    ) -> Option<(u32, u32)> {
        self.shape_of(&kept(beside, source))
            .or_else(|| self.view_of(beside)?.picture_size(item, source))
    }

    /// The pictures that are decoded now.
    pub(super) fn learn_pictures(&mut self) {
        for (key, [width, height]) in self.seen.decoded() {
            let own = self.own_size(&key, (width, height));
            self.learn_shape(&key, own);
        }
    }

    pub(super) fn learn_shape(&mut self, key: &str, size: (u32, u32)) {
        let of = self.shape_key(key);
        self.shapes.learn(of, size);
    }
}
