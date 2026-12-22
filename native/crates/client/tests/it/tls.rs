//! `https` servers. The talia server speaks plain HTTP on its own machine; what stands before it
//! (`tailscale serve`) speaks TLS, and so does the front here, with certificates made by the test.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, date_time_ymd,
};
use rustls::pki_types::PrivateKeyDer;
use talia_native_client::connection::State;
use talia_native_client::http::{self, HttpError};
use talia_native_client::{Action, Client, Pairing, Session, Trust};
use talia_native_testing::{Home, Server};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

use crate::{ONE_AT_A_TIME, THREAD, answered, send, until};

struct Certificate {
    /// What a client has to trust.
    root: Vec<u8>,
    server: TlsAcceptor,
}

/// A root and a certificate for `name` signed by it, good from yesterday for a month.
fn certificate(name: &str) -> Certificate {
    let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = date_time_ymd(1970, 1, 1) + since_1970.expect("a time");
    let day = Duration::from_secs(24 * 60 * 60);

    let key = KeyPair::generate().expect("a key");
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("a root");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    (params.not_before, params.not_after) = (now - day, now + day * 30);
    let root = params.self_signed(&key).expect("a root").der().to_vec();
    let issuer = Issuer::new(params, key);

    let key = KeyPair::generate().expect("a key");
    let mut params = CertificateParams::new([name.to_owned()]).expect("a certificate");
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    (params.not_before, params.not_after) = (now - day, now + day * 30);
    let certificate = params.signed_by(&key, &issuer).expect("a certificate");

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.der().clone()],
            PrivateKeyDer::Pkcs8(key.serialize_der().into()),
        )
        .expect("a server");
    Certificate {
        root,
        server: TlsAcceptor::from(Arc::new(config)),
    }
}

/// Takes TLS off and passes the rest to `port`. Counts what a client sent in the clear.
async fn front(tls: TlsAcceptor, port: u16) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let origin = format!("https://{}", listener.local_addr().expect("an address"));
    let heard = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&heard);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (tls, count) = (tls.clone(), Arc::clone(&count));
            tokio::spawn(async move {
                let Ok(mut client) = tls.accept(socket).await else {
                    return;
                };
                let Ok(mut server) = TcpStream::connect(("127.0.0.1", port)).await else {
                    return;
                };
                let mut first = [0; 4096];
                let Ok(length) = client.read(&mut first).await else {
                    return;
                };
                count.fetch_add(length, Ordering::SeqCst);
                if server.write_all(&first[..length]).await.is_ok() {
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                }
            });
        }
    });
    (origin, heard)
}

/// The server's printed link, as the front would show it.
fn link_through(link: &str, front: &str) -> Pairing {
    let mut pairing = Pairing::parse(link).expect("a link");
    pairing.origin = front.to_owned();
    pairing
}

#[tokio::test(flavor = "multi_thread")]
async fn an_https_server_is_paired_and_talked_to() {
    let _one = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let plain = server.pair().await;
    server.create_project(&home, &plain).await;
    server.create_thread(&plain, THREAD, "First thread").await;

    let certificate = certificate("127.0.0.1");
    let trust = Trust::also(certificate.root.clone());
    let (origin, _) = front(certificate.server.clone(), server.port()).await;
    let link = link_through(&server.new_pairing_url(&plain).await, &origin);
    let session = http::pair_trusting(&link, &trust).await.expect("a session");
    assert_eq!(session.origin, origin);
    assert_eq!(session.environment_id, plain.environment_id);

    // The socket is opened over TLS too.
    let mut client = Client::start_trusting(session, trust, || {}).expect("a thread");
    client.act(Action::Open(Some(THREAD.to_owned())));
    until(&mut client, "a connection", |view| {
        matches!(view.connection, State::Connected { .. }) && view.shell.loaded
    })
    .await;
    send(&client, "Is the lamp on?");
    until(&mut client, "an answer", |view| {
        answered(view, "You said: Is the lamp on?")
    })
    .await;
    drop(client);
    server.kill().await;
}

/// The reason why `origin` cannot be reached.
fn unreachable(result: Result<Session, HttpError>) -> String {
    match result {
        Err(HttpError::Unreachable(_, reason)) => reason,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_certificate_that_does_not_hold_gets_nothing() {
    let pairing = |origin: &str| Pairing {
        origin: origin.to_owned(),
        code: "a-made-up-code".to_owned(),
    };
    // Signed by nobody the system knows.
    let stranger = certificate("127.0.0.1");
    let (origin, heard) = front(stranger.server, 9).await;
    let reason = unreachable(http::pair(&pairing(&origin)).await);
    assert!(reason.contains("certificate"), "{reason}");
    // Trusted, but for another name.
    let elsewhere = certificate("elsewhere.example");
    let trust = Trust::also(elsewhere.root);
    let (other, other_heard) = front(elsewhere.server, 9).await;
    let reason = unreachable(http::pair_trusting(&pairing(&other), &trust).await);
    assert!(reason.contains("certificate"), "{reason}");

    // A session's token is not sent either.
    let session = Session {
        origin,
        environment_id: "environment".to_owned(),
        label: "A machine".to_owned(),
        token: "a-made-up-token".to_owned(),
    };
    let mut client = Client::start(session, || {}).expect("a thread");
    let view = until(&mut client, "a failed connection", |view| {
        matches!(view.connection, State::Waiting { .. })
    })
    .await;
    let State::Waiting { reason, .. } = view.connection else {
        unreachable!();
    };
    assert!(reason.contains("certificate"), "{reason}");
    assert!(!reason.contains("a-made-up-token"), "{reason}");
    assert_eq!(heard.load(Ordering::SeqCst), 0);
    assert_eq!(other_heard.load(Ordering::SeqCst), 0);
}
