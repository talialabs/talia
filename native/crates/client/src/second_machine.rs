//! Adding a project to a second machine (`AddProjectToMachineDialog`, `addProjectToMachine.ts`,
//! `cloneUrl.ts`): the address it is cloned from, the folder it goes into, and the ignored files
//! that are copied along. Those files are often keys and passwords, so what is read of them is
//! kept out of `Debug`.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::Call;
use crate::places::projects::{clone_name, initial};
use crate::time::Millis;

/// A larger file would arrive truncated (`COPYABLE_FILE_MAX_BYTES`).
pub const FILE_MAX_BYTES: u64 = 1024 * 1024;
/// The server lists at most this many ignored files.
pub const FILES_MAX_COUNT: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Ssh,
    Https,
}

/// An address git clones from, taken apart.
struct Parsed<'a> {
    protocol: Protocol,
    host: &'a str,
    path: &'a str,
    custom_port: bool,
    scp: bool,
}

fn drive(path: &str) -> bool {
    let start = path.as_bytes();
    start.len() >= 3
        && start[0].is_ascii_alphabetic()
        && start[1] == b':'
        && b"/\\".contains(&start[2])
}

/// `scheme://[userinfo@]host[:port]/path`.
fn url_parts(rest: &str) -> Option<(&str, bool, &str)> {
    let (authority, path) = rest.split_once('/')?;
    if path.is_empty() || authority.chars().any(char::is_whitespace) {
        return None;
    }
    let address = authority.rsplit_once('@').map_or(authority, |one| one.1);
    let (host, port) = match address.strip_prefix('[') {
        Some(inner) => {
            let end = inner.find(']')? + 2;
            address.split_at(end)
        }
        None => address.split_at(address.find(':').unwrap_or(address.len())),
    };
    let port_ok = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|port| !port.is_empty() && port.chars().all(|one| one.is_ascii_digit()));
    let host_ok = !host.is_empty() && (host.starts_with('[') || !host.contains(['@', ':']));
    (port_ok && host_ok).then_some((host, !port.is_empty(), path))
}

/// `[user@]host:path`.
fn scp_parts(url: &str) -> Option<(&str, &str)> {
    let at = url.find('@');
    let user = at.filter(|at| {
        *at > 0 && !url[..*at].contains(['/', ':']) && !url[..*at].contains(char::is_whitespace)
    });
    let rest = user.map_or(url, |at| &url[at + 1..]);
    let (host, path) = if let Some(inner) = rest.strip_prefix('[') {
        let end = inner.find(']')? + 2;
        (&rest[..end], rest[end..].strip_prefix(':')?)
    } else {
        let (host, path) = rest.split_once(':')?;
        if host.contains(['/', '[', ']']) || host.chars().any(char::is_whitespace) {
            return None;
        }
        (host, path)
    };
    let ok = !host.is_empty() && !path.is_empty() && !path.starts_with("//");
    ok.then_some((host, path))
}

fn parse(url: &str) -> Option<Parsed<'_>> {
    let url = url.trim();
    if drive(url) {
        return None;
    }
    let after = |scheme: &str| url.strip_prefix(scheme);
    if let Some(rest) = after("ssh://") {
        if let Some((host, custom_port, path)) = url_parts(rest) {
            return Some(Parsed {
                protocol: Protocol::Ssh,
                host,
                path,
                custom_port,
                scp: false,
            });
        }
    } else if let Some(rest) = after("https://").or_else(|| after("http://"))
        && let Some((host, custom_port, path)) = url_parts(rest)
    {
        return Some(Parsed {
            protocol: Protocol::Https,
            host,
            path,
            custom_port,
            scp: false,
        });
    }
    let (host, path) = scp_parts(url)?;
    Some(Parsed {
        protocol: Protocol::Ssh,
        host,
        path,
        custom_port: false,
        scp: true,
    })
}

