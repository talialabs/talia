//! What a page copies when the person watching presses copy or cut, for their
//! own clipboard (`previewClipboard.raw.js` and `takeCopiedText` of
//! `preview/ServerBrowser.ts`). The browser shares one clipboard among all its
//! pages, so it is not read: the copy is noted as it happens, in a world the
//! page cannot reach.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::task::JoinHandle;

use super::tab::Tab;
use crate::cdp::CdpError;

const WORLD: &str = "talia-preview-clipboard";
const SCRIPT: &str = include_str!("../../data/preview_clipboard.js");

#[derive(Default)]
pub(crate) struct Copying {
    /// Where the window of the last copy key ended. The windows do not
    /// overlap, so that what a frame noted belongs to one key.
    keyed_until: Mutex<i64>,
    /// The read of the last key, which the next one waits for.
    last_read: Mutex<Option<JoinHandle<()>>>,
}

impl Tab {
    /// Has every document of the page note what its copy keys copy.
    pub(crate) async fn record_copies(&self) -> Result<(), CdpError> {
        self.call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": SCRIPT, "worldName": WORLD, "runImmediately": true }),
        )
        .await
        .map(drop)
    }

    /// Opens the window of a copy key, before it is sent.
    pub(crate) async fn copy_key_sent(&self) -> i64 {
        loop {
            let now = self.clock.now_millis();
            let until = *self
                .copying
                .keyed_until
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if now > until {
                return now;
            }
            self.clock.sleep(Duration::from_millis(1)).await;
        }
    }

    /// Closes it, once the browser has taken the key.
    pub(crate) fn copy_key_taken(&self) -> i64 {
        let now = self.clock.now_millis();
        *self
            .copying
            .keyed_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = now;
        now
    }

    /// Reads what the key of that window copied and hands it to `deliver`, in
    /// a task: a busy frame answers late, which must not hold later input.
    /// The reads go one by one in the order of the keys, as a later read
    /// discards what an earlier window noted.
    pub(crate) fn read_copy(
        self: &Arc<Self>,
        since: i64,
        until: i64,
        deliver: impl FnOnce(String) + Send + 'static,
    ) {
        let tab = Arc::clone(self);
        let mut last = self
            .copying
            .last_read
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let before = last.take();
        *last = Some(tokio::spawn(async move {
            if let Some(before) = before {
                // One that panicked has had its turn too.
                let _ = before.await;
            }
            if let Some(text) = tab.copied(since, until).await {
                deliver(text);
            }
        }));
    }

    /// What the key of that window copied, in the first frame that did.
    async fn copied(&self, since: i64, until: i64) -> Option<String> {
        let tree = self.call("Page.getFrameTree", json!({})).await.ok()?;
        let mut frames = vec![&tree["frameTree"]];
        let mut copied = None;
        while let Some(node) = frames.pop() {
            if let Some(children) = node["childFrames"].as_array() {
                frames.extend(children.iter().rev());
            }
            // Every frame is asked, so that none keeps what it noted.
            let text = self.copied_in(&node["frame"]["id"], since, until).await;
            copied = copied.or(text.filter(|text| !text.is_empty()));
        }
        copied
    }

    async fn copied_in(&self, frame: &Value, since: i64, until: i64) -> Option<String> {
        let world = self
            .call(
                "Page.createIsolatedWorld",
                json!({ "frameId": frame, "worldName": WORLD }),
            )
            .await
            .ok()?;
        let expression = format!("globalThis.takeCopy?.({since}, {until})");
        let context = world["executionContextId"].as_i64()?;
        let answer = self.read_in(context, &expression).await.ok()?;
        answer.as_str().map(str::to_owned)
    }
}
