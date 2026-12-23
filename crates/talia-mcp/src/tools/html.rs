//! `html_render` and `html_preview` (`toolkits/html`).
//!
//! A shown page is a file in the attachments folder. The web app finds it by
//! the reference in the tool's result, which the provider's adapter keeps in
//! the timeline item. A headless browser (`PageRenderer`, which talia-preview
//! brings) takes the picture of `html_preview` and measures the heights a shown
//! page has at the widths of clients. A server without one publishes a page
//! without heights and answers `html_preview` as upstream does on a machine
//! that can have none.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_kernel::{PagePicture, PageToDraw};

use super::access::{Services, unavailable};
use super::output;
use crate::methods::image_failure;
use crate::page::{self, Internal, PageError, theme};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

const MIN_HEIGHT: f64 = 80.0;
const MAX_HEIGHT: f64 = 2000.0;
const MAX_TITLE: usize = 200;
const SEGMENT_MAX: usize = 80;
const MIN_PREVIEW_WIDTH: f64 = 240.0;
const MAX_PREVIEW_WIDTH: f64 = 1600.0;
const SHOWN: &str = "Shown to the reader above your reply. Don't mention or describe the page; reply with only what it doesn't already say.";

enum Source {
    Html(String),
    Path(String),
}

impl Source {
    /// Blocks.
    fn read(self, internal: &Internal) -> Result<String, PageError> {
        match self {
            Self::Html(html) => Ok(html),
            Self::Path(path) => page::read_file(&path, internal),
        }
    }
}

pub(super) struct Preview(pub Arc<Services>);
pub(super) struct Render(pub Arc<Services>);

/// The page a call names, and whether files may be read for it. The server
/// reads them for the caller, so only a thread that reads files without asking
/// may pass a path or name a local image.
async fn page_source(services: &Services, call: &ToolCall) -> Result<(Source, bool), ToolError> {
    let calling = services.load_caller(&call.caller).await?;
    let local = calling.own("runtimeMode") == Some("full-access");
    let argument = |name: &str| {
        let value = call.arguments.get(name).and_then(Value::as_str);
        value.map(str::to_owned)
    };
    match (argument("html"), argument("path")) {
        (Some(html), None) => Ok((Source::Html(html), local)),
        (None, Some(path)) if local => Ok((Source::Path(path), local)),
        (None, Some(_)) => Err(ToolError::orchestrator(
            "capability_denied",
            "Pass html instead of path: only full-access threads may pass a path.",
        )),
        _ => Err(ToolError::orchestrator(
            "invalid_request",
            "Pass exactly one of html or path.",
        )),
    }
}

fn refused(error: PageError) -> ToolError {
    ToolError::orchestrator(error.code(), error.to_string())
}

/// Page work is file reads and long scans, so it leaves the async threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, PageError> + Send + 'static,
) -> Result<T, ToolError> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(unavailable)?.map_err(refused)
}

fn internal(services: &Services) -> Internal {
    Internal {
        state_dir: services.options.get().state_dir.clone(),
    }
}

/// `toSafeThreadAttachmentSegment`: the thread's part of a file name.
fn thread_segment(thread_id: &str) -> Option<String> {
    let mut all = String::new();
    for c in talia_prims::js::trim(thread_id).to_lowercase().chars() {
        let c = if c.is_ascii_alphanumeric() || c == '_' {
            c
        } else {
            '-'
        };
        if !(c == '-' && all.ends_with('-')) {
            all.push(c);
        }
    }
    let edge = |c| c == '-' || c == '_';
    let mut cut: String = all.trim_matches(edge).chars().take(SEGMENT_MAX).collect();
    cut.truncate(cut.trim_end_matches(edge).len());
    match cut.as_str() {
        "" => None,
        // The segment of uploads that have no thread yet.
        "pending" => Some("_pending".to_owned()),
        _ => Some(cut),
    }
}

/// A stored page that goes away again unless the call gets as far as naming it.
struct Stored(Option<PathBuf>);

impl Stored {
    /// Blocks.
    fn write(folder: &Path, id: &str, page: &str) -> Result<Self, PageError> {
        let stored = Self(Some(folder.join(format!("{id}.html"))));
        match &stored.0 {
            Some(path) if std::fs::write(path, page).is_ok() => Ok(stored),
            _ => Err(PageError::Store),
        }
    }

    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Stored {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            // Nothing is left to do if it is already gone.
            let _ = std::fs::remove_file(path);
        }
    }
}

fn shown_title(title: &str) -> String {
    let units: Vec<u16> = talia_prims::js::trim(title)
        .encode_utf16()
        .take(MAX_TITLE)
        .collect();
    let title = String::from_utf16_lossy(&units);
    if title.is_empty() {
        "HTML".to_owned()
    } else {
        title
    }
}

#[async_trait]
impl Tool for Render {
    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let services = &self.0;
        services.acting_caller(&call.caller).await?;
        let (source, local) = page_source(services, &call).await?;
        let title = call.arguments.get("title").and_then(Value::as_str);
        let title = shown_title(title.unwrap_or_default());
        let height = call.arguments.get("height").and_then(Value::as_f64);
        let height = height.unwrap_or(MIN_HEIGHT).clamp(MIN_HEIGHT, MAX_HEIGHT);

