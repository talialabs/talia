//! Recordings of a tab for an agent (`startRecording` and `stopRecording` of
//! `ServerBrowser.ts`): the tab's screencast is painted into a page of its
//! own, in a context of its own, whose `MediaRecorder` encodes it. A tab that
//! the app draws is recorded by the app, which writes the file itself.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_prims::timeout;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::snapshot::iso;
use super::tab::Tab;
use crate::cdp::{BROWSER, Connection, Event};
use crate::tools::broker::HostError;

/// Upstream's `recordingEncoder.raw.js`.
const ENCODER: &str = include_str!("../../data/recording_encoder.js");
const QUALITY: u32 = 90;
/// The longest recording an agent can send (`PROVIDER_SEND_TURN_MAX_FILE_BYTES`).
const MAX_BYTES: u64 = 50 * 1024 * 1024;
/// How long the video's cursor takes to get somewhere.
pub(crate) const GLIDE: Duration = Duration::from_millis(300);
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(3);
/// How long the last picture of a recording may take.
const LAST_FRAME: Duration = Duration::from_secs(1);
const SETTLE: Duration = Duration::from_secs(5);
/// Waits for the page's transitions to end, so that the last picture shows
/// where they lead.
const PAINTED: &str = "(async () => {
  const paint = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  await paint();
  await Promise.allSettled(document.getAnimations()
    .filter(animation => animation.playState === \"running\" && animation.effect?.getComputedTiming().iterations !== Infinity)
    .map(animation => animation.finished));
  await paint();
})()";

/// A recording under way.
pub(crate) enum Recording {
    Encoded(Encoded),
    /// By the app, which draws the tab.
    Apps {
        started_at: i64,
    },
}

impl Recording {
    fn started_at(&self) -> i64 {
        match self {
            Self::Encoded(encoded) => encoded.started_at,
            Self::Apps { started_at } => *started_at,
        }
    }

    /// The session of the page that paints the video.
    pub fn encoder(&self) -> Option<&str> {
        match self {
            Self::Encoded(encoded) => Some(&encoded.encoder),
            Self::Apps { .. } => None,
        }
    }
}

pub(crate) struct Encoded {
    /// The context of the page that encodes.
    context: String,
    /// The session of that page.
    encoder: String,
    /// The session of the tab that gets its pictures.
    screencast: String,
    started_at: i64,
    stop: CancellationToken,
    delivering: JoinHandle<()>,
}

fn failed(message: impl ToString) -> HostError {
    HostError::execution(message)
}

fn tagged(tag: &str, message: &str) -> HostError {
    HostError {
        tag: tag.to_owned(),
        message: message.to_owned(),
        detail: None,
    }
}

fn too_large() -> HostError {
    tagged(
        "PreviewAutomationRecordingTooLargeError",
        "The recording is larger than the attachment limit.",
    )
}

/// What an expression of a page is worth, once it has settled.
async fn evaluate(
    connection: &Connection,
    session: &str,
    expression: String,
) -> Result<Value, HostError> {
    let mut answer = connection
        .send(
            session,
            "Runtime.evaluate",
            json!({ "expression": expression, "awaitPromise": true, "returnByValue": true }),
        )
        .await
        .map_err(failed)?;
    if !answer["exceptionDetails"].is_null() {
        let thrown = &answer["exceptionDetails"]["exception"]["description"];
        return Err(failed(thrown.as_str().unwrap_or("The recorder failed.")));
    }
    Ok(answer["result"]["value"].take())
}

/// Hands the encoder one picture; false once it takes no more.
async fn deliver(connection: &Connection, encoder: &str, data: &str, width: u32) -> bool {
    // Base64 needs no quoting.
    let expression = format!("__t3Recorder.frame(\"{data}\", {width})");
    evaluate(connection, encoder, expression)
        .await
        .is_ok_and(|taken| taken == true)
}

/// Acknowledges every picture as it comes, so that the browser sends on, and
/// keeps the newest.
async fn receive(
    connection: Connection,
    session: String,
    mut events: mpsc::UnboundedReceiver<Event>,
    newest: watch::Sender<String>,
) {
    while let Some(event) = events.recv().await {
        if event.method != "Page.screencastFrame" {
            continue;
        }
        // The answer says nothing.
        drop(connection.send(
            &session,
            "Page.screencastFrameAck",
            json!({ "sessionId": event.params["sessionId"] }),
        ));
        if let Some(data) = event.params["data"].as_str() {
            newest.send_replace(data.to_owned());
        }
    }
}

impl Tab {
    /// A picture of the page as it is, as the encoder takes it.
    async fn frame_jpeg(&self, limit: Duration) -> Option<String> {
        let params = json!({ "format": "jpeg", "quality": QUALITY });
        let _turn = self.capture.lock().await;
        let capture = self.call("Page.captureScreenshot", params);
        let mut answer = timeout(&*self.clock, limit, capture).await?.ok()?;
        match answer["data"].take() {
            Value::String(data) => Some(data),
            _ => None,
        }
    }

