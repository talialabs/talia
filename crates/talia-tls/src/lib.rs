//! Which certificates a client of talia that leaves this machine trusts.
//!
//! Upstream's server is Node: it trusts what it and the system trust and, added
//! to that, the certificates of the file that `NODE_EXTRA_CA_CERTS` names, which
//! it reads once. talia does the same for every client of its own.
//!
//! The system's certificates are `rustls-native-certs`'s (`SSL_CERT_FILE` and
//! `SSL_CERT_DIR` name others in their place). Nothing here turns a check off: a
//! certificate is trusted through one of those roots, or is itself in the
//! person's file, and in both cases it has to be in date and to name the host.

mod listed;

use std::path::Path;
use std::sync::{Arc, OnceLock};

use rustls::client::WebPkiServerVerifier;
use rustls::crypto::ring;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject as _;
use rustls::{ClientConfig, RootCertStore};

use listed::Listed;

/// The variable Node reads.
pub const VARIABLE: &str = "NODE_EXTRA_CA_CERTS";

/// What a file of extra certificates holds, as Node reads it.
#[derive(Debug, Default)]
pub struct Extra {
    certificates: Vec<CertificateDer<'static>>,
    /// Why not all of the file could be read.
    pub failure: Option<String>,
}

impl Extra {
    pub fn is_empty(&self) -> bool {
        self.certificates.is_empty()
    }
}

/// The certificates of a file in PEM, up to the first that is broken. Text
/// between them, keys and other blocks are passed over.
pub fn read(path: &Path) -> Extra {
    let mut extra = Extra::default();
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            extra.failure = Some(error.to_string());
            return extra;
        }
    };
    for certificate in CertificateDer::pem_slice_iter(&bytes) {
        let failure = match certificate {
            // A certificate is a DER sequence.
            Ok(certificate) if certificate.first() == Some(&0x30) => {
                match RootCertStore::empty().add(certificate.clone()) {
                    Ok(()) => extra.certificates.push(certificate),
                    Err(error) => extra.failure = Some(error.to_string()),
                }
                continue;
            }
            Ok(_) => "a block that is not a certificate".to_owned(),
            Err(error) => error.to_string(),
        };
        extra.failure = Some(failure);
        break;
    }
    extra
}

/// A client's configuration that trusts `system` and `extra`.
#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
pub fn trusting(system: Vec<CertificateDer<'static>>, extra: Extra) -> ClientConfig {
    let provider = Arc::new(ring::default_provider());
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(system);
    roots.add_parsable_certificates(extra.certificates.iter().cloned());
    let roots = Arc::new(roots);
    #[expect(clippy::expect_used, reason = "ring has the default versions")]
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .expect("ring has the default versions");
    if !extra.is_empty() {
        let verifier =
            WebPkiServerVerifier::builder_with_provider(Arc::clone(&roots), provider).build();
        // It only fails without a single root.
        if let Ok(verifier) = verifier {
            let verifier = Arc::new(Listed::new(verifier, extra.certificates));
            let builder = builder.dangerous();
            return builder
                .with_custom_certificate_verifier(verifier)
                .with_no_client_auth();
        }
    }
    builder.with_root_certificates(roots).with_no_client_auth()
}

/// Neither the system nor the person's file names a certificate to trust.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("no certificates to trust were found")]
pub struct NoRoots;

struct Trusted {
    config: ClientConfig,
    any: bool,
}

fn trusted() -> &'static Trusted {
    static TRUSTED: OnceLock<Trusted> = OnceLock::new();
    TRUSTED.get_or_init(|| {
        let system = rustls_native_certs::load_native_certs();
        for error in &system.errors {
            tracing::warn!(%error, "could not read some of the system's certificates");
        }
        let path = std::env::var_os(VARIABLE).filter(|path| !path.is_empty());
        let extra = path.map_or_else(Extra::default, |path| {
            let extra = read(Path::new(&path));
            if let Some(failure) = &extra.failure {
                let path = Path::new(&path).display();
                tracing::warn!("Ignoring extra certs from `{path}`, load failed: {failure}");
            }
            extra
        });
        let any = !system.certs.is_empty() || !extra.is_empty();
        Trusted {
            config: trusting(system.certs, extra),
            any,
        }
    })
}

/// Reads the certificates, so that the process has them as they were when it
/// started.
pub fn load() {
    trusted();
}

/// What every client of the process is built with.
///
/// # Errors
///
/// Where there is nothing at all to trust.
pub fn client_config() -> Result<ClientConfig, NoRoots> {
    let trusted = trusted();
    trusted.any.then(|| trusted.config.clone()).ok_or(NoRoots)
}

/// For a client that also speaks plain HTTP and must do so on a machine
/// without certificates, where `https://` then finds nothing to trust.
pub fn client_config_or_none() -> ClientConfig {
    trusted().config.clone()
}
