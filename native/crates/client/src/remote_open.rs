//! "Open in …" for a server that is not this computer: an editor of this computer opens the folder
//! over SSH, by a link that it registers itself for (the web app's `remoteOpen.ts`, and
//! `buildRemoteOpenUrl` of the contract's `editor.ts`). The link is one argument of the program
//! that the system opens links with; nothing is given to a shell.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::commits::editors;
use crate::ssh::Target;

/// Where an editor's SSH goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub name: String,
    pub username: Option<String>,
}

/// Which computer's editors open a server's folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// The server's own, which the server starts: it is this computer.
    Here,
    /// This computer's, over SSH.
    Over(Host),
    /// Neither: no way to the server's machine by SSH is known.
    Nowhere,
}

/// `here`: the server has this computer's files. `ssh`: how the app reaches a machine that it
/// connects to over SSH. `config`: the server's configuration, null before it is there.
#[must_use]
pub fn reach(here: bool, ssh: Option<&Target>, origin: &str, config: &Value) -> Reach {
    if here || config.is_null() {
        return Reach::Here;
    }
    if let Some(target) = ssh.filter(|target| !target.alias.is_empty()) {
        return Reach::Over(alias(target));
    }
    // A scene's or a test's server has no address.
    if origin.is_empty() || crate::first_run::loopback(origin) {
        return Reach::Here;
    }
    advertised(config).map_or(Reach::Nowhere, Reach::Over)
}

/// The host and the user that an SSH machine's alias stands for.
fn alias(target: &Target) -> Host {
    let (before, name) = match target.alias.rsplit_once('@') {
        Some((before, name)) => (Some(before), name),
        None => (None, target.alias.as_str()),
    };
    let username = target.username.as_deref().map(str::trim);
    Host {
        name: name.to_owned(),
        username: username
            .filter(|user| !user.is_empty())
            .or(before)
            .map(str::to_owned),
    }
}

/// The first address that the server says it can be reached at (`remoteOpenTargets`).
fn advertised(config: &Value) -> Option<Host> {
    let first = &config["remoteOpenTargets"][0];
    Some(Host {
        name: first["host"]
            .as_str()
            .filter(|host| !host.is_empty())?
            .to_owned(),
        username: first["username"].as_str().map(str::to_owned),
    })
}

/// The JetBrains IDEs by their product codes.
const JETBRAINS: [(&str, &str); 12] = [
    ("idea", "IU"),
    ("aqua", "QA"),
    ("clion", "CL"),
    ("datagrip", "DB"),
    ("dataspell", "DS"),
    ("goland", "GO"),
    ("phpstorm", "PS"),
    ("pycharm", "PY"),
    ("rider", "RD"),
    ("rubymine", "RM"),
    ("rustrover", "RR"),
    ("webstorm", "WS"),
];

/// The editors that can open over SSH, with the programs they are found by.
const REMOTE: [(&str, &[&str]); 5] = [
    ("cursor", &["cursor"]),
    ("vscode", &["code"]),
    ("vscode-insiders", &["code-insiders"]),
    ("vscodium", &["codium"]),
    ("zed", &["zed", "zeditor"]),
];

/// A name that an editor's `ssh` cannot take for an option or split: the web app asks nothing of
/// it, and it comes from a setting or from the server.
fn safe(name: &str) -> bool {
    let odd = |c: char| c.is_whitespace() || c.is_control();
    !name.is_empty() && !name.starts_with('-') && !name.chars().any(odd) && !encoded(name)
}

/// VS Code's SSH extensions decode a destination once more before `ssh` gets it: `\x2d` is a
/// dash, and one that is the hex of a JSON object is that object.
fn encoded(name: &str) -> bool {
    let hex = |pair: &[u8]| pair.iter().all(u8::is_ascii_hexdigit);
    let escape = name.as_bytes().windows(4).any(|four| {
        let (start, digits) = four.split_at(2);
        start.eq_ignore_ascii_case(b"\\x") && hex(digits)
    });
    // As Node reads hex: pair by pair, up to the first that is none.
    let mut read = name.as_bytes().as_chunks::<2>().0.iter().map_while(|pair| {
        let digits = std::str::from_utf8(pair).ok().filter(|_| hex(pair))?;
        u8::from_str_radix(digits, 16).ok()
    });
    escape || read.find(|byte| !b" \t\r\n".contains(byte)) == Some(b'{')
}

