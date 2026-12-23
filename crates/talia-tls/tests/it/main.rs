//! What a client built here trusts, held against what upstream's Node trusts
//! with the same files (`tests/oracle/certificates.sh`).

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use serde_json::Value;
use talia_tls::{Extra, VARIABLE, read, trusting};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::pki_types::pem::PemObject as _;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName};
use tokio_rustls::rustls::{CertificateError, ClientConfig, Error, ServerConfig};
use tokio_rustls::{TlsAcceptor, TlsConnector};

/// Where a child of the variable's test is to connect.
const PORT: &str = "TALIA_TLS_TEST_PORT";

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// A server with the fixture's certificate, which says `ok` to who trusts it.
#[allow(deprecated, reason = "ring, as the clients use")]
async fn serve(name: &str) -> Result<u16> {
    let pem = fixture(&format!("{name}.pem"));
    let certificate = CertificateDer::from_pem_file(pem)?;
    let key = std::fs::read(fixture(&format!("{name}.key.der")))?;
    let config = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![certificate], PrivatePkcs8KeyDer::from(key).into())?;
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            if let Ok(mut socket) = acceptor.accept(socket).await {
                let _ = socket.write_all(b"ok").await;
                let _ = socket.shutdown().await;
            }
        }
    });
    Ok(port)
}

/// `ok`, `name` for a certificate that is for another host, `untrusted` for any
/// other refusal.
async fn ask(config: ClientConfig, port: u16) -> Result<&'static str> {
    let socket = TcpStream::connect(("127.0.0.1", port)).await?;
    let host = ServerName::try_from("127.0.0.1")?;
    let connected = TlsConnector::from(Arc::new(config))
        .connect(host, socket)
        .await;
    let mut socket = match connected {
        Ok(socket) => socket,
        Err(error) => {
            let error = error.get_ref().and_then(|error| error.downcast_ref());
            let why = error.context("not a failure of TLS")?;
            return Ok(match why {
                Error::InvalidCertificate(
                    CertificateError::NotValidForName
                    | CertificateError::NotValidForNameContext { .. },
                ) => "name",
                Error::InvalidCertificate(_) => "untrusted",
                _ => anyhow::bail!("{why}"),
            });
        }
    };
    let mut said = String::new();
    socket.read_to_string(&mut said).await?;
    anyhow::ensure!(said == "ok", "{said}");
    Ok("ok")
}

#[tokio::test]
async fn a_client_trusts_what_upstreams_node_trusts_with_the_same_file() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/node.json"))?;
    let mut servers = Vec::new();
    for name in recorded["cases"][0]["servers"]
        .as_object()
        .context("no servers")?
        .keys()
    {
        servers.push((name.clone(), serve(name).await?));
    }
    let cases = recorded["cases"].as_array().context("no cases")?;
    assert!(cases.len() > 10);
    for case in cases {
        let file = case["file"].as_str();
        let held = || file.map_or_else(Extra::default, |file| read(&fixture(file)));
        assert_eq!(
            held().failure.is_some(),
            case["ignored"] == true,
            "{file:?}: {:?}",
            held().failure
        );
        for (server, port) in &servers {
            let theirs = match case["servers"][server].as_str() {
                Some("ok") => "ok",
                Some("ERR_TLS_CERT_ALTNAME_INVALID") => "name",
                _ => "untrusted",
            };
            let ours = ask(trusting(Vec::new(), held()), *port).await?;
            assert_eq!(ours, theirs, "{file:?}, {server}");
        }
    }
    Ok(())
}

/// The variable is the only thing that differs between the runs of the child.
#[tokio::test]
async fn the_variable_adds_the_files_certificates_to_the_processs_clients() -> Result<()> {
    if let Ok(port) = std::env::var(PORT) {
        let config = talia_tls::client_config_or_none();
        println!("answer: {}", ask(config, port.parse()?).await?);
        return Ok(());
    }
    let host = serve("host").await?;
    let elsewhere = serve("elsewhere").await?;
    let missing = fixture("missing.pem");
    let authority = fixture("ca.pem");
    for (file, port, answer) in [
        (None, host, "untrusted"),
        (Some(&authority), host, "ok"),
        (Some(&authority), elsewhere, "name"),
        (Some(&missing), host, "untrusted"),
    ] {
        let mut child = tokio::process::Command::new(std::env::current_exe()?);
        child
            .args([
                "the_variable_adds_the_files_certificates_to_the_processs_clients",
                "--exact",
                "--nocapture",
            ])
            .env(PORT, port.to_string())
            .env_remove(VARIABLE);
        if let Some(file) = file {
            child.env(VARIABLE, file);
        }
        let said = child.output().await?;
        let said = String::from_utf8_lossy(&said.stdout);
        assert!(
            said.contains(&format!("answer: {answer}")),
            "{file:?}: {said}"
        );
    }
    Ok(())
}
