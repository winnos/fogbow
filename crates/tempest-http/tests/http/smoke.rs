use std::sync::Arc;

#[test]
fn quickjs_evaluates_an_expression() {
    let runtime = rquickjs::Runtime::new().unwrap();
    let context = rquickjs::Context::full(&runtime).unwrap();
    assert_eq!(context.with(|ctx| ctx.eval::<i32, _>("6 * 7")).unwrap(), 42);
}

#[test]
fn ring_provider_builds_a_client_config() {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
    assert!(Arc::ptr_eq(config.crypto_provider(), &provider));
}
