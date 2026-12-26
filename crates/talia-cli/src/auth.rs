//! `talia auth pairing …`, `talia auth session …` and `talia auth
//! connect-device …` (upstream's `cli/auth.ts`).
//!
//! **What gives access**: `pairing create` and `session issue` print a
//! credential to standard output, and nothing takes one as an argument. A
//! pairing code also lies in clear in the database (`talia_auth`).
//! `connect-device approve` lets in a device that waits, by the code it shows.
//!
//! **What takes it away**: the three `revoke`s. They go through the running
//! server, which closes what the client has open; without one, the same HTTP
//! API runs here over the data.

use std::path::Path;

use axum::http::{Method, header};
use serde_json::{Value, json};
use talia_auth::{CommandSessions, ConnectDevices};
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_prims::Duration;
use talia_store::StateDir;

use crate::failure::Failure;
use crate::spec::Line;
use crate::{Around, access_text, change, complain, print, server, written};

/// The scopes of `--scope`, or the standard ones of a client.
pub(crate) fn scopes(line: &Line) -> Result<Vec<Scope>, Failure> {
    let mut scopes = Vec::new();
    for name in line.all("scope") {
        // `review:write` is only read from old data.
        let scope = serde_json::from_value::<Scope>(name.into())
            .ok()
            .filter(|scope| *scope != Scope::ReviewWrite)
            .ok_or_else(|| Failure::new(format!("Invalid value for flag --scope: \"{name}\".")))?;
        if !scopes.contains(&scope) {
            scopes.push(scope);
        }
    }
    if scopes.is_empty() {
        return Ok(talia_auth::standard_client_scopes());
    }
    Ok(scopes)
}

/// Some thousand years; a time further off is no date.
const FARTHEST: f64 = 1e14;

/// `parseDurationInput`, in milliseconds: `5m` and its kin, or Effect's
/// `15 minutes`.
fn duration(text: &str) -> Option<i64> {
    let text = text.trim();
    let digits = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(0);
    let (amount, unit) = text.split_at(digits);
    let unit = match unit.to_ascii_lowercase().as_str() {
        "ms" => Some("millis"),
        "s" => Some("seconds"),
        "m" => Some("minutes"),
        "h" => Some("hours"),
        "d" => Some("days"),
        "w" => Some("weeks"),
        _ => None,
    };
    let long = match unit {
        Some(unit) if !amount.is_empty() => format!("{amount} {unit}"),
        _ => text.to_owned(),
    };
    let millis = Duration::parse(&long)?.as_millis();
    #[allow(clippy::cast_possible_truncation)]
    (millis.abs() < FARTHEST).then_some(millis as i64)
}

/// `--ttl`, in milliseconds.
pub(crate) fn ttl(line: &Line) -> Result<Option<i64>, Failure> {
    let Some(text) = line.get("ttl") else {
        return Ok(None);
    };
    duration(text).map(Some).ok_or_else(|| {
        Failure::new("Invalid duration. Use values like 5m, 1h, 30d, or 15 minutes.")
    })
}

/// The text of a flag. A blank one counts as none: the clients refuse a link or
/// a session with a blank label or subject, and with it the whole list it is in.
fn text(line: &Line, flag: &str) -> Option<String> {
    let text = line.get(flag).map(talia_prims::js::trim);
    text.filter(|text| !text.is_empty()).map(str::to_owned)
}

pub(crate) fn label(line: &Line) -> Option<String> {
    text(line, "label")
}

/// `url` with `code` after its `#`, where it is not sent to any server.
fn with_code(mut url: url::Url, code: &str) -> String {
    let fragment = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("token", code)
        .finish();
    url.set_fragment(Some(&fragment));
    url.into()
}

/// The `/pair` address of a server that carries `code` (`buildPairingUrl`):
/// whatever else `connection` asks for stays.
pub(crate) fn pairing_url(connection: &str, code: &str) -> Option<String> {
    let mut url = url::Url::parse(connection).ok()?;
    url.set_path("/pair");
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| name != "token")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    if !kept.is_empty() {
        url.query_pairs_mut().extend_pairs(kept);
    }
    Some(with_code(url, code))
}

/// The same below `--base-url`, of which only the origin counts
/// (`formatIssuedPairingCredential`).
fn base_pairing_url(base: &str, code: &str) -> Option<String> {
    let url = url::Url::parse(base).ok()?.join("/pair").ok()?;
    Some(with_code(url, code))
}

