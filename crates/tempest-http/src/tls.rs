use std::{fs, path::Path, sync::Arc};

use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject};
use sha2::{Digest, Sha256};

use crate::{HttpError, TlsOptions};

pub(crate) struct NativeRoots {
    roots: RootCertStore,
    pub(crate) warning: Option<String>,
}

impl NativeRoots {
    pub(crate) fn load() -> Self {
        let native = rustls_native_certs::load_native_certs();
        let mut roots = RootCertStore::empty();
        let (_, ignored) = roots.add_parsable_certificates(native.certs);
        let errors = native.errors.len();
        let warning = (errors + ignored > 0).then(|| {
            format!(
                "native root loading skipped {ignored} certificates and reported {errors} errors"
            )
        });
        Self { roots, warning }
    }

    pub(crate) fn config(
        &self,
        verify: bool,
        files: &TlsMaterial<'_>,
    ) -> Result<ClientConfig, HttpError> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = self.roots.clone();
        if let Some(ca) = &files.ca {
            for cert in ca.certificates()? {
                roots
                    .add(cert)
                    .map_err(|error| invalid_file(ca.path, error))?;
            }
        }
        let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .map_err(|error| HttpError::TlsConfiguration(error.to_string()))?;
        let builder = if verify {
            builder.with_root_certificates(roots)
        } else {
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(UnverifiedServer(
                    provider.signature_verification_algorithms,
                )))
        };
        let config = match &files.identity {
            None => builder.with_no_client_auth(),
            Some((cert, key)) => builder
                .with_client_auth_cert(
                    cert.certificates()?,
                    PrivateKeyDer::from_pem_slice(&key.bytes)
                        .map_err(|error| invalid_file(key.path, error))?,
                )
                .map_err(|error| HttpError::TlsConfiguration(error.to_string()))?,
        };
        Ok(config)
    }
}

pub(crate) type TlsFingerprint = [Option<[u8; 32]>; 3];

pub(crate) struct TlsMaterial<'a> {
    ca: Option<PemFile<'a>>,
    identity: Option<(PemFile<'a>, PemFile<'a>)>,
}

impl<'a> TlsMaterial<'a> {
    pub(crate) fn load(options: &'a TlsOptions) -> Result<Self, HttpError> {
        let ca = options.ca.as_deref().map(PemFile::load).transpose()?;
        let identity = match (
            options.client_cert.as_deref(),
            options.client_key.as_deref(),
        ) {
            (None, None) => None,
            (Some(cert), Some(key)) => Some((PemFile::load(cert)?, PemFile::load(key)?)),
            _ => {
                return Err(HttpError::TlsConfiguration(
                    "clientCert and clientKey must be configured together".into(),
                ));
            }
        };
        Ok(Self { ca, identity })
    }

    pub(crate) fn fingerprint(&self) -> TlsFingerprint {
        [
            self.ca.as_ref().map(PemFile::fingerprint),
            self.identity.as_ref().map(|(cert, _)| cert.fingerprint()),
            self.identity.as_ref().map(|(_, key)| key.fingerprint()),
        ]
    }
}

struct PemFile<'a> {
    path: &'a Path,
    bytes: Vec<u8>,
}

impl<'a> PemFile<'a> {
    fn load(path: &'a Path) -> Result<Self, HttpError> {
        let bytes = fs::read(path).map_err(|error| invalid_file(path, error))?;
        Ok(Self { path, bytes })
    }

    fn fingerprint(&self) -> [u8; 32] {
        Sha256::digest(&self.bytes).into()
    }

    fn certificates(&self) -> Result<Vec<CertificateDer<'static>>, HttpError> {
        let certs = CertificateDer::pem_slice_iter(&self.bytes)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| invalid_file(self.path, error))?;
        if certs.is_empty() {
            return Err(invalid_file(self.path, "no PEM certificates found"));
        }
        Ok(certs)
    }
}

fn invalid_file(path: &Path, error: impl std::fmt::Display) -> HttpError {
    HttpError::TlsFile {
        path: path.to_owned(),
        message: error.to_string(),
    }
}

#[derive(Debug)]
struct UnverifiedServer(WebPkiSupportedAlgorithms);

impl ServerCertVerifier for UnverifiedServer {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    // Keep proof of possession even when the user disables certificate validation.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}
