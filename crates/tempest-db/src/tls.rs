use std::sync::Arc;

use rustls::{ClientConfig, RootCertStore};

use crate::Error;

pub(crate) fn client_config(load_roots: bool) -> Result<ClientConfig, Error> {
    let mut roots = RootCertStore::empty();
    if load_roots {
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    }
    Ok(
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| Error::PostgresConnect(None))?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}
