//! What the person who starts the server says about the tunnel: its public
//! name and the file with its run token.

use std::fmt;
use std::io;
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use base64::Engine as _;
use serde::Deserialize;

/// A run token is under 300 bytes; a file this large is something else.
pub(crate) const MAX_TOKEN_FILE: u64 = 16 * 1024;

/// A full DNS name in lower case, without a port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostName(String);

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0} is not a host name such as talia.example.org")]
pub struct InvalidHost(String);

impl FromStr for HostName {
    type Err = InvalidHost;

    fn from_str(text: &str) -> Result<Self, InvalidHost> {
        let name = text.trim().to_ascii_lowercase();
        let label = |label: &str| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        };
        let mut labels = name.rsplit('.');
        // The last label of a name is never a number: that would be an address.
        let top = labels.next().unwrap_or_default();
        let named = label(top) && top.bytes().any(|byte| byte.is_ascii_alphabetic());
        let rest: Vec<&str> = labels.collect();
        if name.len() > 253 || !named || rest.is_empty() || !rest.into_iter().all(label) {
            return Err(InvalidHost(text.to_owned()));
        }
        Ok(Self(name))
    }
}

impl HostName {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn origin(&self) -> String {
        format!("https://{}", self.0)
    }
}

impl fmt::Display for HostName {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        to.write_str(&self.0)
    }
}

/// The tunnel a server was started with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    pub host: HostName,
    pub token_file: PathBuf,
}

/// Why a token file is not used. Says nothing of what is in it.
#[derive(Debug, thiserror::Error)]
pub enum TokenProblem {
    #[error(
        "The tunnel's token is not at {path}: {source}. Run `talia tunnel remove`, then \
         `talia tunnel setup`."
    )]
    Unreadable { path: PathBuf, source: io::Error },
    #[error("{0} is not a file")]
    NotAFile(PathBuf),
    #[error("{0} belongs to another user")]
    AnothersFile(PathBuf),
    #[error(
        "Others on this machine can read {path} (mode {mode:o}), and whoever has the token can \
         answer in talia's place. Run: chmod 600 {path}"
    )]
    TooOpen { path: PathBuf, mode: u32 },
    #[error("What is in {0} is not the run token of a Cloudflare tunnel")]
    NotAToken(PathBuf),
}

/// `connection.TunnelToken` of cloudflared, as much of it as tells one.
#[derive(Deserialize)]
struct RunToken {
    #[serde(rename = "a")]
    account: String,
    #[serde(rename = "s")]
    secret: String,
    #[serde(rename = "t")]
    tunnel: String,
}

/// The tunnel's id, if `token` is a run token.
#[must_use]
pub fn check_token(token: &str) -> Option<String> {
    let json = base64::engine::general_purpose::STANDARD
        .decode(token)
        .ok()?;
    let token: RunToken = serde_json::from_slice(&json).ok()?;
    let filled = !token.account.is_empty() && !token.secret.is_empty();
    (filled && !token.tunnel.is_empty()).then_some(token.tunnel)
}

/// Reads the run token of `path`, which nobody else may be able to read.
pub fn read_token(path: &Path) -> Result<String, TokenProblem> {
    let unreadable = |source| TokenProblem::Unreadable {
        path: path.to_owned(),
        source,
    };
    // What is checked is what is read: one open file.
    let file = std::fs::File::open(path).map_err(unreadable)?;
    let about = file.metadata().map_err(unreadable)?;
    if !about.is_file() {
        return Err(TokenProblem::NotAFile(path.to_owned()));
    }
    if about.uid() != rustix::process::geteuid().as_raw() {
        return Err(TokenProblem::AnothersFile(path.to_owned()));
    }
    let mode = about.mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(TokenProblem::TooOpen {
            path: path.to_owned(),
            mode,
        });
    }
    let mut text = String::new();
    let read = file.take(MAX_TOKEN_FILE).read_to_string(&mut text);
    let token = text.trim();
    if read.is_err() || check_token(token).is_none() {
        return Err(TokenProblem::NotAToken(path.to_owned()));
    }
    Ok(token.to_owned())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn token(json: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(json)
    }

    #[test]
    fn only_full_names_are_taken() {
        for name in ["talia.example.org", "a-b.c1.example.co.uk"] {
            assert_eq!(name.parse::<HostName>().unwrap().as_str(), name);
        }
        let mixed: HostName = " Talia.Example.ORG ".parse().unwrap();
        assert_eq!(mixed.origin(), "https://talia.example.org");
        for name in [
            "",
            "localhost",
            "127.0.0.1",
            "talia.example.org:443",
            "https://talia.example.org",
            "talia.example.org/x",
            "talia..org",
            "-a.org",
            "a_b.org",
            "talia.example.org.",
            "*.example.org",
            "a\".org",
            "a.org\nservice: ssh",
        ] {
            assert!(name.parse::<HostName>().is_err(), "{name}");
        }
    }

    #[test]
    fn a_token_file_is_the_owners_alone() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("token");
        let good = token(r#"{"a":"account","t":"the-tunnel","s":"c2VjcmV0"}"#);
        let write = |text: &str, mode| {
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        assert!(matches!(
            read_token(&path),
            Err(TokenProblem::Unreadable { .. })
        ));
        write(&format!("{good}\n"), 0o600);
        assert_eq!(read_token(&path).unwrap(), good);
        assert_eq!(check_token(&good).as_deref(), Some("the-tunnel"));
        for mode in [0o640, 0o604, 0o644] {
            write(&good, mode);
            let refused = read_token(&path).unwrap_err();
            assert!(matches!(refused, TokenProblem::TooOpen { .. }), "{mode:o}");
            assert!(!refused.to_string().contains(&good));
        }
        for text in [
            "",
            "not a token",
            &token("{}"),
            &token(r#"{"a":"","t":"t","s":"s"}"#),
        ] {
            write(text, 0o600);
            assert!(matches!(read_token(&path), Err(TokenProblem::NotAToken(_))));
        }
        assert!(matches!(
            read_token(folder.path()),
            Err(TokenProblem::NotAFile(_) | TokenProblem::Unreadable { .. })
        ));
    }
}