/// `--base-url`: where others reach the server.
fn base_url(line: &Line) -> Result<Option<&str>, Failure> {
    let Some(base) = line.get("base-url") else {
        return Ok(None);
    };
    let web = url::Url::parse(base).is_ok_and(|url| ["http", "https"].contains(&url.scheme()));
    if !web {
        return Err(Failure::new(
            "Invalid value for flag --base-url: expected an http:// or https:// URL.",
        ));
    }
    Ok(Some(base))
}

async fn data(around: &Around, base_dir: &Path) -> Result<CommandSessions, Failure> {
    server::sessions(around, base_dir).await
}

/// Nobody has the new credential, and it is good until it is too old: that must
/// not look like success.
fn lost(error: &std::io::Error, revoke: &str, id: &str) -> Failure {
    Failure::new(format!(
        "Could not write it out: {error}. Revoke it with `talia auth {revoke} {id}`."
    ))
}

async fn create_pairing(line: &Line, around: &Around, base_dir: &Path) -> Result<(), Failure> {
    let (scopes, ttl, base) = (scopes(line)?, ttl(line)?, base_url(line)?);
    let link = data(around, base_dir)
        .await?
        .create_pairing_link(scopes, label(line), ttl)
        .await
        .map_err(|error| server::failed(&error))?;
    let url = base.and_then(|base| base_pairing_url(base, &link.credential));
    let said = access_text::new_pairing_link(&link, url.as_deref(), line.switch("json"));
    written(&said).map_err(|error| lost(&error, "pairing revoke", &link.id))
}

async fn issue_session(line: &Line, around: &Around, base_dir: &Path) -> Result<(), Failure> {
    let (scopes, ttl) = (scopes(line)?, ttl(line)?);
    let subject = text(line, "subject");
    let session = data(around, base_dir)
        .await?
        .issue_session(scopes, subject, label(line), ttl)
        .await
        .map_err(|error| server::failed(&error))?;
    let (json, token_only) = (line.switch("json"), line.switch("token-only"));
    let said = access_text::new_session(&session, json, token_only);
    written(&said).map_err(|error| lost(&error, "session revoke", &session.session_id))
}

/// Takes back what `id` names. Says whether there was anything to take.
async fn revoke(
    around: &Around,
    base_dir: &Path,
    path: &str,
    field: &str,
    id: &str,
) -> Result<bool, Failure> {
    done(around, base_dir, path, field, id, "revoked").await
}

/// Has one thing changed that `id` names, through the running server or over
/// the data. `word` of its answer says whether there was such a thing.
async fn done(
    around: &Around,
    base_dir: &Path,
    path: &str,
    field: &str,
    id: &str,
    word: &str,
) -> Result<bool, Failure> {
    // Without a server, the change below makes a database where there is none: a
    // mistyped folder would look like one with nothing to change.
    if !StateDir::new(base_dir.join("userdata")).database().exists() {
        // This makes nothing, and says of such a folder what `list` says.
        data(around, base_dir).await?;
    }
    let body = talia_json::to_vec(&json!({ field: id }))
        .map_err(|error| Failure::new(error.to_string()))?;
    let scopes = [Scope::AccessWrite];
    change::change(
        around,
        base_dir,
        "talia auth",
        &scopes,
        |mut change, token| async move {
            let authorization = format!("Bearer {token}");
            let headers = [
                (header::AUTHORIZATION.as_str(), authorization.as_str()),
                (header::CONTENT_TYPE.as_str(), "application/json"),
            ];
            let answer = change
                .request(around, Method::POST, path, &headers, Some(body))
                .await?;
            let said: Option<Value> = serde_json::from_slice(&answer.body).ok();
            said.filter(|_| answer.status.is_success())
                .and_then(|said| said.get(word)?.as_bool())
                .ok_or_else(|| {
                    Failure::new(format!(
                        "The server did not say that it is {word}: {} {}",
                        answer.status,
                        String::from_utf8_lossy(&answer.body)
                    ))
                })
        },
    )
    .await
}

/// The argument, as the server reads an id.
fn id(line: &Line) -> Result<&str, Failure> {
    let id = line.argument(0).trim();
    if id.is_empty() {
        return Err(Failure::new("The id is empty."));
    }
    Ok(id)
}

async fn connect_devices(around: &Around, base_dir: &Path) -> Result<ConnectDevices, Failure> {
    let devices = data(around, base_dir).await?.connect_devices().await;
    devices.map_err(|error| server::failed(&error))
}

/// A code as a person types it, or as a device shows it
/// (`normalizeVerificationCode`).
fn normal(code: &str) -> String {
    let code = code.to_uppercase();
    let counts = |c: &char| c.is_ascii_digit() || c.is_ascii_uppercase();
    code.chars().filter(counts).collect()
}

