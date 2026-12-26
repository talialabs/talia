//! What `talia auth …` prints (upstream's `cliAuthFormat.ts`).

use serde::Serialize;
use talia_auth::{
    ClientMetadata, ConnectDevices, DeviceRequest, DeviceType, ListedSession, NewPairingLink,
    NewSession, PairingLink, TrustedDevice,
};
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

/// What a device, another environment, an agent, a workflow or the maker of an
/// entry wrote, safe for a terminal: a control
/// character could clear it, or draw entries that are not there. (Upstream
/// prints them as they are; `--json` escapes them.)
pub(crate) fn plain(text: &str) -> String {
    text.replace(char::is_control, "\u{fffd}")
}

fn client(client: &ClientMetadata) -> String {
    let kind = (client.device_type != DeviceType::Unknown).then(|| word(&client.device_type));
    let details: Vec<String> = [
        client.label.as_deref(),
        kind.as_deref(),
        client.os.as_deref(),
        client.browser.as_deref(),
        client.ip_address.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|part| !part.is_empty())
    .map(plain)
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
            let label = label.map_or_else(String::new, |label| format!(" ({})", plain(label)));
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
        plain(&session.subject),
        client(&session.client)
    )
}

pub(crate) fn sessions(sessions: &[ListedSession], as_json: bool) -> String {
    if as_json {
        return json(&sessions);
    }
    let never =
        |at: Option<DateTimeUtc>| at.map_or_else(|| "never".to_owned(), |at| at.format_iso());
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
                plain(&session.subject),
                client(&session.client),
                session.issued_at.format_iso(),
                never(session.last_connected_at),
                session.expires_at.format_iso()
            )
        })
        .collect();
    blocks(shown, "No active sessions.")
}

