//! `https` servers. The talia server speaks plain HTTP on its own machine; what stands before it
//! (`tailscale serve`) speaks TLS, and so does the front here, with certificates made by the test.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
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

type Heard = Arc<Mutex<Vec<String>>>;

pub(crate) struct Certificate {
    /// What a client has to trust.
    pub(crate) root: Vec<u8>,
    pub(crate) server: TlsAcceptor,
}

/// A root and a certificate for `name` signed by it, good from yesterday for a month.
pub(crate) fn certificate(name: &str) -> Certificate {
    certificate_of(name, 30)
}

/// The same, but the certificate for `name` stops being good after so many days from now.
#[expect(deprecated, reason = "ring has no post-quantum algorithms")]
fn certificate_of(name: &str, days: i32) -> Certificate {
    let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = date_time_ymd(1970, 1, 1) + since_1970.expect("a time");
    let day = Duration::from_secs(24 * 60 * 60);

    let key = KeyPair::generate().expect("a key");
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("a root");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    // Each root its own name: two of one name would be taken for one with a wrong signature.
    static ROOTS: AtomicUsize = AtomicUsize::new(0);
    let number = ROOTS.fetch_add(1, Ordering::Relaxed);
    let own = format!("test root {number}");
    params.distinguished_name.push(DnType::CommonName, own);
    (params.not_before, params.not_after) = (now - day * 10, now + day * 30);
    let root = params.self_signed(&key).expect("a root").der().to_vec();
    let issuer = Issuer::new(params, key);

    let key = KeyPair::generate().expect("a key");
    let mut params = CertificateParams::new([name.to_owned()]).expect("a certificate");
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let until = if days < 0 {
        now - day * days.unsigned_abs()
    } else {
        now + day * days.unsigned_abs()
    };
    (params.not_before, params.not_after) = (now - day * 10, until);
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

/// Takes TLS off and passes the rest to `port`. Records the first of what each client sent, in the
/// clear.
async fn front(tls: TlsAcceptor, port: u16) -> (String, Heard) {
    front_changing(tls.clone(), tls, port).await
}

/// [`front`] with another certificate from the second connection on.
async fn front_changing(first: TlsAcceptor, then: TlsAcceptor, port: u16) -> (String, Heard) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let origin = format!("https://{}", listener.local_addr().expect("an address"));
    let heard = Heard::default();
    let record = Arc::clone(&heard);
    tokio::spawn(async move {
        let mut tls = first;
        while let Ok((socket, _)) = listener.accept().await {
            let (acceptor, record) = (tls.clone(), Arc::clone(&record));
            tls = then.clone();
            tokio::spawn(async move {
                let Ok(mut client) = acceptor.accept(socket).await else {
                    return;
                };
                let Ok(mut server) = TcpStream::connect(("127.0.0.1", port)).await else {
                    return;
                };
                let mut bytes = [0; 4096];
                let Ok(length) = client.read(&mut bytes).await else {
                    return;
                };
                let text = String::from_utf8_lossy(&bytes[..length]).into_owned();
                record.lock().expect("what was heard").push(text);
                if server.write_all(&bytes[..length]).await.is_ok() {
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
    assert!(reason.contains("signed by nobody"), "{reason}");
    // Trusted, but for another name.
    let elsewhere = certificate("elsewhere.example");
    let trust = Trust::also(elsewhere.root);
    let (other, other_heard) = front(elsewhere.server, 9).await;
    let reason = unreachable(http::pair_trusting(&pairing(&other), &trust).await);
    assert!(reason.contains("another name"), "{reason}");
    // Trusted and for this name, but over.
    let old = certificate_of("127.0.0.1", -1);
    let trust = Trust::also(old.root);
    let (late, late_heard) = front(old.server, 9).await;
    let reason = unreachable(http::pair_trusting(&pairing(&late), &trust).await);
    assert!(reason.contains("has expired"), "{reason}");
    // No TLS at all behind an https address.
    let bare = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let plain = format!("https://{}", bare.local_addr().expect("an address"));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = bare.accept().await {
            let _ = socket.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
            let _ = socket.read(&mut [0; 4096]).await;
        }
    });
    let reason = unreachable(http::pair(&pairing(&plain)).await);
    assert!(reason.contains("does not speak TLS"), "{reason}");

    // A session's token is not sent either.
    let session = Session {
        origin,
        environment_id: "environment".to_owned(),
        label: "A machine".to_owned(),
        token: "a-made-up-token".into(),
    };
    let mut client = Client::start(session, || {}).expect("a thread");
    let view = until(&mut client, "a failed connection", |view| {
        matches!(view.connection, State::Waiting { .. })
    })
    .await;
    let State::Waiting { reason, .. } = view.connection else {
        unreachable!();
    };
    assert!(reason.words.contains("certificate"), "{reason}");
    assert!(!reason.words.contains("a-made-up-token"), "{reason}");
    for heard in [heard, other_heard, late_heard] {
        assert_eq!(*heard.lock().expect("what was heard"), Vec::<String>::new());
    }
}

/// The server is asked who it is and given the token on one connection. A certificate that is
/// another on the next one gets nothing.
#[tokio::test(flavor = "multi_thread")]
async fn the_socket_goes_over_the_connection_that_was_checked() {
    let _one = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let plain = server.pair().await;
    let good = certificate("127.0.0.1");
    let trust = Trust::also(good.root);
    let stranger = certificate("127.0.0.1").server;
    let (origin, heard) = front_changing(good.server, stranger, server.port()).await;
    let session = Session { origin, ..plain };
    let mut client =
        Client::start_trusting(session.clone(), trust.clone(), || {}).expect("a thread");
    until(&mut client, "a connection", |view| {
        matches!(view.connection, State::Connected { .. })
    })
    .await;
    let asked = |heard: &Heard| heard.lock().expect("what was heard").clone();
    let first = asked(&heard);
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(
        first[0].starts_with("GET /.well-known/t3/environment"),
        "{first:?}"
    );
    drop(client);

    let mut client = Client::start_trusting(session, trust, || {}).expect("a thread");
    let view = until(&mut client, "a failed connection", |view| {
        matches!(view.connection, State::Waiting { .. })
    })
    .await;
    let State::Waiting { reason, .. } = view.connection else {
        unreachable!();
    };
    assert!(
        reason.words.contains("Its certificate is signed by nobody"),
        "{reason}"
    );
    assert_eq!(asked(&heard), first);
    drop(client);
    server.kill().await;
}
