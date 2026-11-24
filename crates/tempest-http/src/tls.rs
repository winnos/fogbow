use std::{path::Path, sync::Arc};

use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject};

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

    pub(crate) fn config(&self, options: &TlsOptions) -> Result<ClientConfig, HttpError> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = self.roots.clone();
        if let Some(path) = &options.ca {
            for cert in certificates(path)? {
                roots.add(cert).map_err(|error| invalid_file(path, error))?;
            }
        }
        let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .map_err(|error| HttpError::TlsConfiguration(error.to_string()))?;
        let builder = if options.verify {
            builder.with_root_certificates(roots)
        } else {
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(UnverifiedServer(
                    provider.signature_verification_algorithms,
                )))
        };
        let config = match (&options.client_cert, &options.client_key) {
            (None, None) => builder.with_no_client_auth(),
            (Some(cert), Some(key)) => builder
                .with_client_auth_cert(
                    certificates(cert)?,
                    PrivateKeyDer::from_pem_file(key).map_err(|error| invalid_file(key, error))?,
                )
                .map_err(|error| HttpError::TlsConfiguration(error.to_string()))?,
            _ => {
                return Err(HttpError::TlsConfiguration(
                    "clientCert and clientKey must be configured together".into(),
                ));
            }
        };
        Ok(config)
    }
}

fn certificates(path: &Path) -> Result<Vec<CertificateDer<'static>>, HttpError> {
    let certs = CertificateDer::pem_file_iter(path)
        .and_then(|iter| iter.collect::<Result<Vec<_>, _>>())
        .map_err(|error| invalid_file(path, error))?;
    if certs.is_empty() {
        return Err(invalid_file(path, "no PEM certificates found"));
    }
    Ok(certs)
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