    async fn attach_to(&self, target: &str) -> Result<String, HostError> {
        let params = json!({ "targetId": target, "flatten": true });
        let answer = self
            .browser
            .connection
            .send(BROWSER, "Target.attachToTarget", params)
            .await
            .map_err(failed)?;
        Ok(answer["sessionId"].as_str().unwrap_or_default().to_owned())
    }

    /// The encoder's page, and the pictures on their way to it.
    async fn set_up_recording(
        self: &Arc<Self>,
        context: &str,
        frame_rate: u32,
    ) -> Result<Encoded, HostError> {
        let connection = &self.browser.connection;
        let made = connection
            .send(
                BROWSER,
                "Target.createTarget",
                json!({ "url": "about:blank", "newWindow": true, "browserContextId": context }),
            )
            .await
            .map_err(failed)?;
        let encoder = self
            .attach_to(made["targetId"].as_str().unwrap_or_default())
            .await?;
        let options = json!({
            "frameRate": frame_rate,
            "glideMs": u64::try_from(GLIDE.as_millis()).unwrap_or_default(),
            "maxBytes": MAX_BYTES,
        });
        let script = ENCODER.replace("__options__", &options.to_string());
        evaluate(connection, &encoder, script).await?;
        // An idle page paints nothing, and a stop at once needs a picture.
        if let Some(first) = self.frame_jpeg(CAPTURE_TIMEOUT).await {
            deliver(connection, &encoder, &first, self.layout_size().0).await;
        }
        let screencast = self.attach_to(&self.target).await?;
        let events = connection.events(&screencast);
        let (newest, mut pictures) = watch::channel(String::new());
        tokio::spawn(receive(
            connection.clone(),
            screencast.clone(),
            events,
            newest,
        ));
        connection
            .send(&screencast, "Page.enable", json!({}))
            .await
            .map_err(failed)?;
        connection
            .send(
                &screencast,
                "Page.startScreencast",
                json!({ "format": "jpeg", "quality": QUALITY, "everyNthFrame": 1 }),
            )
            .await
            .map_err(failed)?;
        let stop = CancellationToken::new();
        let delivering = {
            let (page, encoder, stop) = (Arc::clone(self), encoder.clone(), stop.clone());
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        biased;
                        changed = pictures.changed() => {
                            if changed.is_err() {
                                return;
                            }
                        }
                        () = stop.cancelled() => return,
                    }
                    let data = pictures.borrow_and_update().clone();
                    let width = page.layout_size().0;
                    if !deliver(&page.browser.connection, &encoder, &data, width).await {
                        return;
                    }
                }
            })
        };
        Ok(Encoded {
            context: context.to_owned(),
            encoder,
            screencast,
            started_at: self.clock.now_millis(),
            stop,
            delivering,
        })
    }

    /// Takes away what a recording is made of.
    pub(crate) async fn discard(&self, recording: Recording) {
        // The app's ends with its page, or was ended.
        let Recording::Encoded(recording) = recording else {
            return;
        };
        recording.stop.cancel();
        recording.delivering.abort();
        let connection = &self.browser.connection;
        connection.forget(&recording.screencast);
        let detaching = connection.send(
            BROWSER,
            "Target.detachFromTarget",
            json!({ "sessionId": recording.screencast }),
        );
        let disposing = connection.send(
            BROWSER,
            "Target.disposeBrowserContext",
            json!({ "browserContextId": recording.context }),
        );
        let _ = timeout(&*self.clock, SETTLE, async {
            let _ = detaching.await;
            let _ = disposing.await;
        })
        .await;
    }

    /// Starts recording, or says when the recording under way started.
    pub(crate) async fn start_recording(
        self: &Arc<Self>,
        frame_rate: u32,
    ) -> Result<Value, HostError> {
        let running = self.recording().as_ref().map(Recording::started_at);
        let started_at = match running {
            Some(started_at) => started_at,
            None if self.drawn().is_some() => {
                let how = json!({ "frameRate": frame_rate, "maxBytes": MAX_BYTES });
                let starting = self.call("Talia.startRecording", how);
                match timeout(&*self.clock, SETTLE, starting).await {
                    Some(started) => started.map_err(failed)?,
                    None => {
                        // It may be about to, and nobody would end it.
                        let connection = &self.browser.connection;
                        drop(connection.send(&self.session, "Talia.dropRecording", json!({})));
                        return Err(failed("The app did not start the recording."));
                    }
                };
                let started_at = self.clock.now_millis();
                *self.recording() = Some(Recording::Apps { started_at });
                started_at
            }
            None => {
                let made = self
                    .browser
                    .connection
                    .send(BROWSER, "Target.createBrowserContext", json!({}))
                    .await
                    .map_err(failed)?;
                let context = made["browserContextId"].as_str().unwrap_or_default();
                let recording = match self.set_up_recording(context, frame_rate).await {
                    Ok(recording) => recording,
                    Err(error) => {
                        let disposing = self.browser.connection.send(
                            BROWSER,
                            "Target.disposeBrowserContext",
                            json!({ "browserContextId": context }),
                        );
                        let _ = disposing.await;
                        return Err(error);
                    }
                };
                let started_at = recording.started_at;
                *self.recording() = Some(Recording::Encoded(recording));
                if self.gone.is_cancelled() {
                    let recording = self.recording().take();
                    if let Some(recording) = recording {
                        self.discard(recording).await;
                    }
                    return Err(failed("The tab closed while the recording started."));
                }
                started_at
            }
        };
        Ok(json!({ "tabId": self.tab_id, "recording": true, "startedAt": iso(started_at) }))
    }

    /// Waits until the page is painted as it is now. False when it is not.
    async fn is_painted(&self) -> bool {
        if self.dialog().is_some() {
            return false;
        }
        let painted = self.call(
            "Runtime.evaluate",
            json!({ "expression": PAINTED, "awaitPromise": true }),
        );
        timeout(&*self.clock, LAST_FRAME, painted).await.is_some()
    }

    /// The bytes and the kind of the video in the encoder's page.
    async fn encoded(&self, recording: &Encoded) -> Result<(Vec<u8>, String), HostError> {
        let connection = &self.browser.connection;
        let encoder = &recording.encoder;
        let stopping = connection.send(&recording.screencast, "Page.stopScreencast", json!({}));
        if timeout(&*self.clock, SETTLE, stopping).await.is_none() {
            return Err(failed(
                "The recording's screencast stop timed out; the recording was discarded.",
            ));
        }
        recording.stop.cancel();
        // The screencast can miss the last paint of a page that went idle.
        if self.is_painted().await
            && let Some(last) = self.frame_jpeg(LAST_FRAME).await
        {
            deliver(connection, encoder, &last, self.layout_size().0).await;
        }
        let made = evaluate(connection, encoder, "__t3Recorder.stop()".to_owned()).await?;
        let bytes = made["bytes"].as_u64().unwrap_or_default();
        // Checked before the transfer, so that a video over the limit never
        // gets here.
        if bytes > MAX_BYTES {
            return Err(too_large());
        }
        let kind = made["mimeType"].as_str().unwrap_or_default();
        if kind.is_empty() || bytes == 0 {
            return Err(failed("The recording captured no frames."));
        }
        let mut data = Vec::new();
        for index in 0..made["count"].as_u64().unwrap_or_default() {
            let chunk = format!("__t3Recorder.chunk({index})");
            let chunk = evaluate(connection, encoder, chunk).await?;
            let chunk = STANDARD
                .decode(chunk.as_str().unwrap_or_default())
                .map_err(failed)?;
            data.extend(chunk);
        }
        if data.len() as u64 != bytes {
            return Err(failed("The recording transfer is incomplete."));
        }
        Ok((data, kind.to_owned()))
    }

    /// Puts the video in `directory` as a pending attachment.
    async fn save_recording(
        &self,
        recording: &Recording,
        directory: &Path,
    ) -> Result<Value, HostError> {
        let (data, kind) = match recording {
            Recording::Encoded(encoded) => {
                let (data, kind) = self.encoded(encoded).await?;
                (Some(data), kind)
            }
            Recording::Apps { .. } => {
                self.is_painted().await;
                (None, "video/mp4".to_owned())
            }
        };
        let extension = if kind.starts_with("video/mp4") {
            "mp4"
        } else {
            "webm"
        };
        let id = format!("pending-{}-{extension}", self.uuids.v4());
        let path = directory.join(format!("{id}.{extension}"));
        let staged = directory.join(format!("{id}.{extension}.partial"));
        let written = async {
            tokio::fs::create_dir_all(directory).await.map_err(failed)?;
            match &data {
                Some(data) => tokio::fs::write(&staged, data).await.map_err(failed)?,
                None => {
                    let to = json!({ "path": staged });
                    self.call("Talia.stopRecording", to).await.map_err(failed)?;
                }
            }
            let bytes = tokio::fs::metadata(&staged).await.map_err(failed)?.len();
            if bytes > MAX_BYTES {
                return Err(too_large());
            }
            tokio::fs::rename(&staged, &path).await.map_err(failed)?;
            Ok(bytes)
        };
        let bytes = match written.await {
            Ok(bytes) => bytes,
            Err(error) => {
                let _ = tokio::fs::remove_file(&staged).await;
                return Err(error);
            }
        };
        Ok(json!({
            "id": id,
            "tabId": self.tab_id,
            "path": path.to_string_lossy(),
            "mimeType": kind.split(';').next().unwrap_or_default(),
            "sizeBytes": bytes,
            "createdAt": iso(self.clock.now_millis()),
            "uploadedAttachmentId": id,
        }))
    }

    /// Ends the recording and saves its video in `directory`.
    pub(crate) async fn stop_recording(&self, directory: &Path) -> Result<Value, HostError> {
        let recording = self.recording().take();
        let Some(recording) = recording else {
            return Err(tagged(
                "PreviewAutomationRecordingNotActiveError",
                "No recording is active for this tab.",
            ));
        };
        let saved = self.save_recording(&recording, directory).await;
        self.discard(recording).await;
        saved
    }
}
