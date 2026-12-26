//! Whose a session is, for what a client leaves here for longer: a device is
//! known by its key until somebody revokes it, a client without a key only by
//! its session.

use std::time::Duration;

use talia_auth::Owner;

use crate::devices::{changed, gets_in, revoke};
use crate::proofs::Phone;
use crate::support::Server;

const LONGER_THAN_A_SESSION: Duration = Duration::from_secs(60 * 60 * 24 * 60);

async fn owner(server: &Server, session: &str) -> Option<Owner> {
    server.owners.owner(session).await.unwrap()
}

async fn is_gone(server: &Server, owner: &Owner) -> bool {
    let gone = server.owners.gone(vec![owner.clone()]).await.unwrap();
    assert!(gone.iter().all(|gone| gone == owner));
    !gone.is_empty()
}

#[tokio::test]
async fn a_device_of_talia_connect_is_known_until_it_is_revoked() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let session = gets_in(&server, &phone, "first").await;
    let device = owner(&server, &session).await.unwrap();
    assert_eq!(device, Owner::Key(phone.thumbprint()));
    // Its session is over in an hour, and it is known all the same.
    server.clock.advance(LONGER_THAN_A_SESSION).await;
    assert_eq!(owner(&server, &session).await, None);
    assert!(!is_gone(&server, &device).await);

    let person = server.sign_in().await;
    let session = gets_in(&server, &phone, "second").await;
    revoke(&server, &person, &session).await;
    assert_eq!(owner(&server, &session).await, None);
    assert!(is_gone(&server, &device).await);
}

#[tokio::test]
async fn a_device_that_nobody_can_revoke_by_name_is_known_while_it_has_a_session() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let session = gets_in(&server, &phone, "first").await;
    let device = owner(&server, &session).await.unwrap();
    // As one that was paired with its key and did not come over Connect.
    let forgotten = server.store.write(|tx| -> Result<_, talia_store::Error> {
        Ok(tx.execute("DELETE FROM auth_connect_devices", [])?)
    });
    assert_eq!(forgotten.await.unwrap(), 1);
    assert!(!is_gone(&server, &device).await);
    server.clock.advance(LONGER_THAN_A_SESSION).await;
    assert!(is_gone(&server, &device).await);
}

#[tokio::test]
async fn a_client_without_a_key_is_its_session() {
    let server = Server::unscripted().await;
    let (person, other) = (server.sign_in().await, server.sign_in().await);
    let client = owner(&server, &other.id).await.unwrap();
    assert_eq!(client, Owner::Session(other.id.clone()));
    assert!(!is_gone(&server, &client).await);
    revoke(&server, &person, &other.id).await;
    assert_eq!(owner(&server, &other.id).await, None);
    assert!(is_gone(&server, &client).await);
    assert!(is_gone(&server, &Owner::Session("nobody".to_owned())).await);
}

#[tokio::test]
async fn an_agent_and_a_linked_server_own_nothing() {
    for subject in ["subject = 'mcp-client'", "subject = 'mcp-approval:auto'"] {
        let server = Server::unscripted().await;
        let session = gets_in(&server, &Phone::new(), "first").await;
        changed(&server, &session, subject).await;
        assert_eq!(owner(&server, &session).await, None, "{subject}");
    }
}
