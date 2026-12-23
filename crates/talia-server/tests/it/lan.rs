//! `--lan`: the server listens on every address and says whom it serves. What
//! it refuses is checked beside the listener: a test has no public address to
//! come from.

use std::process::Stdio;

use tokio::io::{AsyncBufReadExt as _, BufReader};

use crate::commands::talia;
use crate::server::{Home, PATIENCE, Server, command};
use crate::sign_in::http;

#[tokio::test]
async fn lan_listens_everywhere_and_serves_this_machine() {
    let home = Home::new();
    let mut command = command(&home);
    // A test session lets anybody in, so it is refused off loopback.
    command
        .env_remove("TALIA_TEST_SESSION")
        .arg("--lan")
        .stdout(Stdio::piped());
    let mut server = Server::spawn(command).await;
    let mut lines = BufReader::new(server.take_stdout()).lines();
    let said = async {
        while let Some(line) = lines.next_line().await.expect("text") {
            if line.contains("connections from elsewhere are closed") {
                return;
            }
        }
        panic!("the server does not say whom it serves");
    };
    tokio::time::timeout(PATIENCE, said).await.expect("in time");
    let answer = http(&server, "GET /.well-known/t3/environment", None, None).await;
    assert_eq!(answer.status, 200, "{}", answer.head);
    // A phone is told an address it can use, not the one that is listened on.
    let paired = talia(&home, &["pair"]).await;
    assert_eq!(paired.code, 0, "{}", paired.stderr);
    let url = paired
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("Pairing URL: "))
        .unwrap_or_else(|| panic!("{}", paired.stdout));
    assert!(
        url.contains("/pair#token=") && !url.contains("0.0.0.0"),
        "{url}"
    );
    let state = std::fs::read_to_string(home.state_dir().join("server-runtime.json")).unwrap();
    let published = r#""host":"0.0.0.0","privateNetworkOnly":true"#;
    assert!(state.contains(published), "{state}");
    // `--lan` reaches the config, which then asks whether this is a cloud
    // machine: its private network is not to be offered.
    let looked = |line: &str| {
        line.contains("cloud machine's metadata service")
            .then_some(())
    };
    let looked = tokio::time::timeout(PATIENCE, server.log.wait(looked)).await;
    assert_eq!(looked.expect("in time"), Some(()), "{}", server.log.text());
    server.signal(rustix::process::Signal::TERM);
    assert_eq!(server.exit_code().await, Some(0));
}
