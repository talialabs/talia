//! A device host saved on the real server, with the id the app really makes. The `ssh` the server
//! finds is a script that notes how it was called and does nothing.

use serde_json::{Value, json};
use talia_native_client::connection::State;
use talia_native_client::device_settings::{self as hosts, SshHost};
use talia_native_client::{Action, Client, Event};
use talia_native_testing::{Home, PATIENCE, Server, server_path};

use crate::{ONE_AT_A_TIME, event, until};

fn answer(event: Event) -> Result<Value, talia_native_client::Refusal> {
    match event {
        Event::Answered { answer, .. } => answer,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_new_host_is_saved_and_read_back_and_nothing_connects_to_it() {
    use std::os::unix::fs::PermissionsExt as _;

    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let scripted = home.path().join("scripted");
    let asked = home.path().join("ssh-asked");
    std::fs::create_dir_all(&scripted).expect("a folder");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\nexit 255\n",
        asked.display()
    );
    std::fs::write(scripted.join("ssh"), script).expect("a script");
    let may_run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(scripted.join("ssh"), may_run).expect("to run");
    let mut path = scripted.into_os_string();
    path.push(":");
    path.push(server_path(&home));
    let path = path.into_string().expect("text");

    let server = Server::start_with(&home, 0, &[("PATH", &path)]).await;
    let session = server.pair().await;
    let mut client = Client::start(session, || {}).expect("a thread");

    // Before there is a connection nothing is sent.
    until(&mut client, "the connection", |view| {
        matches!(view.connection, State::Connected { .. })
    })
    .await;

    let id = hosts::host_id(&talia_native_client::new_id("host")).to_owned();
    let host = hosts::written(&id, "Cellar", "me@cellar.invalid", "", "").expect("a host");
    let list = hosts::changed(&[], &host, false, None).expect("a list");
    client.act(Action::Call {
        number: 1,
        call: hosts::save(list),
    });
    let saved = answer(event(&mut client).await).expect("the server takes it");
    let held: Vec<SshHost> = (hosts::listed(&saved).iter())
        .filter_map(SshHost::read)
        .collect();
    assert_eq!(held, [host], "{}", json!(saved["deviceHosts"]));

    // The server asks `ssh -G` whether the target is its own machine, which prints the
    // configuration and opens no connection to the host.
    let asked = tokio::time::timeout(PATIENCE, async {
        loop {
            let log = std::fs::read_to_string(&asked).unwrap_or_default();
            if log.ends_with('\n') {
                return log;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the script was called");
    assert!(
        asked.lines().all(|line| line.contains(" -G -- ")),
        "{asked}"
    );
}