/// The code of the argument, and whether another one is the same.
fn shown(line: &Line) -> Result<(String, impl Fn(&str) -> bool), Failure> {
    let code = id(line)?;
    let wanted = normal(code);
    Ok((access_text::plain(code), move |other: &str| {
        normal(other) == wanted
    }))
}

async fn approve_device(line: &Line, around: &Around, base_dir: &Path) -> Result<(), Failure> {
    let (code, same) = shown(line)?;
    let devices = connect_devices(around, base_dir).await?.waiting;
    let mut waiting = devices
        .into_iter()
        .filter(|(_, device)| same(&device.verification_code));
    // Two that show the same code cannot be told apart: neither gets in.
    let approved = match (waiting.next(), waiting.next()) {
        (Some((id, _)), None) => {
            let path = "/api/auth/connect-devices/approve";
            done(around, base_dir, path, "pairingLinkId", &id, "approved").await?
        }
        _ => false,
    };
    print(&if approved {
        format!("Approved {code}. The device connects on its next try.\n")
    } else {
        format!("No device waiting for approval shows {code}.\n")
    });
    Ok(())
}

async fn revoke_device(line: &Line, around: &Around, base_dir: &Path) -> Result<(), Failure> {
    let (code, same) = shown(line)?;
    let devices = connect_devices(around, base_dir).await?.trusted;
    let mut trusted = devices
        .into_iter()
        .filter(|device| same(&device.verification_code));
    let Some(device) = trusted.next() else {
        print(&format!("No trusted device shows {code}.\n"));
        return Ok(());
    };
    if trusted.next().is_some() {
        print(&format!(
            "More than one trusted device shows {code}; revoke it from a client.\n"
        ));
        return Ok(());
    }
    let (path, field) = ("/api/auth/connect-devices/revoke", "proofKeyThumbprint");
    // Whether or not it is still there: it is not trusted any more.
    revoke(around, base_dir, path, field, &device.proof_key_thumbprint).await?;
    print(&format!(
        "Revoked {code}. If approval for new devices is off, it can connect again on its own.\n"
    ));
    Ok(())
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let json = line.switch("json");
    match (line.path.get(1).copied(), line.path.get(2).copied()) {
        (Some("pairing"), Some("create")) => create_pairing(line, around, &base_dir).await,
        (Some("pairing"), Some("list")) => {
            let links = data(around, &base_dir)
                .await?
                .pairing_links()
                .await
                .map_err(|error| server::failed(&error))?;
            print(&access_text::pairing_links(&links, json));
            Ok(())
        }
        (Some("pairing"), Some("revoke")) => {
            let id = id(line)?;
            let path = "/api/auth/pairing-links/revoke";
            if revoke(around, &base_dir, path, "id", id).await? {
                print(&format!("Revoked pairing credential {id}.\n"));
            } else {
                print(&format!("No active pairing credential found for {id}.\n"));
                let hint = "If a device used it, end that device's session: \
                            `talia auth session list`";
                complain(&around.named(line, hint));
            }
            Ok(())
        }
        (Some("session"), Some("issue")) => issue_session(line, around, &base_dir).await,
        (Some("session"), Some("list")) => {
            let sessions = data(around, &base_dir)
                .await?
                .sessions()
                .await
                .map_err(|error| server::failed(&error))?;
            print(&access_text::sessions(&sessions, json));
            Ok(())
        }
        (Some("session"), Some("revoke")) => {
            let id = id(line)?;
            let path = "/api/auth/clients/revoke";
            if revoke(around, &base_dir, path, "sessionId", id).await? {
                print(&format!("Revoked session {id}.\n"));
            } else {
                print(&format!("No active session found for {id}.\n"));
            }
            Ok(())
        }
        (Some("connect-device"), Some("list")) => {
            let devices = connect_devices(around, &base_dir).await?;
            print(&access_text::connect_devices(&devices, json));
            Ok(())
        }
        (Some("connect-device"), Some("approve")) => approve_device(line, around, &base_dir).await,
        (Some("connect-device"), Some("revoke")) => revoke_device(line, around, &base_dir).await,
        _ => Err(Failure::new("This command is not available yet.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_addresses_are_upstream_s() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected.json")).unwrap();
        for case in expected["durations"].as_array().unwrap() {
            let text = case["text"].as_str().unwrap();
            assert_eq!(duration(text), case["millis"].as_i64(), "{text:?}");
        }
        for case in expected["urls"].as_array().unwrap() {
            let (address, code) = (case["address"].as_str(), case["code"].as_str());
            let url = pairing_url(address.unwrap(), code.unwrap());
            assert_eq!(url.as_deref(), case["url"].as_str());
        }
    }
}
