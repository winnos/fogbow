use std::{fs, path::Path, sync::Arc};

use hyper::Response;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, CertifiedKey, ExtendedKeyUsagePurpose,
    IsCa, KeyPair, KeyUsagePurpose,
};
use rustls::{RootCertStore, ServerConfig, server::WebPkiClientVerifier};
use rustls_pki_types::PrivatePkcs8KeyDer;
use tempest_http::{HttpClient, HttpError, TlsOptions};
use tempfile::TempDir;

use crate::{
    stream::{collect, request, runtime},
    support::{Server, body, certificate, tls_config},
};

fn pem(dir: &Path, filename: &str, text: String) -> std::path::PathBuf {
    let path = dir.join(filename);
    fs::write(&path, text).unwrap();
    path
}

fn ca() -> CertifiedIssuer<'static, KeyPair> {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages.push(KeyUsagePurpose::KeyCertSign);
    CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap()
}

fn signed(
    issuer: &CertifiedIssuer<'_, KeyPair>,
    host: &str,
    usage: ExtendedKeyUsagePurpose,
) -> CertifiedKey<KeyPair> {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec![host.to_owned()]).unwrap();
    params.extended_key_usages.push(usage);
    CertifiedKey {
        cert: params.signed_by(&key, issuer).unwrap(),
        signing_key: key,
    }
}

fn mutual_tls() -> (Server, TempDir, TlsOptions) {
    let issuer = ca();
    let server_key = signed(&issuer, "127.0.0.1", ExtendedKeyUsagePurpose::ServerAuth);
    let client_key = signed(&issuer, "test-client", ExtendedKeyUsagePurpose::ClientAuth);
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = RootCertStore::empty();
    roots.add(issuer.der().clone()).unwrap();
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots), Arc::clone(&provider))
            .build()
            .unwrap();
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![server_key.cert.der().clone()],
            PrivatePkcs8KeyDer::from(server_key.signing_key.serialize_der()).into(),
        )
        .unwrap();
    let server = Server::start(Some(config), |_| async { Response::new(body("ok")) });
    let dir = TempDir::new().unwrap();
    let options = TlsOptions {
        ca: Some(pem(dir.path(), "ca.pem", issuer.pem())),
        client_cert: Some(pem(dir.path(), "client.pem", client_key.cert.pem())),
        client_key: Some(pem(
            dir.path(),
            "client.key",
            client_key.signing_key.serialize_pem(),
        )),
        ..TlsOptions::default()
    };
    (server, dir, options)
}

#[test]
fn rejects_an_untrusted_server_certificate() {
    runtime(async {
        let key = certificate();
        let server = Server::start(Some(tls_config(&key)), |_| async {
            Response::new(body("ok"))
        });
        let client = HttpClient::new().unwrap();
        assert!(
            matches!(collect(client.send(request(server.url("/")))).await,
            Err(HttpError::Transport(error)) if error.contains("UnknownIssuer"))
        );
    });
}

#[test]
fn trusts_a_server_signed_by_the_custom_ca() {
    runtime(async {
        let issuer = ca();
        let server_key = signed(&issuer, "127.0.0.1", ExtendedKeyUsagePurpose::ServerAuth);
        let server = Server::start(Some(tls_config(&server_key)), |_| async {
            Response::new(body("ok"))
        });
        let client = HttpClient::new().unwrap();
        let dir = TempDir::new().unwrap();
        let mut req = request(server.url("/"));
        req.tls.ca = Some(pem(dir.path(), "ca.pem", issuer.pem()));
        let response = collect(client.send(req)).await.unwrap();
        assert_eq!(response.body, "ok");
        assert!(!response.head.insecure);
    });
}