        let segment = thread_segment(call.caller.agent()?.thread_id.as_str());
        let segment = segment.ok_or_else(|| refused(PageError::Store))?;
        let id = format!("{segment}-{}-html", services.env.get().uuids.v4());
        let folder = services.options.get().state_dir.join("attachments");
        let internal = internal(services);
        let attachment = id.clone();
        let stored = blocking(move || {
            let source = source.read(&internal)?;
            let page = page::prepare(&source, local)?;
            Ok((Stored::write(&folder, &attachment, &page)?, page, source))
        });
        let (stored, page, source) = stored.await?;
        // A call that ends here takes the file along.
        let heights = match services.renderer.get() {
            Some(renderer) => {
                let fragment = theme::fragment(false, None);
                let page = PageToDraw {
                    html: page,
                    fragment,
                };
                renderer.heights(page, &theme::measure_widths()).await
            }
            None => None,
        };
        stored.keep();

        let mut reference = json!({ "attachmentId": id, "title": title, "height": height as u32 });
        if let Some(heights) = heights {
            reference["heights"] = json!(heights);
        }
        // For an agent that leaves the result out of what it reports: its
        // adapter asks for the page by what the call was given.
        if let Some(sessions) = services.sessions.get() {
            let thread = &call.caller.agent()?.thread_id;
            sessions.record_page(thread, &call.arguments, &source, reference.clone());
        }
        let result = json!({ "htmlRender": reference, "message": SHOWN });
        Ok(output("html_render", &result))
    }
}

/// `process.platform` and `process.arch`.
fn machine() -> (&'static str, &'static str) {
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    };
    (platform, arch)
}

/// The answer of a picture: what there is to know, and the picture itself.
fn pictured(width: u32, missing: &[String], picture: PagePicture) -> ToolOutput {
    let console: Vec<Value> = picture
        .console
        .iter()
        .map(|message| json!({ "level": message.level, "text": message.text }))
        .collect();
    let mut metadata = json!({
        "width": width,
        "contentHeight": picture.content_height,
        "capturedHeight": picture.captured_height,
        "consoleMessages": console,
    });
    if !missing.is_empty() {
        metadata["missingImages"] = json!(missing);
    }
    metadata["screenshot"] = json!({
        "mimeType": "image/png", "width": width, "height": picture.captured_height,
    });
    ToolOutput {
        content: vec![
            json!({ "type": "text", "text": talia_json::stringify(&metadata) }),
            json!({ "type": "image", "data": picture.png, "mimeType": "image/png" }),
        ],
        structured: Some(metadata),
    }
}

impl Preview {
    async fn preview(&self, call: &ToolCall) -> Result<ToolOutput, ToolError> {
        let services = &self.0;
        let (source, local) = page_source(services, call).await?;
        let internal = internal(services);
        let inlined = blocking(move || page::inline(&source.read(&internal)?, local)).await?;
        let Some(renderer) = services.renderer.get() else {
            let (platform, arch) = machine();
            return Err(ToolError::orchestrator(
                "orchestration_error",
                format!(
                    "T3's headless browser is not available on {platform}-{arch}: Chrome for Testing has no headless shell for it."
                ),
            ));
        };
        let width = call.arguments.get("width").and_then(Value::as_f64);
        let width = width.map_or(f64::from(theme::column_width()), f64::round);
        let width = width.clamp(MIN_PREVIEW_WIDTH, MAX_PREVIEW_WIDTH) as u32;
        // A linked environment has no thread whose viewers could be asked.
        let thread = call.caller.agent().ok();
        let themes = thread.zip(services.themes.get());
        let viewer = themes.and_then(|(agent, themes)| themes.theme(agent.thread_id.as_str()));
        let asked = call.arguments.get("appearance").and_then(Value::as_str);
        let seen = viewer
            .as_ref()
            .and_then(|viewer| viewer["appearance"].as_str());
        let light = asked.or(seen) == Some("light");
        let page = PageToDraw {
            html: inlined.html,
            fragment: theme::fragment(light, viewer.as_ref()),
        };
        let picture = renderer.picture(page, width, light).await;
        let picture = picture
            .map_err(|why| ToolError::orchestrator("orchestration_error", why.to_string()))?;
        Ok(pictured(width, &inlined.missing, picture))
    }
}

#[async_trait]
impl Tool for Preview {
    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        self.preview(&call).await.map_err(|error| match error {
            ToolError::Failure { tag, text } => {
                let failure: Value = serde_json::from_str(&text).unwrap_or_default();
                let message = failure["message"]
                    .as_str()
                    .unwrap_or("HTML preview failed.");
                ToolError::Result(image_failure("preview", &tag, message))
            }
            other => other,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_id_names_files_as_upstream_has_it() {
        for (thread, segment) in [
            ("thread:ABC_1", Some("thread-abc_1")),
            ("  --a..b--  ", Some("a-b")),
            ("pending", Some("_pending")),
            ("::", None),
        ] {
            assert_eq!(thread_segment(thread).as_deref(), segment, "{thread}");
        }
        assert_eq!(thread_segment(&"x".repeat(200)).unwrap().len(), SEGMENT_MAX);
    }

    #[test]
    fn a_page_is_gone_unless_it_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.html");
        drop(Stored::write(folder.path(), "a", "<p>").unwrap());
        assert!(!path.exists());
        Stored::write(folder.path(), "a", "<p>").unwrap().keep();
        assert!(path.exists());
    }
}
