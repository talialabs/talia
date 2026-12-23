//! What each certificate of the person's file may do. A root of webpki's is
//! asked nothing about itself, so what OpenSSL would ask of it, and so Node,
//! is asked here. Where the two could differ, talia refuses.

use rustls::pki_types::{CertificateDer, TrustAnchor, UnixTime};
use rustls::{CertificateError, Error};
use webpki::{EndEntityCert, anchor_from_trusted_cert};
use x509_parser::certificate::X509Certificate;
use x509_parser::extensions::{KeyUsage, ParsedExtension};
use x509_parser::prelude::FromDer as _;

/// The dates a certificate holds between, in seconds since 1970.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Validity {
    from: i64,
    until: i64,
}

impl Validity {
    pub(crate) fn check(self, now: UnixTime) -> Result<(), Error> {
        let now = i64::try_from(now.as_secs()).unwrap_or(i64::MAX);
        if now < self.from {
            Err(CertificateError::NotValidYet.into())
        } else if now > self.until {
            Err(CertificateError::Expired.into())
        } else {
            Ok(())
        }
    }
}

/// An authority that signed itself: the only kind that others are trusted for.
#[derive(Debug)]
pub(crate) struct Issuer {
    /// Its name, key and name constraints, as webpki takes a root.
    pub(crate) anchor: TrustAnchor<'static>,
    pub(crate) validity: Validity,
    /// How many authorities may stand between it and a server.
    pub(crate) most_below: Option<usize>,
}

/// A certificate that signed itself and may be a server's: trusted where the
/// server shows exactly this one, and for nothing else.
#[derive(Debug)]
pub(crate) struct Own {
    pub(crate) certificate: CertificateDer<'static>,
    pub(crate) validity: Validity,
}

/// An authority that another one signed. It is no root: it only completes the
/// way to one, of the file or of the system, as one that the server sends does.
#[derive(Debug)]
pub(crate) struct Between {
    pub(crate) certificate: CertificateDer<'static>,
    pub(crate) name: Vec<u8>,
    pub(crate) signed_by: Vec<u8>,
    pub(crate) shown: String,
}

/// What one certificate is, which may be a root and a server's both, as
/// `openssl req -x509` makes them.
#[derive(Debug, Default)]
pub(crate) struct Sorted {
    pub(crate) issuer: Option<Issuer>,
    pub(crate) own: Option<Own>,
    pub(crate) between: Option<Between>,
    /// Its name, for what is said of it.
    pub(crate) shown: String,
    /// Why it is none of the three.
    pub(crate) refused: Option<&'static str>,
    /// The name it has as an authority.
    pub(crate) subject: Vec<u8>,
}

/// An extension talia does not know may limit what a certificate is for.
fn unknown_limit(certificate: &X509Certificate<'_>) -> bool {
    certificate.extensions().iter().any(|extension| {
        extension.critical
            && !matches!(
                extension.parsed_extension(),
                ParsedExtension::BasicConstraints(_)
                    | ParsedExtension::KeyUsage(_)
                    | ParsedExtension::ExtendedKeyUsage(_)
                    | ParsedExtension::SubjectAlternativeName(_)
                    | ParsedExtension::NameConstraints(_)
                    | ParsedExtension::CertificatePolicies(_)
                    | ParsedExtension::SubjectKeyIdentifier(_)
                    | ParsedExtension::AuthorityKeyIdentifier(_)
                    | ParsedExtension::NSCertType(_)
            )
    })
}

/// Netscape's own word for what a certificate is for.
fn not_for_netscapes_servers(certificate: &X509Certificate<'_>) -> bool {
    certificate.extensions().iter().any(|extension| {
        matches!(
            extension.parsed_extension(),
            ParsedExtension::NSCertType(kind) if !kind.ssl_server()
        )
    })
}

fn may_serve(usage: Option<&KeyUsage>) -> bool {
    usage.is_none_or(|usage| {
        usage.digital_signature() || usage.key_encipherment() || usage.key_agreement()
    })
}

