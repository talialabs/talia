//! The images that are made after the call that asked for them: its row stays
//! open until the report (`imageReport` of `v2/adapter.ts`).

use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;
use talia_prims::{js, timeout};

use talia_model::ProviderTurnId;

use super::place::{Place, Running, Shown};
use super::{INVENTORY, Shared, State, encoded};
use crate::session::Out;
use crate::tool_items::File;

/// `PROVIDER_SEND_TURN_MAX_IMAGE_BYTES`
const LARGEST: u64 = 10 * 1024 * 1024;

/// An image that was asked for in a turn.
pub(super) struct Image {
    /// The call that asked, taken out of its turn.
    place: Arc<Place>,
    call: String,
    tool: Running,
    /// Where it is written, without the extension.
    path: String,
    pub model: String,
    /// As its report puts it, `running` before.
    status: &'static str,
    previewed: bool,
}

impl Image {
    pub fn runs(&self) -> bool {
        self.status == "running"
    }

    /// Whether the call `id` of `turn` asked for it.
    pub fn is_of(&self, turn: &ProviderTurnId, id: &str) -> bool {
        self.place.id == *turn && self.call == id
    }

    /// The row of a call that has only answered that the image is being made.
    pub fn show_launch(&self, out: &mut Out, content: &Value) {
        let text = content
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        self.show(out, "running", &text, &[]);
    }

    fn show(&self, out: &mut Out, status: &str, text: &str, files: &[File<'_>]) {
        let shown = Shown {
            output: Some(text),
            metadata: &Value::Null,
            files,
            task: None,
        };
        self.place.tool(out, &self.call, &self.tool, status, &shown);
    }

    /// Nothing more is heard of it.
    pub fn lose(&mut self, out: &mut Out, why: &str) {
        self.status = "error";
        self.show(out, "failed", why, &[]);
    }
}

/// `imagePreviewMime`
fn mime(path: &str) -> Option<&'static str> {
    let extension = Path::new(path).extension()?.to_str()?;
    match js::to_lower_case(extension).as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

impl State {
    /// The call of `session`'s turn that `data` names answered. True when that
    /// is only the launch of an image: its row goes on.
    pub(super) fn image_launched(&mut self, out: &mut Out, session: &str, data: &Value) -> bool {
        let (Some(call), metadata) = (data["id"].as_str(), &data["metadata"]) else {
            return false;
        };
        let (Some(id), Some(path), Some(model)) = (
            metadata["jobID"].as_str(),
            metadata["path"].as_str(),
            metadata["model"].as_str(),
        ) else {
            return false;
        };
        let Some(thread) = self.threads.get_mut(session) else {
            return false;
        };
        let Some(turn) = thread.turn.as_mut() else {
            return false;
        };
        let named = |it: &Running| it.name == "experimental_image_generate";
        if !turn.called(call).is_some_and(named) {
            return false;
        }
        if thread.images.get(id).is_some_and(|it| !it.runs()) {
            return true;
        }
        let Some(tool) = turn.release(call) else {
            return false;
        };
        let place = Arc::clone(&turn.place);
        thread.images.entry(id.to_owned()).or_insert_with(|| Image {
            place,
            call: call.to_owned(),
            tool,
            path: path.to_owned(),
            model: model.to_owned(),
            status: "running",
            previewed: false,
        });
        self.sync_roster(out, session);
        let image = self.threads.get(session).and_then(|it| it.images.get(id));
        if let Some(image) = image {
            image.show_launch(out, &data["content"]);
        }
        true
    }
}

impl Shared {
    /// The report of an image settles the row of its call.
    pub(super) async fn image_reported(&self, session: &str, payload: &Value) {
        let metadata = &payload["metadata"];
        let text = payload["text"].as_str().unwrap_or_default();
        let (outcome, shown) = match metadata["state"].as_str() {
            Some("completed") => ("completed", "completed"),
            Some("error") => ("error", "failed"),
            Some("cancelled") => ("cancelled", "interrupted"),
            _ => return,
        };
        let Some(id) = metadata["jobID"].as_str() else {
            return;
        };
        let (saved, directory) = {
            let state = self.lock();
            let Some(thread) = state.threads.get(session) else {
                return;
            };
            let Some(image) = thread.images.get(id) else {
                return;
            };
            // The jobs are listed without the extension; the report names the
            // file.
            regex!(SAVED, r"Saved image: (.+) \([^\n]+\)\.");
            let saved = SAVED.captures(text).map(|found| found[1].to_owned());
            let saved = saved.filter(|it| it.starts_with(&format!("{}.", image.path)));
            // One that is over may still get its picture.
            let late = image.status == "completed"
                && outcome == "completed"
                && !image.previewed
                && saved.is_some();
            if !image.runs() && !late {
                return;
            }
            (saved, thread.directory.clone())
        };
        let preview = match saved.filter(|_| outcome == "completed") {
            Some(path) => {
                let read = self.preview(&path, &directory);
                let read = timeout(&*self.instance.host.env.clock, INVENTORY, read).await;
                read.flatten()
            }
            None => None,
        };
        self.update(|state, out| {
            let thread = state.threads.get_mut(session);
            let Some(image) = thread.and_then(|it| it.images.get_mut(id)) else {
                return;
            };
            image.status = outcome;
            image.previewed |= preview.is_some();
            let files: Vec<File<'_>> = { preview.iter() }
                .map(|(url, mime)| File { url, mime })
                .collect();
            image.show(out, shown, text, &files);
            state.sync_roster(out, session);
        });
    }

    /// The picture as a data address, and its kind. A server that somebody
    /// else runs has it on its own disk.
    async fn preview(&self, path: &str, directory: &str) -> Option<(String, &'static str)> {
        let mime = mime(path)?;
        let bytes = if self.external {
            // OpenCode reads only below the folder it is asked about.
            let path = Path::new(path);
            let (folder, file) = match path.strip_prefix(directory) {
                Ok(inside) => (directory, inside.to_str()?),
                Err(_) => (path.parent()?.to_str()?, path.file_name()?.to_str()?),
            };
            let read = format!("/api/fs/read/{}", encoded(file));
            let (status, _, bytes) = self.api().answer(&read, Some(folder)).await.ok()?;
            (200..300).contains(&status).then(|| bytes.to_vec())?
        } else {
            let size = tokio::fs::metadata(path).await.ok()?.len();
            if size > LARGEST {
                return None;
            }
            tokio::fs::read(path).await.ok()?
        };
        if u64::try_from(bytes.len()).ok()? > LARGEST {
            return None;
        }
        Some((
            format!("data:{mime};base64,{}", STANDARD.encode(bytes)),
            mime,
        ))
    }
}
