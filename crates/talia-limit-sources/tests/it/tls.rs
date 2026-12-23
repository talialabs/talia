//! A hub behind a certificate from an authority that nobody here trusts. The
//! certificate is made up (`tests/fixtures/tls.sh`).

use std::sync::Arc;

use anyhow::Result;
use serde_json::json;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

use crate::Started;

#[tokio::test]
#[allow(deprecated, reason = "ring, as the client uses")]
async fn a_certificate_that_is_not_trusted_is_told_of() -> Result<()> {
    let certificate = CertificateDer::from(include_bytes!("../fixtures/tls/leaf.der").to_vec());
    let key = PrivatePkcs8KeyDer::from(include_bytes!("../fixtures/tls/leaf-key.der").to_vec());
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
    assert_eq!(
        started.read().await?[0]["error"],
        "The hub's TLS certificate is not trusted (UNABLE_TO_VERIFY_LEAF_SIGNATURE). If it comes \
         from a private CA, add that CA to the certificates this machine trusts."
    );
    Ok(())
}
