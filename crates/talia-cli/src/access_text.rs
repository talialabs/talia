//! What `talia auth …` prints (upstream's `cliAuthFormat.ts`).

use serde::Serialize;
use talia_auth::{ClientMetadata, DeviceType, ListedSession, NewPairingLink, NewSession};
use talia_auth::PairingLink;
use talia_contracts::{AuthEnvironmentScope as Scope, ServerAuthSessionMethod as Method};
use talia_prims::DateTimeUtc;

/// A scope or a method as the wire spells it.
fn word<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(word)) => word,
        _ => String::new(),
    }
}

fn words(scopes: &[Scope]) -> String {
    scopes.iter().map(word).collect::<Vec<_>>().join(" ")
}

/// `JSON.stringify(value, null, 2)` and a newline.
fn json<T: Serialize>(value: &T) -> String {
    let mut text = talia_json::to_string_pretty(value).unwrap_or_default();
    text.push('\n');
    text
}

fn client(client: &ClientMetadata) -> String {
    let kind = (client.device_type != DeviceType::Unknown).then(|| word(&client.device_type));
    let details: Vec<&str> = [
        client.label.as_deref(),
        kind.as_deref(),
        client.os.as_deref(),
        client.browser.as_deref(),
        client.ip_address.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|part| !part.is_empty())
    .collect();
    if details.is_empty() {
        return "unlabeled client".to_owned();
    }
    details.join(" | ")
}

/// Blocks of lines with an empty line between them, or `none`.
fn blocks(blocks: Vec<String>, none: &str) -> String {
    if blocks.is_empty() {
        return format!("{none}\n");
    }
    blocks.join("\n\n") + "\n"
}

/// A code just made, with the address that carries it if `pair_url` is one.
pub(crate) fn new_pairing_link(
    link: &NewPairingLink,
    pair_url: Option<&str>,
    as_json: bool,
) -> String {
    let expires = link.expires_at.format_iso();
    if as_json {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Shown<'a> {
            id: &'a str,
            credential: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            label: Option<&'a str>,
            scopes: &'a [Scope],
            expires_at: String,
            #[serde(skip_serializing_if = "Option::is_none")]
            pair_url: Option<&'a str>,
        }
        return json(&Shown {
            id: &link.id,
            credential: &link.credential,
            label: link.label.as_deref().filter(|label| !label.is_empty()),
            scopes: &link.scopes,
            expires_at: expires,
            pair_url,
        });
    }
    let address = pair_url.map_or_else(String::new, |url| format!("Pair URL: {url}\n"));
    format!(
        "Issued client pairing token {}.\nToken: {}\n{address}Expires at: {expires}\n",
        link.id, link.credential
    )
}

pub(crate) fn pairing_links(links: &[PairingLink], as_json: bool) -> String {
    if as_json {
        return json(&links);
    }
    let shown = links
        .iter()
        .map(|link| {
            let label = link.label.as_deref().filter(|label| !label.is_empty());
            let label = label.map_or_else(String::new, |label| format!(" ({label})"));
            format!(
                "{}{label}\n  scopes: {}\n  created: {}\n  expires: {}",
                link.id,
                words(&link.scopes),
                link.created_at.format_iso(),
                link.expires_at.format_iso()
            )
        })
        .collect();
    blocks(shown, "No active pairing credentials.")
}

pub(crate) fn new_session(session: &NewSession, as_json: bool, token_only: bool) -> String {
    if token_only {
        return format!("{}\n", session.token);
    }
    let expires = session.expires_at.format_iso();
    if as_json {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Shown<'a> {
            session_id: &'a str,
            token: &'a str,
            method: Method,
            scopes: &'a [Scope],
            subject: &'a str,
            client: &'a ClientMetadata,
            expires_at: String,
        }
        return json(&Shown {
            session_id: &session.session_id,
            token: &session.token,
            method: session.method,
            scopes: &session.scopes,
            subject: &session.subject,
            client: &session.client,
            expires_at: expires,
        });
    }
    format!(
        "Issued bearer access token {}.\nScopes: {}\nToken: {}\nSubject: {}\nClient: {}\n\
         Expires at: {expires}\n",
        session.session_id,
        words(&session.scopes),
        session.token,
        session.subject,
        client(&session.client)
    )
}

pub(crate) fn sessions(sessions: &[ListedSession], as_json: bool) -> String {
    if as_json {
        return json(&sessions);
    }
    let never = |at: Option<DateTimeUtc>| at.map_or_else(|| "never".to_owned(), |at| at.format_iso());
    let shown = sessions
        .iter()
        .map(|session| {
            let connected = if session.connected { " connected" } else { "" };
            format!(
                "{}{connected}\n  scopes: {}\n  method: {}\n  subject: {}\n  client: {}\n  \
                 issued: {}\n  last connected: {}\n  expires: {}",
                session.session_id,
                words(&session.scopes),
                word(&session.method),
                session.subject,
                client(&session.client),
                session.issued_at.format_iso(),
                never(session.last_connected_at),
                session.expires_at.format_iso()
            )
        })
        .collect();
    blocks(shown, "No active sessions.")
}
