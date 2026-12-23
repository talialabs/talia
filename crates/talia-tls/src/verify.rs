//! The check of a server's certificate where the person's file adds to the
//! system's roots. The system's go first, by rustls's own verifier; only what
//! they refuse is held against the file.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{WebPkiServerVerifier, verify_server_name};
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, TrustAnchor, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{CertificateError, DigitallySignedStruct, Error, OtherError, SignatureScheme};
use webpki::{EndEntityCert, KeyUsage, VerifiedPath};

use crate::Extra;
use crate::sort::{Own, serves, signs};

#[derive(Debug)]
pub(crate) struct Verifier {
    /// Nothing on a machine without certificates of its own.
    system: Option<Arc<WebPkiServerVerifier>>,
    extra: Extra,
    algorithms: WebPkiSupportedAlgorithms,
}

/// webpki's failure as rustls says it.
fn refusal(error: webpki::Error) -> Error {
    let why = match error {
        webpki::Error::CertExpired { .. } => CertificateError::Expired,
        webpki::Error::CertNotValidYet { .. } => CertificateError::NotValidYet,
        webpki::Error::UnknownIssuer => CertificateError::UnknownIssuer,
        other => CertificateError::Other(OtherError(Arc::new(other))),
    };
    why.into()
}

fn named(end_entity: &CertificateDer<'_>, name: &ServerName<'_>) -> Result<(), Error> {
    verify_server_name(&ParsedCertificate::try_from(end_entity)?, name)
}

impl Verifier {
    /// What the system says of it: first of what the server sent alone, so that
    /// the file changes nothing for a server that needs no help, and then with
    /// the authorities of the file that a server may have forgotten to send. It
    /// could have sent them itself, so they lend no trust.
    fn by_system(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let unknown = || Error::from(CertificateError::UnknownIssuer);
        let system = self.system.as_ref().ok_or_else(unknown)?;
        let ask = |way: &[CertificateDer<'_>]| {
            system.verify_server_cert(end_entity, way, name, ocsp_response, now)
        };
        let alone = ask(intermediates);
        if self.extra.between.is_empty() || alone.as_ref().err() != Some(&unknown()) {
            return alone;
        }
        let between = self.extra.between.iter();
        let way: Vec<_> = intermediates.iter().chain(between).cloned().collect();
        ask(&way)
    }

    pub(crate) fn new(
        system: Option<Arc<WebPkiServerVerifier>>,
        extra: Extra,
        algorithms: WebPkiSupportedAlgorithms,
    ) -> Self {
        Self {
            system,
            extra,
            algorithms,
        }
    }

    /// The server shows a certificate that is itself in the file. That it has
    /// the certificate's key is what the handshake's signature proves.
    fn listed(
        own: &Own,
        end_entity: &CertificateDer<'_>,
        name: &ServerName<'_>,
        now: UnixTime,
    ) -> Result<(), Error> {
        EndEntityCert::try_from(end_entity).map_err(refusal)?;
        own.validity.check(now)?;
        named(end_entity, name)
    }

    /// An authority of the file signed it, directly or through others.
    fn issued(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        now: UnixTime,
    ) -> Result<(), Error> {
        let anchors: Vec<TrustAnchor<'_>> = self
            .extra
            .issuers
            .iter()
            .filter(|issuer| issuer.validity.check(now).is_ok())
            .map(|issuer| issuer.anchor.clone())
            .collect();
        if anchors.is_empty() {
            return Err(CertificateError::UnknownIssuer.into());
        }
        let entity = EndEntityCert::try_from(end_entity).map_err(refusal)?;
        let way: Vec<CertificateDer<'_>> = intermediates
            .iter()
            .chain(&self.extra.between)
            .cloned()
            .collect();
        let limits = |path: &VerifiedPath<'_>| self.within_limits(path, now);
        entity
            .verify_for_usage(
                self.algorithms.all,
                &anchors,
                &way,
                now,
                KeyUsage::server_auth(),
                None,
                Some(&limits),
            )
            .map_err(refusal)?;
        if !serves(end_entity) {
            return Err(CertificateError::InvalidPurpose.into());
        }
        named(end_entity, name)
    }

    /// What webpki does not ask of the way it found.
    fn within_limits(&self, path: &VerifiedPath<'_>, now: UnixTime) -> Result<(), webpki::Error> {
        let mut below = 0;
        for intermediate in path.intermediate_certificates() {
            if !signs(&intermediate.der()) {
                return Err(webpki::Error::UnknownIssuer);
            }
            below += 1;
        }
        let root = path.anchor();
        let too_long = self
            .extra
            .issuers
            .iter()
            .filter(|issuer| {
                issuer.anchor.subject == root.subject
                    && issuer.anchor.subject_public_key_info == root.subject_public_key_info
                    && issuer.validity.check(now).is_ok()
            })
            .any(|issuer| issuer.most_below.is_some_and(|most| below > most));
        if too_long {
            return Err(webpki::Error::PathLenConstraintViolated);
        }
        Ok(())
    }
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let verified = self.by_system(end_entity, intermediates, server_name, ocsp_response, now);
        let by_system = match verified {
            Ok(verified) => return Ok(verified),
            Err(error) => error,
        };
        let own = self.extra.own.iter();
        let verified = match own.into_iter().find(|own| own.certificate == *end_entity) {
            Some(own) => Self::listed(own, end_entity, server_name, now),
            None => self.issued(end_entity, intermediates, server_name, now),
        };
        match verified {
            Ok(()) => Ok(ServerCertVerified::assertion()),
            // The file says nothing of it, so the system's word stands.
            Err(Error::InvalidCertificate(CertificateError::UnknownIssuer)) => Err(by_system),
            Err(error) => Err(error),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}
