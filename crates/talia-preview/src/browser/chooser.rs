//! The file picker a page opens. The browser's own is never shown: whoever
//! holds the tab is asked for the files, or an agent's `upload` answers
//! (`ServerBrowser.ts`, `offerFileChooser` and what follows it).
//!
//! This gives a page files, the person's and the server's, so all of it is
//! here, with the route the person's come in by (`stream/files.rs`).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_prims::timeout;

use super::engine::Engine;
use super::tab::Tab;
use super::viewer::Output;
use crate::cdp::CdpError;

/// What Playwright, and so upstream, refuses to hand a page at once. A message
/// of 100 MiB would close the browser.
const MOST_SENT: usize = 50 * 1024 * 1024;
const ACCEPT_LIMIT: usize = 1024;
/// Playwright's time for `setFiles`: a page in a loop takes nothing.
const SET_TIMEOUT: Duration = Duration::from_secs(30);

/// What the engine says of the picker's input, unless its document is gone.
const ACCEPTS: &str = "function(node) {
  return node.ownerDocument === document ? node.getAttribute('accept') ?? '' : null;
}";
/// Playwright's own way of giving an input files that are not on disk.
const SET_FILES: &str = "function(node, payloads) {
  return this.setInputFiles(this.retarget(node, 'follow-label'), payloads);
}";

/// A file of the person's.
pub(crate) struct Sent {
    pub name: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// The picker that is open.
#[derive(Clone, Debug)]
pub(crate) struct Chooser {
    /// Which offer only answers; new for each viewer it is made to.
    pub id: String,
    pub multiple: bool,
    pub accept: String,
    frame: String,
    /// The engine of the input's frame, and the input in its world.
    pub engine: Engine,
    pub input: String,
    offered_to: Option<String>,
    /// Which of the page's pickers it is.
    pub number: u64,
}

impl Chooser {
    fn message(&self) -> Value {
        json!({
            "type": "fileChooser",
            "id": self.id,
            "multiple": self.multiple,
            "accept": self.accept,
        })
    }
}

#[derive(Debug, Default)]
pub(crate) struct Choosers {
    /// How many pickers the page has opened, and the latest still open.
    state: Mutex<(u64, Option<Chooser>)>,
}

impl Tab {
    fn chooser_state(&self) -> MutexGuard<'_, (u64, Option<Chooser>)> {
        self.choosers
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn chooser(&self) -> Option<Chooser> {
        self.chooser_state().1.clone()
    }

    fn release_input(&self, input: &str) {
        // Sent at once; the answer says nothing.
        drop(self.browser.connection.send(
            &self.session,
            "Runtime.releaseObject",
            json!({ "objectId": input }),
        ));
    }

    fn say_closed(&self, chooser: &Chooser) {
        self.broadcast(&json!({ "type": "fileChooserClosed", "id": chooser.id }));
        self.release_input(&chooser.input);
    }

    /// `Page.fileChooserOpened`. Looking at the input waits for the page, which
    /// may be showing a dialog, so it runs beside what reads the page's events.
    pub(crate) fn chooser_opened(self: &Arc<Self>, event: &Value) {
        let (Some(frame), Some(node)) =
            (event["frameId"].as_str(), event["backendNodeId"].as_i64())
        else {
            return;
        };
        let number = {
            let mut state = self.chooser_state();
            state.0 += 1;
            state.0
        };
        let (tab, frame) = (Arc::clone(self), frame.to_owned());
        let multiple = event["mode"] == "selectMultiple";
        tokio::spawn(async move {
            if let Err(error) = tab.offer_chooser(frame, node, multiple, number).await {
                tracing::debug!(%error, "a page's file picker was not offered");
            }
        });
    }