fn may_sign(usage: Option<&KeyUsage>) -> bool {
    usage.is_none_or(KeyUsage::key_cert_sign)
}

fn parse(der: &[u8]) -> Option<X509Certificate<'_>> {
    let (rest, certificate) = X509Certificate::from_der(der).ok()?;
    rest.is_empty().then_some(certificate)
}

/// Whether a server's certificate may be used as one, by its key's usage.
pub(crate) fn serves(der: &[u8]) -> bool {
    parse(der).is_some_and(|certificate| {
        let usage = certificate.key_usage();
        usage.is_ok_and(|usage| may_serve(usage.map(|usage| usage.value)))
            && !not_for_netscapes_servers(&certificate)
    })
}

/// Whether an authority on the way may sign certificates.
pub(crate) fn signs(der: &[u8]) -> bool {
    parse(der).is_some_and(|certificate| {
        let usage = certificate.key_usage();
        usage.is_ok_and(|usage| may_sign(usage.map(|usage| usage.value)))
    })
}

/// `None` for what is not a certificate that can be read at all.
pub(crate) fn sort(der: &CertificateDer<'static>) -> Option<Sorted> {
    let certificate = parse(der)?;
    let (Ok(basic), Ok(usage), Ok(purposes)) = (
        certificate.basic_constraints(),
        certificate.key_usage(),
        certificate.extended_key_usage(),
    ) else {
        return Some(Sorted {
            shown: certificate.subject().to_string(),
            refused: Some("what it says it is for cannot be read"),
            ..Sorted::default()
        });
    };
    let usage = usage.map(|usage| usage.value);

    let subject = certificate.subject().as_raw().to_vec();
    let signed_by = certificate.issuer().as_raw().to_vec();
    let self_issued = subject == signed_by;
    let self_signed = self_issued && certificate.verify_signature(None).is_ok();
    let authority = basic.as_ref().is_some_and(|basic| basic.value.ca);
    let for_servers = purposes.is_none_or(|purposes| purposes.value.server_auth);
    let dates = certificate.validity();
    let validity = Validity {
        from: dates.not_before.timestamp(),
        until: dates.not_after.timestamp(),
    };

    let mut sorted = Sorted {
        shown: certificate.subject().to_string(),
        subject: subject.clone(),
        ..Sorted::default()
    };
    let refused = |mut sorted: Sorted, why| {
        sorted.refused = Some(why);
        Some(sorted)
    };
    if unknown_limit(&certificate) {
        return refused(
            sorted,
            "it has a critical extension that talia does not know",
        );
    }
    if !for_servers {
        return refused(sorted, "it is not for servers");
    }

    if self_signed && authority && may_sign(usage) {
        sorted.issuer = anchor_from_trusted_cert(der).ok().map(|anchor| Issuer {
            anchor: anchor.to_owned(),
            validity,
            most_below: basic
                .as_ref()
                .and_then(|basic| basic.value.path_len_constraint)
                .and_then(|most| usize::try_from(most).ok()),
        });
    }
    if self_signed && may_serve(usage) && !not_for_netscapes_servers(&certificate) {
        // One of an old version, which webpki takes from no server.
        sorted.own = EndEntityCert::try_from(der).is_ok().then(|| Own {
            certificate: der.clone(),
            validity,
        });
    }
    if !self_issued && authority && may_sign(usage) {
        sorted.between = Some(Between {
            certificate: der.clone(),
            name: subject,
            signed_by,
            shown: sorted.shown.clone(),
        });
    }
    if sorted.issuer.is_some() || sorted.own.is_some() || sorted.between.is_some() {
        return Some(sorted);
    }
    let why = if self_issued && !self_signed {
        "its signature cannot be verified with its own key"
    } else if !self_issued && !authority {
        "it is a server's certificate that somebody else signed"
    } else if !may_sign(usage) && !may_serve(usage) {
        "its key usage allows neither signing certificates nor serving"
    } else {
        "talia cannot use it"
    };
    refused(sorted, why)
}
