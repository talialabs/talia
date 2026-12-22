//! A release server, and the archives it serves.

use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::json;
use sha2::{Digest as _, Sha512};
use talia_antigravity::managed::{ARCH, PLATFORM};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

/// What `agy` of `version` answers to `initialize`, from a shell.
fn program(version: &str) -> String {
    let result = json!({
        "protocolVersion": 1,
        "agentCapabilities": {
            "loadSession": true,
            "sessionCapabilities": {"resume": {}},
            "auth": {"logout": {}},
        },
        "agentInfo": {"name": "Antigravity ACP Server", "version": version},
        "authMethods": [{"id": "oauth-personal", "name": "Continue with Google"}],
    });
    format!(
        // Like the real one, it is only for clients that hear its notices.
        "#!/bin/sh\nread -r line\ncase \"$line\" in *'\"notices\"'*) ;; *) exit 1 ;; esac\nid=$(printf '%s' \"$line\" | sed -n 's/.*\"id\":\\([^,}}]*\\).*/\\1/p')\n\
         printf '{{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":%s}}\\n' \"$id\" '{result}'\n\
         exec cat >/dev/null\n"
    )
}

/// A `.tar.gz` that holds `antigravity` and nothing else.
fn archive(version: &str) -> Vec<u8> {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("antigravity");
    std::fs::write(&file, program(version)).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    let packed = Command::new("tar")
        .args(["-czf", "-", "-C"])
        .arg(folder.path())
        .arg("antigravity")
        .output()
        .unwrap();
    assert!(packed.status.success(), "{packed:?}");
    packed.stdout
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What there is to be had.
#[derive(Clone)]
pub struct Release {
    pub version: String,
    pub archive: Vec<u8>,
    /// What the manifest says of it.
    pub sha512: String,
    /// The download stops in the middle and stays open.
    pub stalls: bool,
}

impl Release {
    pub fn new(version: &str) -> Self {
        let archive = archive(version);
        let sha512 = hex(&Sha512::digest(&archive));
        Self {
            version: version.to_owned(),
            archive,
            sha512,
            stalls: false,
        }
    }

    /// The name of its folder once installed.
    pub fn id(&self) -> String {
        self.sha512[..64].to_owned()
    }
}

pub struct Releases {
    pub base: String,
    release: Arc<Mutex<Release>>,
    stop: CancellationToken,
}

impl Drop for Releases {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

fn manifest(base: &str, release: &Release) -> String {
    let (os, folder) = match PLATFORM {
        "darwin" => ("mac", "darwin"),
        _ => ("linux", "linux"),
    };
    let (cpu, machine) = match ARCH {
        "x64" => ("x64", "x64"),
        _ => ("arm64", "arm"),
    };
    let version = &release.version;
    json!({
        "version": version,
        "url": format!("{base}antigravity-cli/{version}-42/{folder}-{machine}/cli_{os}_{cpu}.tar.gz"),
        "sha512": release.sha512,
    })
    .to_string()
}

async fn answer(mut client: TcpStream, base: &str, release: Release, stop: CancellationToken) {
    let mut request = Vec::new();
    let mut chunk = [0; 1024];
    while !request.windows(4).any(|it| it == b"\r\n\r\n") {
        match client.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => request.extend_from_slice(&chunk[..read]),
        }
    }
    let request = String::from_utf8_lossy(&request);
    let path = request.split(' ').nth(1).unwrap_or_default();
    let body = if path.starts_with("/manifests/") {
        manifest(base, &release).into_bytes()
    } else {
        release.archive.clone()
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    let stalls = release.stalls && !path.starts_with("/manifests/");
    let sent = if stalls { body.len() / 2 } else { body.len() };
    if client.write_all(head.as_bytes()).await.is_err()
        || client.write_all(&body[..sent]).await.is_err()
    {
        return;
    }
    if stalls {
        stop.cancelled().await;
    }
    let _ = client.shutdown().await;
}

impl Releases {
    pub async fn serve(release: Release) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let release = Arc::new(Mutex::new(release));
        let stop = CancellationToken::new();
        let (serves, ends, from) = (Arc::clone(&release), stop.clone(), base.clone());
        tokio::spawn(async move {
            loop {
                let client = tokio::select! {
                    client = listener.accept() => client,
                    () = ends.cancelled() => return,
                };
                let Ok((client, _)) = client else { return };
                let release = serves.lock().unwrap().clone();
                let (base, stop) = (from.clone(), ends.clone());
                tokio::spawn(async move { answer(client, &base, release, stop).await });
            }
        });
        Self {
            base,
            release,
            stop,
        }
    }

    pub fn publish(&self, release: Release) {
        *self.release.lock().unwrap() = release;
    }
}

/// Unlocks what an installation made read-only, so that the folder can go.
pub fn unlock(folder: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let _ = std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700));
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|it| it.is_dir()) {
            unlock(&entry.path());
        }
    }
}
