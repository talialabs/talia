//! Who and what the other app could reach: the machines it was linked with, the
//! devices signed in to it, and accounts whose sign-in it keeps. None of that is
//! copied. It is named, so that a person knows what to do again.
//!
//! Of secrets only the names of their files are looked at.

use std::fs;
use std::path::Path;

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use talia_store::rusqlite::{self, Connection};
use talia_store::{Error, Store};

use crate::settings::name_of;

/// Another machine that the source was linked with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    pub name: String,
    /// Where it was reached.
    pub addresses: Vec<String>,
}

/// What a person signs in to or pairs again, by name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Access {
    pub machines: Vec<Machine>,
    /// Browsers and apps that were signed in to the source.
    pub devices: Vec<String>,
    /// MCP servers with a sign-in in the browser.
    pub mcp_servers: Vec<String>,
    /// Accounts of Cursor that the source signed in.
    pub cursor_accounts: Vec<String>,
    /// The source could be reached through T3 Connect.
    pub is_connected: bool,
}

/// The names of the secrets in the state folder of the source.
struct Secrets(Vec<String>);

impl Secrets {
    fn of(state: &Path) -> Self {
        let entries = fs::read_dir(state.join("secrets"));
        let names = { entries.into_iter().flatten().flatten() }
            .filter_map(|entry| entry.file_name().into_string().ok());
        Self(names.collect())
    }

    fn has(&self, name: &str) -> bool {
        self.0.iter().any(|one| one == name)
    }
}

fn hash(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The file of an MCP server's sign-in (`McpClientOAuth.ts`, `keyOf`).
fn of_mcp_server(name: &str, url: &str) -> String {
    let hash = hash(&format!("{name}\0{url}"));
    format!("mcp-client-oauth-{}.bin", &hash[..32])
}

/// The file of an account's sign-in (`ProviderCredentialStore.ts`).
fn of_account(namespace: &str, id: &str) -> String {
    let hash = hash(&format!("{}:{namespace}{id}", namespace.len()));
    format!("provider-auth-{hash}.bin")
}

/// The MCP servers of the settings that somebody signed in to: those of all
/// projects, and those that a project has for itself.
fn mcp_servers(settings: &Value, secrets: &Secrets) -> Vec<String> {
    let projects = settings.get("projectSettingsOverrides");
    let projects = projects.and_then(Value::as_object);
    let mut found: Vec<String> = { [settings].into_iter() }
        .chain(projects.into_iter().flat_map(|projects| projects.values()))
        .filter_map(|place| place.get("mcpServers")?.as_object())
        .flatten()
        .filter(|(name, server)| {
            let url = server.pointer("/transport/url").and_then(Value::as_str);
            url.is_some_and(|url| secrets.has(&of_mcp_server(name, url)))
        })
        .map(|(name, _)| name.clone())
        .collect();
    found.sort();
    found.dedup();
    found
}

const CURSOR: &str = "cursor";

/// The accounts of Cursor with a sign-in. The first is there also when the
/// settings say nothing about it.
fn cursor_accounts(settings: &Value, secrets: &Secrets) -> Vec<String> {
    let instances = settings.get("providerInstances").and_then(Value::as_object);
    let of_settings = { instances.into_iter().flatten() }
        .filter(|(_, instance)| instance.get("driver").and_then(Value::as_str) == Some(CURSOR))
        .map(|(id, instance)| (id.as_str(), name_of(id, instance, CURSOR, "Cursor")));
    let mut accounts: Vec<(&str, String)> = of_settings.collect();
    if accounts.iter().all(|(id, _)| *id != CURSOR) {
        accounts.push((CURSOR, "Cursor".to_owned()));
    }
    { accounts.into_iter() }
        .filter(|(id, _)| secrets.has(&of_account(CURSOR, id)))
        .map(|(_, name)| name)
        .collect()
}

pub(crate) fn machines(conn: &Connection) -> rusqlite::Result<Vec<Machine>> {
    let mut statement =
        conn.prepare("SELECT label, urls_json FROM peer_environment_links ORDER BY label")?;
    let rows = statement.query_map([], |row| {
        let urls: String = row.get(1)?;
        Ok(Machine {
            name: row.get(0)?,
            addresses: talia_json::from_str(&urls).unwrap_or_default(),
        })
    })?;
    rows.collect()
}

/// What may still come in at `now`, each name once. One that says neither what
/// it is called nor what it runs on is of no use in a list.
pub(crate) fn devices(conn: &Connection, now: &str) -> rusqlite::Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT DISTINCT name FROM (
           SELECT coalesce(nullif(trim(client_label), ''),
                    nullif(concat_ws(' on ', client_browser, client_os), '')) AS name
           FROM auth_sessions WHERE revoked_at IS NULL AND expires_at > ?1)
         WHERE name IS NOT NULL ORDER BY name",
    )?;
    let rows = statement.query_map([now], |row| row.get(0))?;
    rows.collect()
}

/// What the settings and the names of the secrets say.
pub(crate) fn of_files(state: &Path) -> Access {
    let secrets = Secrets::of(state);
    // Settings that do not read are reported where they are copied.
    let settings = fs::read(state.join("settings.json")).unwrap_or_default();
    let settings: Value = talia_json::from_slice(&settings).unwrap_or_default();
    Access {
        mcp_servers: mcp_servers(&settings, &secrets),
        cursor_accounts: cursor_accounts(&settings, &secrets),
        is_connected: secrets.has("cloud-relay-environment-credential.bin"),
        ..Access::default()
    }
}

/// From the copy in `store`, before its rows are removed, and the state folder
/// of the source.
pub(crate) async fn read(store: &Store, state: &Path, now: String) -> Result<Access, Error> {
    let (machines, devices) = store
        .read(move |conn| Ok::<_, Error>((machines(conn)?, devices(conn, &now)?)))
        .await?;
    Ok(Access {
        machines,
        devices,
        ..of_files(state)
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn sign_ins_are_known_by_the_names_of_their_files() {
        // The names as Node's `crypto` makes them of the same texts.
        let secrets = Secrets(
            [
                "mcp-client-oauth-064693d64863617df76f39e744c788b0.bin",
                "provider-auth-02a8ae355046b982b21f46e0b092be604758b64fa8ae971800289f628c780a54.bin",
                "provider-auth-d1796c2eefdb6e98f2de6c3f25c3c269170dbbe5e436d2020d1d98186424031a.bin",
            ]
            .map(str::to_owned)
            .to_vec(),
        );
        let server = |url: &str| json!({"transport": {"type": "http", "url": url}});
        let settings = json!({
            "mcpServers": {"tracker": server("https://a.invalid/mcp"), "never": server("https://b.invalid")},
            "projectSettingsOverrides": {"p": {"mcpServers": {
                "tracker": server("https://other.invalid"),
                "local": {"transport": {"type": "stdio", "command": "x"}},
            }}},
            "providerInstances": {
                "cursor_two": {"driver": "cursor", "displayName": "Second"},
                "cursor_out": {"driver": "cursor", "displayName": "Signed out"},
            },
        });
        assert_eq!(mcp_servers(&settings, &secrets), ["tracker"]);
        assert_eq!(cursor_accounts(&settings, &secrets), ["Second", "Cursor"]);
    }
}
