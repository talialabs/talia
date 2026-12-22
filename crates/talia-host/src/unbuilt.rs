//! What the app asks and talia cannot tell or do: upstream's answers for a
//! server that was started by hand and reads no password manager, with the reason
//! in upstream's own error fields.

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Answer, Placeholder, Registry, RpcError, RpcRequest, RpcSink, Streaming};

/// The reason upstream's error carries when this server may not update itself.
const CANNOT_UPDATE: &str = "talia cannot update itself. Update it on the server machine.";

/// A stream that only says why not.
struct Refused(Value);

#[async_trait]
impl Streaming for Refused {
    async fn run(&self, _: RpcRequest, _: &mut dyn RpcSink) -> Result<(), RpcError> {
        Err(RpcError::Fail(self.0.clone()))
    }
}

/// `server.updateServer` and its siblings. Upstream replaces itself only under
/// the desktop app or its own service; talia runs under neither and never
/// replaces a binary.
fn updates(app: &mut Registry) {
    let refusal = |reason: &str| json!({"_tag": "ServerSelfUpdateError", "reason": reason});
    for (method, reason) in [
        ("server.updateServer", CANNOT_UPDATE),
        (
            "server.commitDesktopUpdate",
            "This server cannot commit a desktop app update.",
        ),
    ] {
        let refused = refusal(reason);
        let answer = Answer::new(move |_| Err(RpcError::Fail(refused.clone())));
        app.placeholder(method, Placeholder::AnswerWith(answer));
    }
    app.stream(
        "server.updateServerWithProgress",
        Refused(refusal(CANNOT_UPDATE)),
    );
}

pub(crate) fn register(app: &mut Registry) {
    updates(app);
}
