//! The parts of the details card: dev servers, automations, tasks, repositories, load, context: the requests, and what their answers mean.

use serde_json::Value;

pub mod forward;

/// The permission to open pages in the server's browser.
pub const PREVIEW: &str = "preview:operate";
/// The permission that stopping a server and reaching one of its ports take.
pub const TERMINAL: &str = "terminal:operate";

/// Whether what `/api/auth/session` answered grants `scope` (`sessionGrantsScope`).
#[must_use]
pub fn may(session: &Value, scope: &str) -> bool {
    let holds = |key: &str, wanted: &str| {
        let list = session[key].as_array();
        list.is_some_and(|list| list.iter().any(|one| one == wanted))
    };
    if session["authenticated"] != true {
        return false;
    }
    if session["permissions"].is_array() {
        return holds("permissions", scope);
    }
    if holds("scopes", scope) {
        return true;
    }
    if !session["auth"]["serverUpdateScope"].is_null() {
        return false;
    }
    // A server without `permissions` gave these two with a wider one.
    match scope {
        PREVIEW => holds("scopes", "orchestration:operate"),
        "terminal:read" => holds("scopes", TERMINAL),
        _ => false,
    }
}

/// Whether the server lets another machine reach its ports (`allowsPreviewTunnel`).
#[must_use]
pub fn may_forward(config: &Value) -> bool {
    config["settings"]["enablePreviewTunnel"] == true
        && config["managedPolicy"]["limits"]["previewTunnel"] != false
}

/// `url` with its host and port moved to the forward's end on this machine (`forwardedUrl`).
#[must_use]
pub fn forwarded_url(local: u16, url: &str) -> Option<String> {
    let mut address = url::Url::parse(url).ok()?;
    address.set_host(Some("localhost")).ok()?;
    address.set_port(Some(local)).ok()?;
    Some(address.into())
}

/// Whether the server can end a server that it found.
#[must_use]
pub fn can_stop(config: &Value) -> bool {
    config["environment"]["capabilities"]["localServerStop"] == true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_scope_is_held_as_the_web_app_counts_it() {
        let new = json!({"authenticated": true, "permissions": [TERMINAL], "scopes": []});
        assert!(may(&new, TERMINAL));
        assert!(!may(&new, PREVIEW));
        let old = json!({"authenticated": true, "scopes": ["orchestration:operate"]});
        assert!(may(&old, PREVIEW));
        assert!(!may(&old, TERMINAL));
        let split = json!({"authenticated": true, "scopes": ["orchestration:operate"],
            "auth": {"serverUpdateScope": "environment:maintain"}});
        assert!(!may(&split, PREVIEW));
        assert!(!may(
            &json!({"authenticated": false, "scopes": [PREVIEW]}),
            PREVIEW
        ));
    }

    #[test]
    fn an_address_moves_to_the_forward() {
        assert_eq!(
            forwarded_url(4000, "http://127.0.0.1:3000/app?x=1").as_deref(),
            Some("http://localhost:4000/app?x=1")
        );
        assert_eq!(forwarded_url(4000, "no address"), None);
    }

    #[test]
    fn forwarding_takes_the_setting_and_no_policy_against_it() {
        let on = json!({"settings": {"enablePreviewTunnel": true}});
        assert!(may_forward(&on));
        assert!(!may_forward(
            &json!({"settings": {"enablePreviewTunnel": false}})
        ));
        let limited = json!({"settings": {"enablePreviewTunnel": true},
            "managedPolicy": {"limits": {"previewTunnel": false}}});
        assert!(!may_forward(&limited));
    }
}