#[test]
fn reloads_a_rotated_ca_when_the_path_size_and_mtime_match() {
    runtime(async {
        let first = ca();
        let second = ca();
        let first_key = signed(&first, "127.0.0.1", ExtendedKeyUsagePurpose::ServerAuth);
        let second_key = signed(&second, "127.0.0.1", ExtendedKeyUsagePurpose::ServerAuth);
        let first_server = Server::start(Some(tls_config(&first_key)), |_| async {
            Response::new(body("first"))
        });
        let second_server = Server::start(Some(tls_config(&second_key)), |_| async {
            Response::new(body("second"))
        });
        let mut first_pem = first.pem().into_bytes();
        let mut second_pem = second.pem().into_bytes();
        let size = first_pem.len().max(second_pem.len());
        first_pem.resize(size, b'\n');
        second_pem.resize(size, b'\n');
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("ca.pem");
        fs::write(&path, first_pem).unwrap();
        let mtime = fs::metadata(&path).unwrap().modified().unwrap();
        let client = HttpClient::new().unwrap();
        let mut req = request(first_server.url("/"));
        req.tls.ca = Some(path.clone());
        assert_eq!(
            collect(client.send(req.clone())).await.unwrap().body,
            "first"
        );
        fs::write(&path, second_pem).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), mtime);
        req.url = second_server.url("/").parse().unwrap();
        assert_eq!(
            collect(client.send(req.clone())).await.unwrap().body,
            "second"
        );
        fs::remove_file(&path).unwrap();
        assert!(
            matches!(collect(client.send(req)).await, Err(HttpError::TlsFile { path: missing, .. }) if missing == path)
        );
    });
}

#[test]
fn presents_a_client_certificate_when_configured() {
    runtime(async {
        let (server, _dir, tls) = mutual_tls();
        let client = HttpClient::new().unwrap();
        let mut req = request(server.url("/"));
        req.tls = tls;
        assert_eq!(collect(client.send(req)).await.unwrap().body, "ok");
    });
}

#[test]
fn fails_without_the_client_certificate_the_server_requires() {
    runtime(async {
        let (server, _dir, tls) = mutual_tls();
        let client = HttpClient::new().unwrap();
        let mut req = request(server.url("/"));
        req.tls.ca = tls.ca;
        assert!(matches!(
            collect(client.send(req)).await,
            Err(HttpError::Transport(_))
        ));
    });
}

#[test]
fn skipping_verification_connects_and_marks_the_exchange_insecure() {
    runtime(async {
        let server = Server::start(Some(tls_config(&certificate())), |_| async {
            Response::new(body("ok"))
        });
        let client = HttpClient::new().unwrap();
        let mut req = request(server.url("/"));
        req.tls.verify = false;
        let response = collect(client.send(req)).await.unwrap();
        assert!(response.head.insecure);
        assert_eq!(response.body, "ok");
    });
}

#[test]
fn reports_an_unreadable_certificate_file() {
    runtime(async {
        let server = Server::start(Some(tls_config(&certificate())), |_| async {
            Response::new(body("ok"))
        });
        let client = HttpClient::new().unwrap();
        let dir = TempDir::new().unwrap();
        let cert = dir.path().join("missing.pem");
        let mut req = request(server.url("/"));
        req.tls.ca = Some(cert.clone());
        assert!(
            matches!(collect(client.send(req)).await, Err(HttpError::TlsFile { path, .. }) if path == cert)
        );
    });
}

#[test]
fn rejects_a_certificate_for_another_host() {
    runtime(async {
        let issuer = ca();
        let key = signed(
            &issuer,
            "wrong.invalid",
            ExtendedKeyUsagePurpose::ServerAuth,
        );
        let server = Server::start(Some(tls_config(&key)), |_| async {
            Response::new(body("ok"))
        });
        let client = HttpClient::new().unwrap();
        let dir = TempDir::new().unwrap();
        let mut req = request(server.url("/"));
        req.tls.ca = Some(pem(dir.path(), "ca.pem", issuer.pem()));
        let result = collect(client.send(req)).await;
        assert!(matches!(result, Err(HttpError::Transport(error))
            if error.contains("certificate not valid for name")
                && error.contains("127.0.0.1") && error.contains("wrong.invalid")));
    });
}
