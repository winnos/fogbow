use std::io;
use std::path::Path;
use std::sync::Arc;

use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject};
use tokio::net::TcpStream;
use tokio_rustls::{TlsConnector, client::TlsStream};

use crate::{DockerError, TlsFiles};

pub(crate) async fn connect(
    host: &str,
    port: u16,
    files: &TlsFiles,
) -> Result<TlsStream<TcpStream>, DockerError> {
    let connector = TlsConnector::from(Arc::new(client_config(files)?));
    let server = ServerName::try_from(host.to_owned())
        .map_err(|_| DockerError::Invalid("invalid Docker TLS server name".into()))?;
    let socket = TcpStream::connect((host, port))
        .await
        .map_err(DockerError::Connect)?;
    connector
        .connect(server, socket)
        .await
        .map_err(DockerError::Connect)
}

fn client_config(files: &TlsFiles) -> Result<ClientConfig, DockerError> {
    let mut roots = RootCertStore::empty();
    for certificate in certificates(&files.ca, "could not read Docker TLS CA certificates")? {
        roots
            .add(certificate)
            .map_err(|_| invalid_data("invalid Docker TLS CA certificate"))?;
    }
    let chain = certificates(&files.cert, "could not read Docker TLS client certificates")?;
    let key = PrivateKeyDer::from_pem_file(&files.key)
        .map_err(|_| invalid_data("could not read Docker TLS private key"))?;
    ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| invalid_data("could not configure Docker TLS protocols"))?
        .with_root_certificates(roots)
        .with_client_auth_cert(chain, key)
        .map_err(|_| invalid_data("invalid Docker TLS client certificate or key"))
}

fn certificates(
    path: &Path,
    message: &'static str,
) -> Result<Vec<CertificateDer<'static>>, DockerError> {
    let invalid = |_| invalid_data(message);
    let certs = CertificateDer::pem_file_iter(path)
        .map_err(invalid)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(invalid)?;
    if certs.is_empty() {
        Err(invalid_data(message))
    } else {
        Ok(certs)
    }
}

fn invalid_data(message: &'static str) -> DockerError {
    DockerError::Connect(io::Error::new(io::ErrorKind::InvalidData, message))
}
