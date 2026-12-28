//! The wheel with Control, which is also how a pinch comes: a page that does
//! not zoom itself by it must not be scrolled by it. talia's own.

use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use super::tab::Tab;

const WORLD: &str = "talia-preview-wheel";
const SCRIPT: &str = include_str!("../../data/control_wheel.js");

impl Tab {
    /// From now on no document of the page is scrolled by it. Only once
    /// somebody turns it: a page with such a listener scrolls less smoothly.
    pub(crate) async fn control_wheel_scrolls_nothing(&self) {
        if self.keeps_control_wheel.swap(true, Ordering::SeqCst) {
            return;
        }
        for apart in self.frames_apart() {
            self.keep_control_wheel_apart(&apart.session);
        }
        // Without it the page scrolls, which is no reason to keep the wheel from it.
        let _ = self
            .call("Page.addScriptToEvaluateOnNewDocument", keeper())
            .await;
    }

    /// The same of a frame kept apart, once the page has it.
    pub(super) fn keep_control_wheel_apart(&self, session: &str) {
        if self.keeps_control_wheel.load(Ordering::SeqCst) {
            self.tell_in(session, "Page.addScriptToEvaluateOnNewDocument", keeper());
        }
    }
}

fn keeper() -> Value {
    json!({ "source": SCRIPT, "worldName": WORLD, "runImmediately": true })
}
