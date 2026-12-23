//! What the app asks and talia cannot tell or do: upstream's answers for a
//! server that was started by hand and reads no password manager, with the reason
//! in upstream's own error fields.

use serde_json::json;
use talia_app::{Answer, Placeholder, Registry, RpcError};

/// `server.commitDesktopUpdate`, for the desktop app that upstream's server can
/// run under. talia has none. `talia-service` has the others of its kind.
pub(crate) fn register(app: &mut Registry) {
    let refused = json!({
        "_tag": "ServerSelfUpdateError",
        "reason": "This server cannot commit a desktop app update.",
    });
    let answer = Answer::new(move |_| Err(RpcError::Fail(refused.clone())));
    app.placeholder(
        "server.commitDesktopUpdate",
        Placeholder::AnswerWith(answer),
    );
}
