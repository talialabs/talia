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
    let chain = CertificateDer::pem_file_iter(pem)?.collect::<Result<Vec<_>, _>>()?;
    let key = std::fs::read(fixture(&format!("{name}.key.der")))?;
    let config = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, PrivatePkcs8KeyDer::from(key).into())?;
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
    let helped = recorded["helped"].as_array().context("no cases")?;
    assert!(cases.len() > 20 && helped.len() > 3);
    for case in cases.iter().chain(helped) {
        let system = case["system"].as_str();
        let system = match system {
            Some(system) => vec![CertificateDer::from_pem_file(fixture(system))?],
            None => Vec::new(),
        };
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
            let ours = ask(trusting(system.clone(), held()), *port).await?;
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

/// What is wrong with each certificate that is trusted for nothing.
#[test]
fn a_certificate_that_is_trusted_for_nothing_is_named_with_the_reason() {
    for (file, name, why) in [
        ("client-ca.pem", "client-ca", "it is not for servers"),
        (
            "under-dull.pem",
            "under-dull",
            "it is a server's certificate that somebody else signed",
        ),
    ] {
        let extra = read(&fixture(file));
        let said = format!("the certificate of `CN={name}` is not trusted: {why}");
        assert_eq!(extra.refused, [said], "{file}");
        assert!(extra.is_empty(), "{file}");
    }
    // One that cannot be read ends nothing: Node goes on after it.
    let odd = read(&fixture("odd-then-authority.pem"));
    let said = "the certificate of `CN=odd` is not trusted: what it says it is for cannot be read";
    assert_eq!((odd.loaded, odd.failure), (1, None));
    assert_eq!(odd.refused, [said]);
    // Its root may be the system's.
    let mid = read(&fixture("mid.pem"));
    assert_eq!(mid.unrooted, ["CN=mid"]);
    assert!(mid.is_empty() && mid.refused.is_empty());
    // Nothing is wrong with an authority's root and the one between.
    let both = read(&fixture("root-and-mid.pem"));
    assert_eq!((both.loaded, both.refused.len()), (2, 0));
    assert!(both.unrooted.is_empty());
}

#[test]
fn a_broken_key_in_the_file_is_not_told_of() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("key.pem");
    let key = "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg";
    let kind = "PRIVATE KEY";
    // A key on one line with `\n` written out, as it stands in a variable.
    let line = format!("-----BEGIN {kind}-----\\n{key}\\n-----END {kind}-----\n");
    let base64 = format!("-----BEGIN CERTIFICATE-----\n{key}!!\n-----END CERTIFICATE-----\n");
    let open = format!("-----BEGIN CERTIFICATE-----\n{key}\n");
    let unclosed = format!("-----BEGIN {kind} {key}\n");
    for (text, why) in [
        (line, "a PEM block has no end"),
        (unclosed, "a line starts a PEM block and is not one"),
        (base64, "a PEM block is not base64"),
        (open, "a PEM block has no end"),
    ] {
        std::fs::write(&file, text)?;
        let extra = read(&file);
        assert_eq!(extra.failure.as_deref(), Some(why));
        assert!(extra.refused.is_empty());
        // Nothing that is logged holds any of the key, as text or as numbers.
        let said = format!("{extra:?}");
        assert!(
            !said.contains(&key[..8]) && !said.contains("77, 73, 71"),
            "{said}"
        );
    }
    Ok(())
}

#[test]
fn only_a_regular_file_of_a_sensible_size_is_read() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let pipe = folder.path().join("pipe");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status()?;
    anyhow::ensure!(made.success(), "mkfifo: {made}");
    // Reading it would wait for somebody to write.
    assert_eq!(
        read(&pipe).failure.as_deref(),
        Some("it is not a regular file")
    );
    let huge = folder.path().join("huge.pem");
    std::fs::File::create(&huge)?.set_len(8 * 1024 * 1024 + 1)?;
    assert_eq!(
        read(&huge).failure.as_deref(),
        Some("it is larger than 8 MiB")
    );
    Ok(())
}