/// The address without the login it may carry (`withoutRemoteUrlCredentials`): an older server
/// reports the remote as it is configured. Nothing shows or sends an address without this.
#[must_use]
pub fn without_login(url: &str) -> String {
    let url = url.trim_start();
    if let Some((helper, address)) = url.split_once("::")
        && helper.starts_with(|one: char| one.is_ascii_alphabetic())
        && helper
            .chars()
            .all(|one| one.is_ascii_alphanumeric() || "+.-".contains(one))
    {
        return format!("{helper}::{}", without_login(address));
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (login, host) = match authority.rsplit_once('@') {
        Some((login, host)) => (Some(login), host),
        None => (None, authority),
    };
    let address = format!("{host}{path}");
    if !matches!(scheme, "ssh" | "git+ssh" | "ssh+git") {
        let address = match address.split_once('?') {
            Some((before, query)) => {
                let fragment = query.find('#').map_or("", |at| &query[at..]);
                format!("{before}{fragment}")
            }
            None => address,
        };
        return format!("{scheme}://{address}");
    }
    let user = login
        .and_then(|login| login.split(':').next())
        .unwrap_or("");
    let at = if user.is_empty() { "" } else { "@" };
    format!("{scheme}://{user}{at}{address}")
}

#[must_use]
pub fn protocol(url: &str) -> Option<Protocol> {
    parse(url).map(|parsed| parsed.protocol)
}

fn decoded(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = path.get(at + 1..at + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// As `encodeURIComponent` writes it.
fn encoded(part: &str) -> String {
    let mut out = String::new();
    for byte in part.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The same repository over the other protocol, since the other machine may have a login for
/// only one. None where it cannot be rewritten safely (`cloneUrlForProtocol`; unlike upstream,
/// the hosts of Azure DevOps and Bitbucket are not rewritten at all).
#[must_use]
pub fn for_protocol(url: &str, wanted: Protocol) -> Option<String> {
    let parsed = parse(url)?;
    if parsed.protocol == wanted {
        return Some(url.trim().to_owned());
    }
    let host = parsed.host.to_ascii_lowercase();
    let special = ["azure.com", "visualstudio.com", "bitbucket.org"];
    if parsed.custom_port
        || parsed.scp && parsed.path.starts_with('/')
        || parsed.protocol == Protocol::Https && url.contains(['?', '#'])
        || special.iter().any(|one| host.ends_with(one))
    {
        return None;
    }
    match wanted {
        Protocol::Ssh => Some(format!("git@{}:{}", parsed.host, decoded(parsed.path)?)),
        Protocol::Https => {
            let path = if parsed.scp {
                let parts: Vec<_> = parsed.path.split('/').map(encoded).collect();
                parts.join("/")
            } else {
                let bytes = parsed.path.as_bytes();
                let mut path = String::new();
                for (at, one) in parsed.path.char_indices() {
                    let escape = bytes
                        .get(at + 1..at + 3)
                        .is_some_and(|two| two.iter().all(u8::is_ascii_hexdigit));
                    match one {
                        '%' if !escape => path.push_str("%25"),
                        '#' => path.push_str("%23"),
                        '?' => path.push_str("%3F"),
                        ' ' => path.push_str("%20"),
                        one => path.push(one),
                    }
                }
                path
            };
            Some(format!("https://{}/{path}", parsed.host))
        }
    }
}

/// The folder a clone gets, below the folder of the settings: with ghq's layout
/// `host/owner/repository`, else the repository's name (`getCloneDirectoryPath`).
#[must_use]
pub fn directory(url: &str, ghq: bool) -> String {
    ghq.then(|| repository_path(url))
        .flatten()
        .unwrap_or_else(|| clone_name(url).to_owned())
}

/// An scp path without the query somebody pasted after it (`withoutScpQuery`).
fn without_query(path: &str) -> &str {
    let keyed = |after: &str| {
        after
            .split_once('=')
            .is_some_and(|(key, _)| !key.is_empty() && !key.contains(['/', '?']))
    };
    let cut = |test: &dyn Fn(&str, &str) -> bool| {
        path.match_indices('?')
            .find(|(at, _)| test(&path[..*at], &path[at + 1..]))
            .map(|(at, _)| &path[..at])
    };
    cut(&|before, after| before.ends_with('/') && keyed(after))
        .or_else(|| {
            cut(&|before, after| {
                let leaf = before.trim_end_matches('/').to_ascii_lowercase();
                leaf.ends_with(".git") && keyed(after)
            })
        })
        .or_else(|| {
            cut(&|before, after| {
                let page = ["ref=", "branch=", "view="];
                !before.is_empty()
                    && !before.ends_with(['/', '?'])
                    && page.iter().any(|key| after.starts_with(key))
            })
        })
        .or_else(|| cut(&|_, after| !after.trim_end_matches('/').contains('/')))
        .unwrap_or(path)
}

/// Git keeps a `%` that starts no escape in an ssh path as typed.
fn lone_percent_escaped(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = String::new();
    for (at, one) in path.char_indices() {
        let escape = bytes
            .get(at + 1..at + 3)
            .is_some_and(|two| two.iter().all(u8::is_ascii_hexdigit));
        match one {
            '%' if !escape => out.push_str("%25"),
            one => out.push(one),
        }
    }
    out
}

/// A name Windows keeps for a device, which no folder can have there.
fn device(part: &str) -> bool {
    let name = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let name = name.to_ascii_lowercase();
    let numbered = name
        .strip_prefix("com")
        .or_else(|| name.strip_prefix("lpt"))
        .is_some_and(|rest| {
            rest.chars().count() == 1 && rest.chars().all(|one| "0123456789¹²³".contains(one))
        });
    numbered || ["con", "prn", "aux", "nul", "conin$", "conout$"].contains(&name.as_str())
}

fn repository_path(url: &str) -> Option<String> {
    let parsed = parse(url)?;
    let first = |signs: &[char]| parsed.path.split(signs).next().unwrap_or_default();
    let path = if parsed.scp {
        without_query(parsed.path).to_owned()
    } else if parsed.protocol == Protocol::Ssh {
        decoded(&lone_percent_escaped(first(&['?'])))?
    } else {
        decoded(first(&['?', '#']))?
    };
    let mut parts = vec![parsed.host];
    parts.extend(path.split('/').filter(|part| !part.is_empty()));
    let last = parts.len() - 1;
    parts[last] = parts[last].strip_suffix(".git").unwrap_or(parts[last]);
    // Nothing that could leave the folder of the settings.
    let safe = |part: &&str| {
        !part.is_empty()
            && !matches!(*part, "." | "..")
            && !part.contains(|one: char| "\\:*?\"<>|".contains(one) || one.is_control())
            && !part.ends_with([' ', '.'])
            && !device(part)
    };
    (parts.len() >= 2 && parts.iter().all(safe)).then(|| parts.join("/"))
}

/// The folder on the other machine that is offered at first.
#[must_use]
pub fn destination(base: Option<&str>, url: &str, ghq: bool) -> String {
    format!("{}{}", initial(base), directory(url, ghq))
}

/// Where a project sits below its repository's top folder, or "".
#[must_use]
pub fn subdirectory(root: Option<&str>, workspace: &str) -> String {
    let Some(root) = root.filter(|root| !root.is_empty()) else {
        return String::new();
    };
    let prefix = root.trim_end_matches(['/', '\\']);
    let rest = workspace.strip_prefix(prefix);
    rest.and_then(|rest| rest.strip_prefix(['/', '\\']))
        .map_or_else(String::new, |rest| rest.replace('\\', "/"))
}

/// The ignored files people almost always want on a new machine: env files.
#[must_use]
pub fn copied_by_default(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let env = name == ".env"
        || name
            .strip_prefix(".env.")
            .is_some_and(|rest| !rest.is_empty());
    env || matches!(name, ".envrc" | ".dev.vars")
}

/// An ignored file of a project.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Ignored {
    pub path: String,
    pub byte_length: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Listing {
    pub files: Vec<Ignored>,
    pub truncated: bool,
}

impl Listing {
    #[must_use]
    pub fn read(answer: &Value) -> Option<Self> {
        answer.get("files")?;
        Self::deserialize(answer).ok()
    }
}

#[must_use]
pub fn list_ignored(cwd: &str) -> Call {
    Call::read("projects.listIgnoredFiles", json!({ "cwd": cwd })).private()
}

#[must_use]
pub fn read_file(cwd: &str, path: &str) -> Call {
    let payload = json!({"cwd": cwd, "relativePath": path});
    Call::read("projects.readFile", payload).private()
}

/// The text to write on the other machine, of the answer to [`read_file`]. A byte order mark is
/// decoded away by the read; text exactly three bytes shorter than the file had one.
///
/// # Errors
/// Why the file is not copied.
pub fn contents(answer: &Value) -> Result<String, &'static str> {
    if answer["truncated"] == json!(true) {
        return Err("Too large to copy.");
    }
    let (Some(text), Some(bytes)) = (answer["contents"].as_str(), answer["byteLength"].as_u64())
    else {
        return Err("It could not be read.");
    };
    let mark = bytes.checked_sub(text.len() as u64) == Some(3);
    Ok(if mark {
        format!("\u{feff}{text}")
    } else {
        text.to_owned()
    })
}

#[must_use]
pub fn write_file(cwd: &str, path: &str, contents: &str) -> Call {
    crate::file_tools::write(cwd, path, contents, None).private()
}

/// `projectClone.start` on the other machine, for a project that keeps its title.
#[must_use]
pub fn clone(
    project: &str,
    title: &str,
    now: Millis,
    url: &str,
    destination: &str,
    subdirectory: &str,
) -> Call {
    let mut call = crate::places::projects::clone(project, now, url, destination);
    call.payload["title"] = title.into();
    if !subdirectory.is_empty() {
        call.payload["subdirectory"] = subdirectory.into();
    }
    call
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_folders_are_what_upstream_makes_of_them() {
        let expected: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/second_machine.json"
        ))
        .expect("the expectations");
        for one in expected["urls"].as_array().expect("urls") {
            let url = one["url"].as_str().expect("a url");
            assert_eq!(without_login(url), one["clean"], "{url}");
            let said = |protocol: Option<Protocol>| match protocol {
                Some(Protocol::Ssh) => json!("ssh"),
                Some(Protocol::Https) => json!("https"),
                None => Value::Null,
            };
            assert_eq!(said(protocol(url)), one["protocol"], "{url}");
            // Azure DevOps is rewritten by upstream and left alone here.
            let special = url.contains("azure.com");
            for (wanted, key) in [(Protocol::Ssh, "ssh"), (Protocol::Https, "https")] {
                if special && for_protocol(url, wanted).is_none() {
                    continue;
                }
                assert_eq!(json!(for_protocol(url, wanted)), one[key], "{url} as {key}");
            }
            let ghq = one["ghq"].as_str().unwrap_or_else(|| clone_name(url));
            assert_eq!(directory(url, true), ghq, "{url}");
        }
        for one in expected["names"].as_array().expect("names") {
            let path = one["path"].as_str().expect("a path");
            assert_eq!(copied_by_default(path), one["copied"], "{path}");
        }
        for one in expected["below"].as_array().expect("below") {
            let root = one["root"].as_str();
            let workspace = one["workspace"].as_str().expect("a folder");
            assert_eq!(subdirectory(root, workspace), one["is"], "{workspace}");
        }
    }

    #[test]
    fn a_mark_the_read_took_off_is_put_back() {
        let read = |text: &str, bytes: u64| json!({"contents": text, "byteLength": bytes});
        assert_eq!(contents(&read("A=1", 3)), Ok("A=1".to_owned()));
        assert_eq!(contents(&read("A=1", 6)), Ok("\u{feff}A=1".to_owned()));
        let cut = json!({"contents": "A", "byteLength": 9, "truncated": true});
        assert!(contents(&cut).is_err());
        assert!(!format!("{:?}", write_file("/x", ".env", "KEY=1")).contains("KEY"));
    }
}
