//! Prove outbound rustls (aws-lc-rs) negotiates X25519MLKEM768 against a local peer.

use std::sync::Arc;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::ServerConfig;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

fn hybrid_only_server_config() -> ServerConfig {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768];

    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let cert_der = CertificateDer::from(cert.cert);
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()));

    ServerConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .unwrap()
}

#[tokio::test]
async fn outbound_reqwest_negotiates_x25519mlkem768() {
    suitrun::tls::ensure_crypto_provider();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(hybrid_only_server_config()));

    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut tls = acceptor.accept(tcp).await.expect("TLS accept (hybrid KEX)");
        let mut buf = [0u8; 1024];
        let _ = tls.read(&mut buf).await;
        tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
        tls.shutdown().await.ok();
    });

    let url = format!("https://{addr}/");
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .build()
        .unwrap();
    let res = client.get(&url).send().await.expect("HTTPS GET");
    assert_eq!(res.status(), reqwest::StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "ok");

    server.await.unwrap();
}

#[test]
fn aws_lc_provider_prefers_x25519mlkem768() {
    suitrun::tls::ensure_crypto_provider();
    let provider = rustls::crypto::CryptoProvider::get_default().unwrap();
    let first = provider.kx_groups.first().map(|g| g.name());
    assert_eq!(first, Some(rustls::NamedGroup::X25519MLKEM768));
}
