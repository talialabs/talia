//! A server started as a desktop app starts its own, with `--bootstrap-fd`.
//! Looks at descriptors in `/proc`, which macOS does not have.

#![cfg(target_os = "linux")]

use std::io::Write as _;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use rustix::io::{FdFlags, fcntl_setfd};
use serde_json::json;

use crate::server::{Home, Server, command, is_name};
use crate::sign_in::http;

const TOKEN: &str = "the token of this test run";

pub fn envelope() -> String {
    json!({
        "mode": "desktop",
        "noBrowser": true,
        "port": 3999,
        "host": "127.0.0.1",
        "desktopBootstrapToken": TOKEN,
        "tailscaleServeEnabled": false,
        "tailscaleServePort": 443,
    })
    .to_string()
}

/// Starts a server that inherits `given` and has a login shell that adds to
/// `PATH`, so that the program runs again. The app's token must get in, and
/// neither the server nor the shell may still hold what `given` was.
async fn started_with(home: &Home, given: OwnedFd) {
    let fd = given.as_raw_fd();
    let held = std::fs::read_link(format!("/proc/self/fd/{fd}")).expect("the test can set this up");
    let tools = home.path().join("tools");
    std::fs::create_dir(&tools).expect("the test can set this up");
    let seen = home.path().join("seen");
    let shell = home.path().join("bash");
    let body = format!(
        "#!/bin/sh\nls -l /proc/$$/fd >> \"{}\"\nPATH=\"{}:$PATH\"; export PATH\n\
         exec /bin/sh -c \"$2\"\n",
        seen.display(),
        tools.display()
    );
    std::fs::write(&shell, body).expect("the test can set this up");
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755))
        .expect("the test can set this up");

    // Inherited, as what a parent hands over is.
    fcntl_setfd(&given, FdFlags::empty()).expect("the test can set this up");
    let mut command = command(home);
    command
        .arg(format!("--bootstrap-fd={fd}"))
        .env("SHELL", &shell)
        // Real sign-in: the test session stands in its place.
        .env_remove("TALIA_TEST_SESSION");
    let server = Server::spawn(command).await;
    drop(given);

    let environ =
        std::fs::read(format!("/proc/{}/environ", server.pid())).expect("the test can set this up");
    let environ = String::from_utf8_lossy(&environ);
    let path = environ
        .split('\0')
        .find_map(|entry| entry.strip_prefix("PATH="));
    let first = path.and_then(|path| path.split(':').find(|folder| !is_name(folder)));
    assert_eq!(first, tools.to_str(), "{path:?}");

    let credential = json!({ "credential": TOKEN });
    let answer = http(
        &server,
        "POST /api/auth/browser-session",
        None,
        Some(&credential),
    )
    .await;
    assert_eq!(answer.status, 200, "{}", server.log.text());

    let seen = std::fs::read_to_string(&seen).expect("the test can set this up");
    assert!(seen.contains("->"), "{seen}");
    assert!(
        !seen.contains(held.to_str().expect("the test can set this up")),
        "{seen}"
    );
    let own: Vec<PathBuf> = std::fs::read_dir(format!("/proc/{}/fd", server.pid()))
        .expect("the test can set this up")
        .filter_map(|entry| std::fs::read_link(entry.ok()?.path()).ok())
        .collect();
    assert!(!own.contains(&held), "{own:?}");
    assert!(!server.log.text().contains(TOKEN));
    server.stop().await;
}

/// What Node, and so Electron, hands a child for a `stdio: "pipe"`.
#[tokio::test]
async fn an_app_hands_it_over_on_a_socket() {
    let home = Home::new();
    let (theirs, mut ours) = UnixStream::pair().expect("the test can set this up");
    writeln!(ours, "{}", envelope()).expect("the test can set this up");
    started_with(&home, theirs.into()).await;
}

#[tokio::test]
async fn a_file_is_not_left_for_others_to_read_again() {
    let home = Home::new();
    let file = home.path().join("envelope");
    std::fs::write(&file, envelope()).expect("the test can set this up");
    started_with(
        &home,
        std::fs::File::open(&file)
            .expect("the test can set this up")
            .into(),
    )
    .await;
}
