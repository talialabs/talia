//! A hub behind a certificate that nobody here trusts: from an authority of its
//! own, or signed by itself. Both are made up (`tests/fixtures/tls.sh`).

use std::sync::Arc;

use anyhow::Result;
use serde_json::json;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

use crate::Started;

/// What the settings are told of a hub that shows `certificate`.
#[allow(deprecated, reason = "ring, as the client uses")]
async fn told(certificate: &[u8], key: &[u8]) -> Result<String> {
    let certificate = CertificateDer::from(certificate.to_vec());
    let key = PrivatePkcs8KeyDer::from(key.to_vec());
    let config = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key.into())?;
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("https://{}", listener.local_addr()?);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            // The client ends the handshake.
            let _ = acceptor.accept(socket).await;
        }
    });

    let source = json!({ "kind": "cliproxy", "url": url, "managementKey": "hub-key" });
    let mut started = Started::on(json!({ "hub": source })).await?;
    let error = started.read().await?[0]["error"].take();
    Ok(error.as_str().unwrap_or_default().to_owned())
}

fn untrusted(code: &str) -> String {
    format!(
        "The hub's TLS certificate is not trusted ({code}). If it comes from a private CA, add \
         that CA to NODE_EXTRA_CA_CERTS."
    )
}

#[tokio::test]
async fn a_certificate_that_is_not_trusted_is_told_of() -> Result<()> {
    let leaf = told(
        include_bytes!("../fixtures/tls/leaf.der"),
        include_bytes!("../fixtures/tls/leaf-key.der"),
    )
    .await?;
    assert_eq!(leaf, untrusted("UNABLE_TO_VERIFY_LEAF_SIGNATURE"));
    let own = told(
        include_bytes!("../fixtures/tls/self.der"),
        include_bytes!("../fixtures/tls/self-key.der"),
    )
    .await?;
    assert_eq!(own, untrusted("DEPTH_ZERO_SELF_SIGNED_CERT"));
    Ok(())
}