pub(crate) fn connect_devices(devices: &ConnectDevices, as_json: bool) -> String {
    if as_json {
        #[derive(Serialize)]
        struct Shown<'a> {
            waiting: Vec<&'a DeviceRequest>,
            trusted: &'a [TrustedDevice],
        }
        return json(&Shown {
            waiting: devices.waiting.iter().map(|(_, device)| device).collect(),
            trusted: &devices.trusted,
        });
    }
    let who = |known: Option<&ClientMetadata>| client(known.unwrap_or(&ClientMetadata::default()));
    let mut lines = vec![if devices.waiting.is_empty() {
        "No devices are waiting for approval.".to_owned()
    } else {
        "Waiting for approval:".to_owned()
    }];
    lines.extend(devices.waiting.iter().map(|(_, device)| {
        let who = who(device.client.as_ref());
        format!("  {}  {who}", device.verification_code)
    }));
    lines.push(String::new());
    lines.push(if devices.trusted.is_empty() {
        "No trusted Talia Connect devices.".to_owned()
    } else {
        "Trusted:".to_owned()
    });
    lines.extend(devices.trusted.iter().map(|device| {
        let who = who(device.client.as_ref());
        let since = device.approved_at.format_iso();
        format!("  {}  {who}  since {since}", device.verification_code)
    }));
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &str = "K7QM2XFDHJ3P";

    fn at(day: u8) -> DateTimeUtc {
        DateTimeUtc::parse(&format!("2026-01-0{day}T03:04:05.678Z")).unwrap()
    }

    fn scopes() -> Vec<Scope> {
        vec![Scope::OrchestrationRead, Scope::AccessWrite]
    }

    fn made(label: Option<&str>) -> NewPairingLink {
        NewPairingLink {
            id: "link-1".to_owned(),
            credential: CODE.to_owned(),
            label: label.map(str::to_owned),
            scopes: scopes(),
            expires_at: at(2),
        }
    }

    fn listed_link(id: &str, label: Option<&str>) -> PairingLink {
        PairingLink {
            id: id.to_owned(),
            label: label.map(str::to_owned),
            scopes: scopes(),
            created_at: at(1),
            expires_at: at(2),
        }
    }

    fn issued() -> NewSession {
        NewSession {
            session_id: "session-1".to_owned(),
            token: "body.signature".to_owned(),
            method: Method::BearerAccessToken,
            scopes: scopes(),
            subject: "cli-issued-session".to_owned(),
            client: ClientMetadata {
                label: Some("ci".to_owned()),
                device_type: DeviceType::Bot,
                ..ClientMetadata::default()
            },
            expires_at: at(3),
        }
    }

    fn listed_session() -> ListedSession {
        ListedSession {
            session_id: "session-1".to_owned(),
            method: Method::BearerAccessToken,
            scopes: scopes(),
            subject: "cli-issued-session".to_owned(),
            client: ClientMetadata::default(),
            connected: false,
            issued_at: at(1),
            expires_at: at(3),
            last_connected_at: None,
        }
    }

    fn other_session() -> ListedSession {
        let full = |text: &str| Some(text.to_owned());
        ListedSession {
            session_id: "session-2".to_owned(),
            method: Method::BrowserSessionCookie,
            client: ClientMetadata {
                label: full("a phone"),
                ip_address: full("10.0.0.2"),
                user_agent: full("Agent/1"),
                device_type: DeviceType::Mobile,
                os: full("iOS"),
                browser: full("Safari"),
            },
            connected: true,
            last_connected_at: Some(at(2)),
            ..listed_session()
        }
    }

    fn some_devices() -> ConnectDevices {
        let known = || Some(other_session().client);
        let waits = |code: &str, client| DeviceRequest {
            verification_code: code.to_owned(),
            client,
        };
        let trusted = |code: &str, client, day| TrustedDevice {
            proof_key_thumbprint: format!("the-key-of-{code}"),
            verification_code: code.to_owned(),
            client,
            approved_at: at(day),
        };
        ConnectDevices {
            waiting: vec![
                ("link-1".to_owned(), waits("K7QM-2XFD", None)),
                ("link-2".to_owned(), waits("HJ3P-K7QM", known())),
            ],
            trusted: vec![
                trusted("2XFD-HJ3P", known(), 2),
                trusted("QM2X-FDHJ", None, 1),
            ],
        }
    }

    #[test]
    fn what_a_device_says_of_itself_cannot_draw_on_the_terminal() {
        let forged = "x\u{1b}[2J\r\n\nsession-9\n  scopes: access:write\u{9b}";
        let text = || Some(forged.to_owned());
        let client = ClientMetadata {
            label: text(),
            ip_address: text(),
            os: text(),
            browser: text(),
            ..ClientMetadata::default()
        };
        let listed = ListedSession {
            subject: forged.to_owned(),
            client: client.clone(),
            ..listed_session()
        };
        let made = NewSession {
            subject: forged.to_owned(),
            client,
            ..issued()
        };
        let lines = |text: &str| {
            let drawn = text.chars().any(|c| c.is_control() && c != '\n');
            assert!(!drawn, "{text:?}");
            text.lines().count()
        };
        let link = |label| pairing_links(&[listed_link("link-1", Some(label))], false);
        assert_eq!(lines(&link(forged)), lines(&link("a phone")));
        assert_eq!(
            lines(&sessions(&[listed], false)),
            lines(&sessions(&[listed_session()], false))
        );
        assert_eq!(
            lines(&new_session(&made, false, false)),
            lines(&new_session(&issued(), false, false))
        );
    }

    #[test]
    fn everything_is_printed_as_upstream_prints_it() {
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("../tests/upstream/expected.json")).unwrap();
        let mut printed = Vec::new();
        let base = "https://host.example/pair#token=K7QM2XFDHJ3P";
        let links = [
            listed_link("link-1", None),
            listed_link("link-2", Some("a phone")),
        ];
        let both = [listed_session(), other_session()];
        let devices = [
            ConnectDevices {
                waiting: Vec::new(),
                trusted: Vec::new(),
            },
            some_devices(),
        ];
        for (as_json, kind) in [(false, "text"), (true, "json")] {
            printed.extend([
                (
                    format!("pairing create, {kind}"),
                    new_pairing_link(&made(None), None, as_json),
                ),
                (
                    format!("pairing create with a label and a base URL, {kind}"),
                    new_pairing_link(&made(Some("a phone")), Some(base), as_json),
                ),
                (
                    format!("pairing list 0, {kind}"),
                    pairing_links(&[], as_json),
                ),
                (
                    format!("pairing list 1, {kind}"),
                    pairing_links(&links, as_json),
                ),
                (
                    format!("session issue, {kind}"),
                    new_session(&issued(), as_json, false),
                ),
                (format!("session list 0, {kind}"), sessions(&[], as_json)),
                (format!("session list 1, {kind}"), sessions(&both, as_json)),
                (
                    format!("connect-device list 0, {kind}"),
                    connect_devices(&devices[0], as_json),
                ),
                (
                    format!("connect-device list 1, {kind}"),
                    connect_devices(&devices[1], as_json),
                ),
            ]);
        }
        printed.push((
            "session issue, token only".to_owned(),
            new_session(&issued(), false, true),
        ));
        assert_eq!(
            printed.len(),
            expected["printed"].as_object().unwrap().len()
        );
        for (name, ours) in printed {
            let theirs = expected["printed"][&name].as_str().unwrap();
            let theirs = theirs.replace("T3 Connect", "Talia Connect");
            assert_eq!(ours, theirs, "{name}");
        }
    }
}
