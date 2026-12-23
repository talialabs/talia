//! Which certificates a client of talia that leaves this machine trusts.
//!
//! Upstream's server is Node: it trusts what it and the system trust and, added
//! to that, the certificates of the file that `NODE_EXTRA_CA_CERTS` names, which
//! it reads once. talia does the same for every client of its own.
//!
//! The system's certificates are `rustls-native-certs`'s (`SSL_CERT_FILE` and
//! `SSL_CERT_DIR` name others in their place), and they decide as before. What
//! they refuse is then held against the person's file, each of whose
//! certificates may only do what it says it is for (`sort.rs`): an authority
//! that signed itself vouches for others, within its dates and limits; a
//! server's certificate that signed itself stands for that server alone. Either
//! way a certificate has to be in date and to name the host.

mod sort;
mod verify;

use std::io::Read as _;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use rustls::client::WebPkiServerVerifier;
use rustls::crypto::ring;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::{self, PemObject as _};
use rustls::{ClientConfig, RootCertStore};

use sort::{Between, Issuer, Own, sort};
use verify::Verifier;

/// The variable Node reads.
pub const VARIABLE: &str = "NODE_EXTRA_CA_CERTS";

/// What a file of extra certificates holds that talia trusts.
#[derive(Debug, Default)]
pub struct Extra {
    issuers: Vec<Issuer>,
    own: Vec<Own>,
    between: Vec<CertificateDer<'static>>,
    /// Why not all of the file could be read.
    pub failure: Option<String>,
    /// The certificates that are trusted for nothing, and why.
    pub refused: Vec<String>,
    /// How many certificates of the file are used.
    pub loaded: usize,
}

impl Extra {
    pub fn is_empty(&self) -> bool {
        self.loaded == 0
    }

    fn refuse(&mut self, shown: &str, why: &str) {
        let said = format!("the certificate of `{shown}` is not trusted: {why}");
        self.refused.push(said);
    }
}

/// A file of certificates is far smaller, and reading must not hang the start.
const MOST_BYTES: u64 = 8 * 1024 * 1024;

fn contents(path: &Path) -> Result<Vec<u8>, String> {
    let about = std::fs::metadata(path).map_err(|error| error.to_string())?;
    // A pipe would be waited for.
    if !about.is_file() {
        return Err("it is not a regular file".to_owned());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MOST_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MOST_BYTES {
        return Err("it is larger than 8 MiB".to_owned());
    }
    Ok(bytes)
}

/// Fixed words: the parser's own can hold a line of the file, which may be a
/// private key.
fn pem_failure(error: &pem::Error) -> &'static str {
    match error {
        pem::Error::MissingSectionEnd { .. } => "a PEM block has no end",
        pem::Error::IllegalSectionStart { .. } => "a line starts a PEM block and is not one",
        pem::Error::Base64Decode(_) => "a PEM block is not base64",
        _ => "it cannot be read as PEM",
    }
}

/// The certificates of a file in PEM, up to the first that is broken. Text
/// between them, keys and other blocks are passed over.
pub fn read(path: &Path) -> Extra {
    let mut extra = Extra::default();
    let bytes = match contents(path) {
        Ok(bytes) => bytes,
        Err(why) => {
            extra.failure = Some(why);
            return extra;
        }
    };
    let mut between: Vec<Between> = Vec::new();
    // The names of the authorities that lead to a root of the file.
    let mut rooted: Vec<Vec<u8>> = Vec::new();
    for certificate in CertificateDer::pem_slice_iter(&bytes) {
        let sorted = match &certificate {
            Ok(certificate) => sort(certificate).ok_or("a block that is not a certificate"),
            Err(error) => Err(pem_failure(error)),
        };
        let sorted = match sorted {
            Ok(sorted) => sorted,
            Err(why) => {
                extra.failure = Some(why.to_owned());
                break;
            }
        };
        if let Some(why) = sorted.refused {
            extra.refuse(&sorted.shown, why);
            continue;
        }
        if sorted.issuer.is_some() || sorted.own.is_some() {
            extra.loaded += 1;
        }
        if sorted.issuer.is_some() {
            rooted.push(sorted.subject.clone());
        }
        extra.issuers.extend(sorted.issuer);
        extra.own.extend(sorted.own);
        between.extend(sorted.between);
    }
    loop {
        let (leading, rest): (Vec<_>, Vec<_>) = between
            .into_iter()
            .partition(|one| rooted.contains(&one.signed_by));
        between = rest;
        if leading.is_empty() {
            break;
        }
        for one in leading {
            rooted.push(one.name);
            extra.between.push(one.certificate);
            extra.loaded += 1;
        }
    }
    for one in between {
        extra.refuse(
            &one.shown,
            "the authority that signed it is not in the file",
        );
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
    let roots = Arc::new(roots);
    #[expect(clippy::expect_used, reason = "ring has the default versions")]
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .expect("ring has the default versions");
    if extra.is_empty() {
        return builder.with_root_certificates(roots).with_no_client_auth();
    }
    let algorithms = provider.signature_verification_algorithms;
    // It only fails without a single root.
    let system = WebPkiServerVerifier::builder_with_provider(roots, provider)
        .build()
        .ok();
    let verifier = Arc::new(Verifier::new(system, extra, algorithms));
    let builder = builder.dangerous();
    builder
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth()
}

/// Neither the system nor the person's file names a certificate to trust.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("no certificates to trust were found")]
pub struct NoRoots;

/// What was made of the file `path`.
fn say(path: &Path, extra: &Extra) {
    let path = path.display();
    if let Some(failure) = &extra.failure {
        tracing::warn!("Ignoring extra certs from `{path}`, load failed: {failure}");
    }
    for refused in &extra.refused {
        tracing::warn!("`{path}`: {refused}");
    }
    if extra.loaded > 0 {
        tracing::info!("loaded {} certificates from `{path}`", extra.loaded);
    } else if extra.failure.is_none() && extra.refused.is_empty() {
        tracing::warn!("`{path}` holds no certificate");
    }
}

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
            let path = Path::new(&path);
            let extra = read(path);
            say(path, &extra);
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
