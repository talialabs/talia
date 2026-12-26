//! The address that `talia pair --connect` puts into its link.

use talia_connect::{NoAddressNow, open_address};
use talia_tunnel::State;

use crate::apps::{HOST, server};
use crate::service::Linked;

fn address(server: &Linked) -> Result<String, NoAddressNow> {
    open_address(&server.path(""), std::process::id())
}

#[tokio::test]
async fn it_is_there_only_while_the_tunnel_is_open() {
    let mut server = server().await;
    assert!(matches!(address(&server), Err(NoAddressNow::NotLinked)));

    server.app_links().await;
    assert_eq!(address(&server).unwrap(), format!("https://{HOST}"));
    // What another process said, which was killed.
    let another = open_address(&server.path(""), std::process::id() + 1);
    assert!(matches!(another, Err(NoAddressNow::NotOpen(None))));

    server.tunnel_is(State::NoConnection).await;
    server.says("opening").await;
    let closed = address(&server);
    assert!(
        matches!(closed, Err(NoAddressNow::NotOpen(Some(_)))),
        "{closed:?}"
    );
    server.tunnel_is(State::Connected).await;
    server.says("open").await;
    assert!(address(&server).is_ok());

    // Taken out of the account, before the tunnel is closed.
    let link = server.files.link().unwrap().unwrap();
    let revoked = talia_connect::Link {
        revoked: true,
        ..link.clone()
    };
    server.files.set_link(&revoked).unwrap();
    assert!(matches!(address(&server), Err(NoAddressNow::NotLinked)));
    server.files.set_link(&link).unwrap();
    assert!(address(&server).is_ok());

    // As `talia connect unlink` begins.
    std::fs::remove_file(server.path("connect/wanted.json")).unwrap();
    assert!(matches!(address(&server), Err(NoAddressNow::NotLinked)));
    server.stop().await;
}
