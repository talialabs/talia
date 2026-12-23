//! What takes a proxy with a rule of its own: a server that stands for one on
//! the internet.

#![allow(clippy::unwrap_used, reason = "test helpers")]

use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::proxy::{Proxy, Refuses, refused};
use super::{LONGEST_MESSAGE, arguments, page};
use crate::cdp::Encoded;
use crate::chrome::launch::{Launch, launch_with};

/// The loopback address that stands for a public one.
const OUTSIDE: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

/// The newest headless shell of Playwright's cache, as `tests/it` finds it.
fn headless_shell() -> Option<PathBuf> {
    let home =
        || std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache/ms-playwright"));
    let cache = std::env::var_os("PLAYWRIGHT_BROWSERS_PATH")
        .map(PathBuf::from)
        .or_else(home);
    let entries = cache.and_then(|cache| std::fs::read_dir(cache).ok());
    let found = entries.into_iter().flatten().filter_map(|entry| {
        let entry = entry.ok()?;
        let name = entry.file_name().into_string().ok()?;
        let revision: u32 = name
            .strip_prefix("chromium_headless_shell-")?
            .parse()
            .ok()?;
        let binary = ["linux64", "linux"].iter().find_map(|system| {
            let folder = entry.path().join(format!("chrome-headless-shell-{system}"));
            let binary = folder.join("chrome-headless-shell");
            binary.exists().then_some(binary)
        })?;
        Some((revision, binary))
    });
    let found = found.max().map(|(_, binary)| binary);
    let needed = std::env::var_os("TALIA_NEEDS_BROWSER").is_some();
    assert!(
        found.is_some() || !needed,
        "no headless shell in Playwright's cache"
    );
    found
}

/// A server that answers every request with `answer` and counts them.
async fn answering(address: Ipv4Addr, answer: String) -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind((address, 0)).await.unwrap();
    let at = listener.local_addr().unwrap();
    let reached = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&reached);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            let answer = answer.clone();
            tokio::spawn(async move {
                let mut request = [0; 4096];
                let _ = socket.read(&mut request).await;
                let _ = socket.write_all(answer.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (at, reached)
}

/// Loads a page whose picture is on a server outside, which sends the browser
/// on to this machine. Gives how often each was reached.
async fn redirected(executable: PathBuf, refuses: Refuses) -> (usize, usize) {
    let nothing = "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_owned();
    let (local, reached_local) = answering(Ipv4Addr::LOCALHOST, nothing).await;
    let away = format!(
        "HTTP/1.1 302 Found\r\nLocation: http://{local}/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let (outside, reached_outside) = answering(OUTSIDE, away).await;
    let html = format!("<!doctype html><img src='http://{outside}/picture'>");

    let folder = tempfile::tempdir().unwrap();
    let proxy = Proxy::checking(refuses).await.unwrap();
    let asked = Launch {
        executable,
        user_data_dir: folder.path().join("profile"),
        sandbox: false,
        environment: vec![(OsString::from("HOME"), folder.path().into())],
        user_agent: None,
        scopes: Default::default(),
    };
    let mut with = arguments(proxy.port).to_vec();
    // Chrome's own check of a page that asks for this machine would ask for
    // permission here, where "outside" is a loopback address too, and a picture
    // asked for before the browser has noted the page's arrival has it kill the
    // tab (bad message 262), so that the load never ends. Off, the proxy alone
    // is what refuses, which is what this test is about.
    with.insert(1, "--disable-features=LocalNetworkAccessChecks".to_owned());
    let browser = launch_with(&asked, with, LONGEST_MESSAGE).await.unwrap();
    let context = page::context(&browser.connection).await.unwrap();
    let body = Encoded::of(html.as_bytes());
    let mut shown = page::Page::open(&browser.connection, &context, body, 400, 1, "dark")
        .await
        .unwrap();
    // The load waits for the picture, and so for where it was sent on to.
    let loaded = tokio::time::timeout(Duration::from_secs(20), shown.load("")).await;
    loaded.unwrap().unwrap();
    browser.close().await;
    (
        reached_outside.load(Ordering::SeqCst),
        reached_local.load(Ordering::SeqCst),
    )
}

#[tokio::test]
async fn a_redirect_to_this_machine_is_refused() {
    let Some(executable) = headless_shell() else {
        return;
    };
    // With nothing refused the browser gets there, so the next says something.
    let open: Refuses = Arc::new(|_| false);
    let (outside, local) = redirected(executable.clone(), open).await;
    assert!(outside > 0 && local > 0, "{outside} {local}");

    let but_outside: Refuses =
        Arc::new(|address| address != IpAddr::V4(OUTSIDE) && refused(address));
    let (outside, local) = redirected(executable, but_outside).await;
    assert!(outside > 0, "{outside}");
    assert_eq!(local, 0);
}
