//! Reconnecting a directly paired server (#1181): WSS to its saved address,
//! the certificate checked against the pin, then the saved session token.

use std::sync::Arc;

use claudette::transport::Transport;
use claudette::transport::ws::WebSocketTransport;

use crate::link::{self, AuthFailure, ConnectError, Connector};
use crate::storage::Secrets;

/// Opens a WSS connection without authenticating, returning it with the
/// server certificate's fingerprint.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait Dialer: Send + Sync + 'static {
    async fn dial(&self, host: &str, port: u16) -> Result<(Arc<dyn Transport>, String), ()>;
}

/// The real network.
pub struct Wss;

#[async_trait::async_trait]
impl Dialer for Wss {
    async fn dial(&self, host: &str, port: u16) -> Result<(Arc<dyn Transport>, String), ()> {
        // No expected fingerprint: `connect`'s mismatch error quotes both
        // fingerprints, so the pin is compared by the caller instead.
        let result = WebSocketTransport::connect(host, port, None)
            .await
            .map_err(|_| ())?;
        Ok((Arc::new(result.transport), result.cert_fingerprint))
    }
}

/// The [`Connector`] of a paired server. Its secrets stay in memory for the
/// life of the supervisor, so a reconnect needs no keychain access.
pub struct DirectConnector {
    pub host: String,
    pub port: u16,
    pub secrets: Secrets,
    pub dialer: Arc<dyn Dialer>,
}

impl DirectConnector {
    pub fn new(host: String, port: u16, secrets: Secrets) -> Self {
        Self {
            host,
            port,
            secrets,
            dialer: Arc::new(Wss),
        }
    }
}

#[async_trait::async_trait]
impl Connector for DirectConnector {
    async fn connect(&self) -> Result<Arc<dyn Transport>, ConnectError> {
        let (transport, fingerprint) = self
            .dialer
            .dial(&self.host, self.port)
            .await
            .map_err(|()| ConnectError::Unreachable)?;
        // Nothing is sent before the pin matches.
        if fingerprint != self.secrets.fingerprint {
            link::close_within(transport.as_ref()).await;
            return Err(ConnectError::Auth(AuthFailure::CertificateChanged));
        }
        link::authenticate_session(transport.as_ref(), &self.secrets.session_token).await?;
        Ok(transport)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::test_support::FakeTransport;

    struct Fixed(Arc<FakeTransport>, &'static str);

    #[async_trait::async_trait]
    impl Dialer for Fixed {
        async fn dial(&self, _h: &str, _p: u16) -> Result<(Arc<dyn Transport>, String), ()> {
            Ok((self.0.clone(), self.1.to_string()))
        }
    }

    fn connector(t: &Arc<FakeTransport>, presented: &'static str) -> DirectConnector {
        DirectConnector {
            host: "mac.local".into(),
            port: 7683,
            secrets: Secrets {
                session_token: "tok".into(),
                fingerprint: "pinned".into(),
            },
            dialer: Arc::new(Fixed(t.clone(), presented)),
        }
    }

    #[tokio::test]
    async fn a_changed_certificate_is_refused_before_the_token_is_sent() {
        let t = FakeTransport::new();
        let result = connector(&t, "someone-else").connect().await;
        assert_eq!(
            result.err(),
            Some(ConnectError::Auth(AuthFailure::CertificateChanged))
        );
        assert_eq!(t.sends.load(Ordering::SeqCst), 0, "token never sent");
        assert_eq!(t.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn the_pinned_certificate_authenticates() {
        let t = FakeTransport::new();
        assert!(connector(&t, "pinned").connect().await.is_ok());
        assert_eq!(t.sends.load(Ordering::SeqCst), 1, "one authenticate");
    }
}