/// The link that has `editor` open `path` on `host`. None where the editor cannot do that, or a
/// name is one that must not be given to `ssh`.
#[must_use]
pub fn url(editor: &str, host: &Host, path: &str, is_file: bool) -> Option<String> {
    let username = host.username.as_deref();
    if !safe(&host.name) || username.is_some_and(|user| !safe(user)) {
        return None;
    }
    let slashes = path.replace('\\', "/");
    if let Some((_, code)) = JETBRAINS.iter().find(|(id, _)| *id == editor) {
        let mut query = format!(
            "h={}&launchIde=true&ideHint={code}&projectHint={}",
            form(&host.name),
            form(&slashes)
        );
        if let Some(user) = username {
            let _ = write!(query, "&u={}", form(user));
        }
        return Some(format!("jetbrains://gateway/ssh/environment?{query}"));
    }
    if !REMOTE.iter().any(|(id, _)| *id == editor) {
        return None;
    }
    let rooted = if slashes.starts_with('/') {
        slashes
    } else {
        format!("/{slashes}")
    };
    let segments = |path: &str| {
        let all: Vec<String> = path.split('/').map(component).collect();
        all.join("/")
    };
    if editor == "zed" {
        // Zed roots paths on the system drive, so the drive is left out.
        let system = ["C:\\", "C:/", "c:\\", "c:/"];
        let zed = if system.iter().any(|drive| path.starts_with(drive)) {
            rooted.get(3..).unwrap_or_default()
        } else {
            &rooted
        };
        let at = username.map_or_else(String::new, |user| format!("{}@", component(user)));
        let name = component(&host.name);
        return Some(format!("zed://ssh/{at}{name}{}", segments(zed)));
    }
    let plain = match username {
        Some(user) => format!("{user}@{}", host.name),
        None => host.name.clone(),
    };
    // Remote-SSH splits on "+", so a destination with one goes as the hex of a JSON object.
    let destination = if plain.contains('+') {
        let user = username.map_or_else(String::new, |user| format!(",\"user\":{}", json!(user)));
        let object = format!("{{\"hostName\":{}{user}}}", json!(host.name));
        object.bytes().fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
    } else {
        plain
    };
    // A trailing position opens a file; without windowId, a folder takes the last window's place.
    let after = if is_file { ":1:1" } else { "?windowId=_blank" };
    Some(format!(
        "{editor}://vscode-remote/ssh-remote+{}{}{after}",
        component(&destination),
        segments(&rooted)
    ))
}

fn escaped(text: &str, kept: &[u8], space: Option<char>) -> String {
    text.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || kept.contains(&byte) {
            out.push(char::from(byte));
        } else if let Some(space) = space.filter(|_| byte == b' ') {
            out.push(space);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
        out
    })
}

/// `encodeURIComponent`.
fn component(text: &str) -> String {
    escaped(text, b"-_.!~*'()", None)
}

/// As `URLSearchParams` writes a value.
fn form(text: &str) -> String {
    escaped(text, b"*-._", Some('+'))
}

/// The editors of this computer that can open over SSH, as `editors::editors` lists them. VS Code
/// where none is found, since the system may still know its links.
#[must_use]
pub fn installed(path: Option<&OsStr>) -> Vec<(&'static str, &'static str)> {
    let mut folders: Vec<PathBuf> =
        path.map_or_else(Vec::new, |path| std::env::split_paths(path).collect());
    // An app that macOS starts has a short PATH, without the folders the editors' programs are in.
    if cfg!(target_os = "macos") {
        folders.extend(["/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    }
    let found = |program: &&str| {
        folders
            .iter()
            .filter(|folder| folder.is_absolute())
            .any(|folder| runs(&folder.join(program)))
    };
    let jetbrains = JETBRAINS.iter().map(|&(id, _)| (id, found(&id)));
    let others = REMOTE
        .iter()
        .map(|&(id, programs)| (id, programs.iter().any(found)));
    let mut ids: Vec<&str> = (others.chain(jetbrains))
        .filter_map(|(id, found)| found.then_some(id))
        .collect();
    if ids.is_empty() {
        ids.push("vscode");
    }
    editors::editors(&json!({ "availableEditors": ids }))
}

fn runs(file: &std::path::Path) -> bool {
    let Ok(data) = file.metadata() else {
        return false;
    };
    #[cfg(unix)]
    let executable = std::os::unix::fs::PermissionsExt::mode(&data.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let executable = true;
    data.is_file() && executable
}

/// The program that opens a link with what the system has for it, and its arguments.
#[must_use]
pub fn command(url: &str) -> (&'static str, Vec<OsString>) {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    (program, vec![OsString::from(url)])
}
