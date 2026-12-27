//! What passes the scripted server, held against upstream's contracts (`talia-native-contract`):
//! the payload of every request, and every answer a test or a scene makes up. A fault fails the
//! test and names itself.
//!
//! Only with the feature `contract-check`, which the app's tests have and no build for a person.

use serde_json::Value;
use talia_native_client::Refusal;

/// The payload of a request the scripted server was sent.
pub(crate) fn request(name: &str, payload: &Value) {
    // A name the contracts do not have is the guard's to refuse, or an HTTP route of its own.
    #[cfg(feature = "contract-check")]
    if talia_native_contract::is_stream(name).is_some() {
        judge(talia_native_contract::check(name, payload));
    }
    #[cfg(not(feature = "contract-check"))]
    let _ = (name, payload);
}

/// An answer, one value of a stream, or a refusal. A made-up answer may leave fields out; a wrong
/// name, value, type or error tag fails.
pub(crate) fn answer(name: &str, answer: Result<&Value, &Refusal>) {
    #[cfg(feature = "contract-check")]
    {
        use talia_native_contract::{Missing, check_answer, check_item, check_refusal, is_stream};
        let Some(stream) = is_stream(name) else {
            return;
        };
        judge(match answer {
            Ok(value) if stream => check_item(name, value, Missing::Allowed),
            Ok(value) => check_answer(name, value, Missing::Allowed),
            // An HTTP route refuses as HTTP does.
            Err(_) if name.starts_with('/') => Ok(()),
            // The client writes the reason behind some errors' names (`rpc::answer`).
            Err(refusal) => {
                let sent = refusal.tag.split('/').next().unwrap_or_default();
                check_refusal(name, sent)
            }
        });
    }
    #[cfg(not(feature = "contract-check"))]
    let _ = (name, answer);
}

/// Faults that are being repaired: how the message begins or what it says, and where the value
/// is made. Every line goes with its repair.
#[cfg(feature = "contract-check")]
const KNOWN: [(&str, &str); 5] = [
    // tests/it/mcp_sign_in.rs: a link no server may send, to see that it is not offered.
    ("provider.mcpSignIn.start answer", "file:///etc/passwd"),
    // tests/it/trackers.rs: an answer that cannot be read, to see that it is not an empty list.
    ("issueTrackers.list answer", "`$.new` is a field"),
    // tests/it/actions.rs: an action a newer server wrote, which is saved back as it came.
    ("server.updateSettings payload", "command` is number 5"),
    // talia's own server says in it what an update waits for; upstream's client passes over it.
    (
        "server.updateServerWithProgress item",
        "`$.note` is a field",
    ),
    // This app's own client puts it there in the place of what the app may not use
    // (`linked::withhold`), after the answer has come.
    (
        "peerLinks.pairClient answer",
        "`$.offerWithheld` is a field",
    ),
];

#[cfg(feature = "contract-check")]
fn judge(checked: Result<(), String>) {
    let Err(fault) = checked else {
        return;
    };
    let known = |(method, what): &(&str, &str)| fault.starts_with(method) && fault.contains(what);
    assert!(
        KNOWN.iter().any(known),
        "against upstream's contracts: {fault}"
    );
}
