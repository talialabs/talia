use std::sync::{Arc, Mutex};

use sha2::{Digest as _, Sha256};
use talia_prims::SystemClock;
use talia_tunnel::{Asset, RelayClient, Stage, Status};

use crate::support::Site;

const RELEASE: &str = "#!/bin/sh\necho 'cloudflared version 2026.12.2 (built today)'\n";

async fn client(folder: &std::path::Path, release: &str, sha256: Option<&str>) -> RelayClient {
    let site = Site::open().await;
    site.answers("/release", 200, release);
    let sum = Sha256::digest(release)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let client = RelayClient::new(folder, Arc::new(|_| None), Arc::new(SystemClock::new()));
    client.installing(Some(Asset {
        url: format!("http://{}/release", site.address),
        sha256: sha256.map_or(sum, str::to_owned),
        packed: false,
    }))
}

#[tokio::test]
async fn the_pinned_release_is_installed_once() {
    let folder = tempfile::tempdir().unwrap();
    let client = client(folder.path(), RELEASE, None).await;
    assert_eq!(client.resolve().await, Status::Missing);
    let stages = Mutex::new(Vec::new());
    let report = |stage: Stage| stages.lock().unwrap().push(stage.name());
    let found = client.install(&report).await.unwrap();
    assert!(found.is_pinned());
    assert!(
        found
            .path
            .starts_with(folder.path().join("tools/cloudflared/2026.12.2"))
    );
    let every = [
        "checking",
        "waiting_for_lock",
        "downloading",
        "verifying",
        "installing",
        "validating",
        "activating",
    ];
    assert_eq!(*stages.lock().unwrap(), every);
    assert_eq!(client.resolve().await, Status::Available(found.clone()));
    stages.lock().unwrap().clear();
    assert_eq!(client.install(&report).await.unwrap(), found);
    assert_eq!(*stages.lock().unwrap(), ["checking"]);
}

#[tokio::test]
async fn another_file_than_the_release_is_never_started() {
    let folder = tempfile::tempdir().unwrap();
    let ran = folder.path().join("ran");
    let other = format!("#!/bin/sh\ntouch {}\n", ran.display());
    let client = client(folder.path(), &other, Some(&"0".repeat(64))).await;
    let error = client.install(&|_| {}).await.unwrap_err();
    assert_eq!(error.reason, "invalid_checksum");
    assert_eq!(client.resolve().await, Status::Missing);
    assert!(!ran.exists());
}
