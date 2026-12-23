//! `--tailscale-serve`: the server publishes itself when it is ready and takes
//! the route down on the way out. The `tailscale` here is the scripted one of
//! talia-tailscale's tests, and its name (`.invalid`) resolves nowhere.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt as _, BufReader};

use crate::server::{Home, PATIENCE, Server, command, path};

const STATUS: &str =
    r#"{"BackendState":"Running","Self":{"DNSName":"desktop.invalid.","CapMap":{"https":null}}}"#;

#[tokio::test]
async fn tailscale_serve_publishes_and_takes_down() {
    let home = Home::new();
    let folder = tempfile::tempdir().expect("a folder");
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../talia-tailscale/tests/it/fake-tailscale.sh");
    symlink(script, folder.path().join("tailscale")).expect("a link");
    fs::write(folder.path().join("status.json"), STATUS).expect("written");
    fs::write(folder.path().join("serve.json"), "{}").expect("written");
    let calls = || fs::read_to_string(folder.path().join("calls")).unwrap_or_default();

    let mut command = command(&home);
    command
        .env_remove("TALIA_TEST_SESSION")
        .env("PATH", format!("{}:{}", folder.path().display(), path()))
        .arg("--tailscale-serve")
        .stdout(Stdio::piped());
    let mut server = Server::spawn(command).await;
    let port = server.origin.rsplit(':').next().expect("a port").to_owned();

    // The way in waits for the start of Serve, and without an https address
    // that answers it names the local one.
    let mut lines = BufReader::new(server.take_stdout()).lines();
    let said = async {
        while let Some(line) = lines.next_line().await.expect("text") {
            if let Some(address) = line.strip_prefix("Connection string: ") {
                return address.to_owned();
            }
        }
        panic!("the server does not say how to get in");
    };
    let address = tokio::time::timeout(PATIENCE, said).await.expect("in time");
    assert_eq!(address, format!("http://127.0.0.1:{port}"));
    let published = format!("serve --bg --https=443 http://127.0.0.1:{port}\n");
    assert!(calls().contains(&published), "{}", calls());

    let route = format!(
        r#"{{"Web":{{"desktop.invalid:443":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:{port}"}}}}}}}}}}"#
    );
    fs::write(folder.path().join("serve.json"), route).expect("written");
    server.signal(rustix::process::Signal::TERM);
    assert_eq!(server.exit_code().await, Some(0), "{}", server.log.text());
    let off = "serve --https=443 --set-path=/ off\n";
    assert!(calls().contains(off), "{}\n{}", calls(), server.log.text());
}
