//! `talia app [folder]`: the socket on which the command asks the running app to open a folder,
//! as upstream's desktop app listens for `t3 app` (`DesktopAppActivation.ts`,
//! `desktopAppControl.ts`, `DesktopAppActivationBroker.ts`).
//!
//! One line of JSON each way, then the connection closes. Asking changes something (a folder
//! becomes a project), so the socket gives access, and only this user has it: it lies in a folder
//! in the temporary directory that is this user's own, mode 0700 and no link, or nothing listens.
//! Another user can take the folder's name first, which only keeps `talia app` from working. What
//! is left behind at the address is replaced, a link there as itself and never what it leads to.
//! A web page cannot speak to a socket of this kind.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use serde_json::{Value, json};
use talia_prims::js;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::prepare;
#[cfg(unix)]
pub use unix::{Address, Control, Socket, address, here, listen};

/// What the folder and the command are called.
pub const NAME: &str = "talia";

/// Why a request came to nothing (`DesktopAppActivationErrorCode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    InvalidRequest,
    RendererUnavailable,
    EnvironmentUnavailable,
    PlatformMismatch,
    ProjectCreateFailed,
    ThreadOpenFailed,
    RequestTimeout,
    InternalError,
}

impl Code {
    const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid-request",
            Self::RendererUnavailable => "renderer-unavailable",
            Self::EnvironmentUnavailable => "environment-unavailable",
            Self::PlatformMismatch => "platform-mismatch",
            Self::ProjectCreateFailed => "project-create-failed",
            Self::ThreadOpenFailed => "thread-open-failed",
            Self::RequestTimeout => "request-timeout",
            Self::InternalError => "internal-error",
        }
    }
}

fn refusal(request_id: &str, code: Code, message: &str) -> String {
    let reply = json!({
        "version": 1,
        "requestId": request_id,
        "ok": false,
        "code": code.as_str(),
        "message": message,
    });
    talia_json::stringify(&reply) + "\n"
}

fn success(request_id: &str, project: &str, thread: &str) -> String {
    let reply = json!({
        "version": 1,
        "requestId": request_id,
        "ok": true,
        "projectId": project,
        "threadId": thread,
    });
    talia_json::stringify(&reply) + "\n"
}

/// One `open-workspace` request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub request_id: String,
    pub workspace_root: String,
    /// The system of the folder's path, as a server names its own: `darwin`, `linux`, `windows`.
    pub platform: &'static str,
}

/// The request of a line, or what to answer instead.
fn request_of(line: &[u8]) -> Result<Request, String> {
    let invalid = |id: &str, message: &str| refusal(id, Code::InvalidRequest, message);
    let Ok(value) = serde_json::from_str::<Value>(&String::from_utf8_lossy(line)) else {
        return Err(invalid(
            "invalid-request",
            "The desktop app request is not valid JSON.",
        ));
    };
    let filled = |key: &str| {
        value[key]
            .as_str()
            .filter(|text| !js::trim(text).is_empty())
    };
    let platform = match value["platform"].as_str() {
        Some("darwin") => Some("darwin"),
        Some("linux") => Some("linux"),
        Some("win32") => Some("windows"),
        _ => None,
    };
    if value["version"].as_f64() == Some(1.0)
        && value["type"] == "open-workspace"
        && let (Some(request_id), Some(root), Some(platform)) =
            (filled("requestId"), filled("workspaceRoot"), platform)
    {
        return Ok(Request {
            request_id: request_id.to_owned(),
            // As the server reads the path of a project.
            workspace_root: js::trim(root).to_owned(),
            platform,
        });
    }
    let id = filled("requestId").unwrap_or("invalid-request");
    Err(invalid(id, "The desktop app request is invalid."))
}

/// The answer to one request, owed to its caller. Dropped without one, the caller is told that the
/// app is going.
pub struct Answer {
    request_id: String,
    reply: Sender<String>,
    gone: Arc<AtomicBool>,
}

impl Answer {
    /// Whether the caller was answered or went away: nothing more is to be done for it.
    #[must_use]
    pub fn gone(&self) -> bool {
        self.gone.load(Ordering::SeqCst)
    }

    pub fn done(self, project: &str, thread: &str) {
        let line = success(&self.request_id, project, thread);
        // A caller that went away is nobody's concern.
        drop(self.reply.send(line));
    }

    pub fn refuse(self, code: Code, message: &str) {
        let line = refusal(&self.request_id, code, message);
        drop(self.reply.send(line));
    }
}
