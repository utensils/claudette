//! Keeps this account's device log checked while the control socket is up
//! (§6.6). The client is ready only while its last check passed, so a check
//! that failed for a moment (a lost reply, a busy relay or database) is
//! repeated with backoff on the same socket (#1488). A log that was refused
//! is not asked for again: only a change of it, or a new join, can help.

use std::sync::{Arc, Weak};

use futures_util::FutureExt;
use futures_util::future::BoxFuture;

use super::channels::{ChannelsClient, ChannelsConfig, backoff_delay};
use super::client::{Inner, refresh_own_log_with};
use super::error::{ErrorCode, RelayError};

pub(super) struct OwnLog {
    inner: Arc<Inner>,
    channels: Weak<ChannelsClient>,
    ok: bool,
    failures: Failures,
    /// The next try: waits, then checks.
    retry: Option<BoxFuture<'static, Result<(), RelayError>>>,
}

impl OwnLog {
    pub(super) fn new(inner: Arc<Inner>, channels: Weak<ChannelsClient>) -> Self {
        Self {
            inner,
            channels,
            ok: false,
            failures: Failures::default(),
            retry: None,
        }
    }

    /// Whether the last check passed.
    pub(super) fn ok(&self) -> bool {
        self.ok
    }

    /// The socket went away, or a new one is up: the joins ask again.
    pub(super) fn reset(&mut self) {
        self.ok = false;
        self.failures = Failures::default();
        self.retry = None;
        self.publish(None);
    }

    /// Check now, in place of a retry that is due.
    pub(super) async fn check(&mut self, ch: &ChannelsClient) {
        self.failures = Failures::default();
        self.retry = None;
        let result = refresh_own_log_with(&self.inner, ch).await;
        self.settle(result.map(|_| ()));
    }

    /// Wait for the retry that is due and its outcome; forever if there is
    /// none. Dropping this loses nothing: the next call goes on with it.
    pub(super) async fn retried(&mut self) {
        let Some(retry) = &mut self.retry else {
            return std::future::pending().await;
        };
        let result = retry.await;
        self.retry = None;
        self.settle(result);
    }

    fn settle(&mut self, result: Result<(), RelayError>) {
        let Err(e) = result else {
            self.ok = true;
            self.failures = Failures::default();
            self.publish(None);
            return;
        };
        self.ok = false;
        let delay = self.failures.next_delay(&self.inner.channels_config, &e);
        tracing::warn!(target: "claudette::relay", error = %e, retry_in = ?delay, "own device log check failed");
        self.retry = delay.map(|delay| {
            let inner = Arc::clone(&self.inner);
            let channels = Weak::clone(&self.channels);
            async move {
                tokio::time::sleep(delay).await;
                let ch = channels.upgrade().ok_or(RelayError::Closed)?;
                refresh_own_log_with(&inner, &ch).await.map(|_| ())
            }
            .boxed()
        });
        self.publish(Some(e));
    }

    fn publish(&self, error: Option<RelayError>) {
        self.inner.own_log_error.send_if_modified(|now| {
            let changed = *now != error;
            *now = error;
            changed
        });
    }
}

/// Failed checks in a row, since the last one that was asked for by
/// [`OwnLog::check`].
#[derive(Default)]
struct Failures(u32);

impl Failures {
    /// One more, with `e`: [`retry_delay`] for it.
    fn next_delay(&mut self, cfg: &ChannelsConfig, e: &RelayError) -> Option<std::time::Duration> {
        let delay = retry_delay(cfg, self.0, e);
        self.0 = self.0.saturating_add(1);
        delay
    }
}

/// How long to wait before asking again after `e`, or `None` when the answer
/// would be the same. At least what the relay asked for.
fn retry_delay(cfg: &ChannelsConfig, failures: u32, e: &RelayError) -> Option<std::time::Duration> {
    let asked = match e {
        e if e.is_transport() => None,
        RelayError::Db(_) => None,
        RelayError::Remote(r) => match r.code {
            // A code this version does not know may be the relay's own
            // trouble; the backoff keeps asking cheap.
            ErrorCode::RateLimited | ErrorCode::SlowDown | ErrorCode::Other(_) => r.retry_after,
            _ => return None,
        },
        _ => return None,
    };
    let asked = std::time::Duration::from_secs(asked.unwrap_or(0));
    Some(backoff_delay(cfg, failures).max(asked))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::relay::error::RemoteError;

    #[test]
    fn only_passing_trouble_is_asked_again_and_not_before_the_relay_allows() {
        let cfg = ChannelsConfig::default();
        let delay = |code, retry_after| {
            let e = RelayError::Remote(RemoteError {
                status: None,
                code,
                message: String::new(),
                retry_after,
            });
            retry_delay(&cfg, 0, &e)
        };
        for code in [
            ErrorCode::RateLimited,
            ErrorCode::SlowDown,
            ErrorCode::Other("new".into()),
        ] {
            assert_eq!(delay(code.clone(), Some(90)), Some(Duration::from_secs(90)));
            assert!(delay(code, None).unwrap() <= cfg.backoff_min);
        }
        assert_eq!(delay(ErrorCode::Unauthorized, Some(1)), None);
        assert!(retry_delay(&cfg, 0, &RelayError::Timeout).is_some());
        assert_eq!(retry_delay(&cfg, 0, &RelayError::NotEnrolled), None);
    }

    /// The longest delay doubles with each failure, up to the maximum. The
    /// delays are random up to it: of 300, one is in the upper half.
    #[test]
    fn each_failure_doubles_the_longest_delay_up_to_the_maximum() {
        let cfg = ChannelsConfig::default();
        let mut series: Vec<Failures> = (0..300).map(|_| Failures::default()).collect();
        for seconds in [1, 2, 4, 8, 16, 32, 60, 60, 60] {
            let longest = series
                .iter_mut()
                .map(|f| f.next_delay(&cfg, &RelayError::Timeout).unwrap())
                .max()
                .unwrap();
            let ceiling = Duration::from_secs(seconds);
            assert!(longest <= ceiling, "{longest:?} {ceiling:?}");
            assert!(longest > ceiling / 2, "{longest:?} {ceiling:?}");
        }
    }
}
