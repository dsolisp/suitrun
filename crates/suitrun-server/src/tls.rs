//! Outbound TLS: aws-lc-rs provider (hybrid X25519MLKEM768 by default).

use std::sync::Once;

/// Install the process-wide rustls crypto provider once.
///
/// reqwest is built with `rustls-tls-*-no-provider`, so a provider must be
/// installed before any HTTPS client is built. aws-lc-rs prefers
/// `X25519MLKEM768` when rustls's `prefer-post-quantum` feature is on.
pub fn ensure_crypto_provider() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        rustls::crypto::aws_lc_rs::default_provider()
            .install_default()
            .expect("install aws-lc-rs as the default rustls CryptoProvider");
    });
}