    async fn offer_chooser(
        &self,
        frame: String,
        node: i64,
        multiple: bool,
        number: u64,
    ) -> Result<(), CdpError> {
        let engine = self.engine(&frame).await?;
        let node = json!({ "backendNodeId": node, "executionContextId": engine.context });
        let resolved = self.call("DOM.resolveNode", node).await?;
        let Some(input) = resolved["object"]["objectId"].as_str() else {
            return Ok(());
        };
        let accept = self.ask_about(&engine, ACCEPTS, input, &[]).await?;
        let Some(accept) = accept.as_str() else {
            self.release_input(input);
            return Ok(());
        };
        let chooser = Chooser {
            id: self.uuids.v4(),
            multiple,
            accept: super::text::cut(accept, ACCEPT_LIMIT).to_owned(),
            frame,
            engine,
            input: input.to_owned(),
            offered_to: None,
            number,
        };
        let previous = {
            let mut state = self.chooser_state();
            // A later one may have been looked at first.
            if state.1.as_ref().is_some_and(|open| open.number > number) {
                drop(state);
                self.release_input(&chooser.input);
                return Ok(());
            }
            state.1.replace(chooser)
        };
        if let Some(previous) = previous {
            self.say_closed(&previous);
        }
        self.push_chooser();
        Ok(())
    }

    /// Offers the open picker to whoever holds the tab.
    pub(crate) fn push_chooser(&self) {
        let Some(holder) = self.control.viewer() else {
            return;
        };
        let viewers = self.viewers();
        let Some(viewer) = viewers.iter().find(|viewer| viewer.id == holder) else {
            return;
        };
        let (message, before) = {
            let mut state = self.chooser_state();
            let Some(open) = state.1.as_mut() else {
                return;
            };
            let mut before = None;
            if open.offered_to.as_ref() != Some(&holder) {
                let old = std::mem::replace(&mut open.id, self.uuids.v4());
                before = open.offered_to.replace(holder.clone()).map(|_| old);
            }
            (open.message(), before)
        };
        if let Some(id) = before {
            self.broadcast(&json!({ "type": "fileChooserClosed", "id": id }));
        }
        viewer.push(Output::Message(message));
    }

    /// Closes the open picker; with `frame`, only one of that frame.
    pub(crate) fn close_chooser(&self, frame: Option<&str>) {
        let open = {
            let mut state = self.chooser_state();
            let here = state
                .1
                .as_ref()
                .is_some_and(|open| frame.is_none_or(|frame| open.frame == frame));
            if here { state.1.take() } else { None }
        };
        if let Some(open) = open {
            self.say_closed(&open);
        }
    }

    /// Closes the picker that was answered, unless the page has opened another.
    pub(crate) fn close_answered(&self, number: u64) {
        let open = {
            let mut state = self.chooser_state();
            let same = state.1.as_ref().is_some_and(|open| open.number == number);
            if same { state.1.take() } else { None }
        };
        if let Some(open) = open {
            self.say_closed(&open);
        }
    }

    /// The person's answer, to the offer `id`: no files is a cancel. False when
    /// that offer is no longer theirs to answer, or the page would not take
    /// them.
    pub(crate) async fn answer_chooser(&self, id: &str, mut files: Vec<Sent>) -> bool {
        let holder = self.control.viewer();
        let Some(open) = self
            .chooser()
            .filter(|open| open.id == id && open.offered_to.is_some() && open.offered_to == holder)
        else {
            return false;
        };
        if !open.multiple {
            files.truncate(1);
        }
        if !files.is_empty() {
            if files.iter().map(|file| file.bytes.len()).sum::<usize>() >= MOST_SENT {
                return false;
            }
            let payloads: Vec<Value> = files
                .into_iter()
                .map(|file| {
                    json!({
                        "name": file.name,
                        "mimeType": file.mime_type,
                        "buffer": STANDARD.encode(file.bytes),
                    })
                })
                .collect();
            let payloads = [payloads.into()];
            let set = self.ask_about(&open.engine, SET_FILES, &open.input, &payloads);
            // The engine answers with words only to refuse.
            let set = timeout(&*self.clock, SET_TIMEOUT, set).await;
            if !set.is_some_and(|set| set.is_ok_and(|refusal| refusal.is_null())) {
                return false;
            }
        }
        self.close_answered(open.number);
        true
    }
}
