//! What an installed package relies on: it says what it is, keeps a log, goes
//! on with its own files when the `talia-app` link moves, and keeps a copy of
//! the database it migrates.

// Helpers are not `#[test]` functions, where clippy allows `unwrap`.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Stdio;

use talia_store::{HEAD, Options, StateDir, Store};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::server::{Home, PATIENCE, Server, command, mode};
use crate::sign_in::start;

/// A package as `scripts/package.sh` lays it out, with a page that says `name`.
fn package(folder: &Path, name: &str) -> PathBuf {
    let package = folder.join(name);
    std::fs::create_dir_all(package.join("web")).unwrap();
    std::fs::write(package.join("web/index.html"), name).unwrap();
    std::fs::write(
        package.join("VERSION"),
        format!("talia {name}\nweb app e6cb4d2\n"),
    )
    .unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_talia"), package.join("talia")).unwrap();
    package
}

/// Points `link` at `to`, as `scripts/install` does.
fn switch(link: &Path, to: &Path) {
    let new = link.with_extension("new");
    std::os::unix::fs::symlink(to, &new).unwrap();
    std::fs::rename(new, link).unwrap();
}

async fn page(server: &Server) -> String {
    let host = server.origin.strip_prefix("http://").unwrap();
    let mut socket = TcpStream::connect(host).await.unwrap();
    let request = format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    let read = socket.read_to_string(&mut answer);
    tokio::time::timeout(PATIENCE, read).await.unwrap().unwrap();
    answer.split_once("\r\n\r\n").unwrap().1.to_owned()
}

#[tokio::test]
async fn a_server_stays_with_its_own_build_when_the_link_moves() {
    let home = Home::new();
    let old = package(home.path(), "0000001");
    let new = package(home.path(), "0000002");
    let link = home.path().join("talia-app");
    switch(&link, &old);

    let version = std::process::Command::new(link.join("talia"))
        .arg("--version")
        .env_clear()
        .env(talia_agent_scope::SWITCH, "")
        .output()
        .unwrap();
    assert!(version.status.success(), "{version:?}");
    let said = String::from_utf8(version.stdout).unwrap();
    assert_eq!(said, "talia 0000001\nweb app e6cb4d2\n");

    for named in [None, Some(link.join("web"))] {
        switch(&link, &old);
        let mut run = tokio::process::Command::new(link.join("talia"));
        let made = command(&home);
        let made = made.as_std();
        run.env_clear()
            .args(made.get_args())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (name, value) in made.get_envs() {
            run.env(name, value.unwrap());
        }
        if let Some(named) = named {
            run.arg("--static-dir").arg(named);
        }
        let server = Server::spawn(run).await;
        assert_eq!(page(&server).await, "0000001");
        switch(&link, &new);
        assert_eq!(page(&server).await, "0000001");
        let log = server.log.text();
        assert!(log.contains("talia 0000001, web app e6cb4d2"), "{log}");
        server.stop().await;
    }
}

#[tokio::test]
async fn the_log_file_keeps_the_run_and_not_the_way_in() {
    let home = Home::new();
    let (server, token) = start(&home, "0").await;
    let origin = server.origin.clone();
    server.stop().await;

    let path = home.state_dir().join("logs/talia.log");
    assert_eq!(mode(&path), "600");
    let log = std::fs::read_to_string(path).unwrap();
    for part in [
        "not from a package",
        &format!("listening on {origin}"),
        &format!("ready on {origin}"),
        "stopped",
    ] {
        assert!(log.contains(part), "{part}: {log}");
    }
    assert!(!token.is_empty() && !log.contains(&token), "{log}");
    for part in ["/pair", "pairingUrl:", "Pairing URL:", "\u{1b}["] {
        assert!(!log.contains(part), "{part}: {log}");
    }
}

#[tokio::test]
async fn the_terminal_can_show_more_than_the_file_keeps() {
    let home = Home::new();
    let mut command = command(&home);
    command.arg("--log-level").arg("debug");
    let server = Server::spawn(command).await;
    let mut log = server.log.clone();
    server.stop().await;
    let more = log.wait(|line| line.contains(" DEBUG ").then_some(()));
    assert_eq!(more.await, Some(()), "{}", log.text());
    let file = std::fs::read_to_string(home.state_dir().join("logs/talia.log")).unwrap();
    assert!(
        file.contains("ready on") && !file.contains(" DEBUG "),
        "{file}"
    );
}

#[tokio::test]
async fn the_database_is_copied_before_the_server_migrates_it() {
    let home = Home::new();
    let mut options = Options::new(StateDir::new(home.state_dir()));
    options.migrate_through = HEAD - 1;
    Store::open(options).await.unwrap().close().await;

    let server = Server::start(&home).await;
    let copy = home
        .state_dir()
        .join(format!("statev2.sqlite.before-{HEAD}"));
    assert!(copy.is_file());
    let text = server.log.text();
    assert!(text.contains("Copying the database"), "{text}");
    assert!(text.contains(copy.to_str().unwrap()), "{text}");
    server.stop().await;
    let log = std::fs::read_to_string(home.state_dir().join("logs/talia.log")).unwrap();
    assert!(log.contains("Copying the database"), "{log}");
}
