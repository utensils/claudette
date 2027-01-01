//! When a refused control socket is only worth a slow retry (§7.2, #1169).
//! Tokens refused for the same reasons (§5.4) count too: without them no
//! socket opens either.
//!
//! Most failures pass: the network, a relay restart, an expired token.
//! A refusal such as `signature_invalid` or `nonce_invalid` can also be
//! transient (every attempt signs a fresh nonce), but when the relay gives
//! the same one time after time a quick retry will not help, and the user
//! has to know instead of watching "Reconnecting" for ever.
//!
//! The client never gives up: a relay whose operator repairs it must get
//! its devices back without anyone touching them, and a host can only
//! learn that a live session's guest was revoked once it is connected
//! (§11.5).

use std::time::Duration;

use rand::Rng;

use super::error::ErrorCode;

/// The same refusal this many times in a row slows the client down.
///
/// With the backoff of §7.1 (1 s doubling to 60 s, full jitter) that is
/// two to three minutes on average and about five at most, which outlasts
/// a relay restart and gives ten fresh nonces a chance.
pub const MAX_SAME_REFUSALS: u32 = 10;

/// Counts consecutive refusals of the socket, or of the tokens for it, with
/// the same code.
#[derive(Debug, Default)]
pub(super) struct Refusals {
    last: Option<ErrorCode>,
    count: u32,
}

impl Refusals {
    /// The relay refused an attempt the client would retry.
    pub(super) fn refused(&mut self, status: u16, code: Option<ErrorCode>) {
        let Some(code) = code.filter(|c| status == 403 && counts(c)) else {
            self.reset();
            return;
        };
        if self.last.as_ref() == Some(&code) {
            self.count = self.count.saturating_add(1);
        } else {
            self.last = Some(code);
            self.count = 1;
        }
    }

    /// The code, once it came [`MAX_SAME_REFUSALS`] times in a row.
    pub(super) fn persistent(&self) -> Option<&ErrorCode> {
        self.last
            .as_ref()
            .filter(|_| self.count >= MAX_SAME_REFUSALS)
    }

    /// The socket opened, or an attempt failed in another way: whatever
    /// refused before may have changed.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Whether `code` says the relay did not accept this device's proof. Only
/// these two: a token failure leads to a refresh, a rate limit passes by
/// itself, and nothing is known about a code from a later relay.
pub(super) fn counts(code: &ErrorCode) -> bool {
    matches!(code, ErrorCode::SignatureInvalid | ErrorCode::NonceInvalid)
}

/// The wait before the next attempt while the relay keeps refusing:
/// `about`, give or take a fifth, so that the devices of a relay that broke
/// for all of them do not come back together.
pub(super) fn slow_delay(about: Duration) -> Duration {
    about.mul_f64(rand::thread_rng().gen_range(0.8..=1.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refuse(r: &mut Refusals, code: &str, times: u32) -> Option<ErrorCode> {
        for _ in 0..times {
            r.refused(403, Some(ErrorCode::parse(code)));
        }
        r.persistent().cloned()
    }

    #[test]
    fn the_same_refusal_is_persistent_at_the_bound_and_not_before() {
        for code in ["signature_invalid", "nonce_invalid"] {
            let mut r = Refusals::default();
            assert_eq!(refuse(&mut r, code, MAX_SAME_REFUSALS - 1), None);
            assert_eq!(refuse(&mut r, code, 1), Some(ErrorCode::parse(code)));
            assert_eq!(refuse(&mut r, code, 1), Some(ErrorCode::parse(code)));
        }
    }

    #[test]
    fn anything_in_between_starts_the_count_again() {
        let almost = MAX_SAME_REFUSALS - 1;
        let mut r = Refusals::default();
        refuse(&mut r, "signature_invalid", almost);
        assert_eq!(refuse(&mut r, "nonce_invalid", 1), None, "another code");
        assert_eq!(refuse(&mut r, "signature_invalid", almost), None);
        r.reset();
        assert_eq!(refuse(&mut r, "signature_invalid", almost), None);
        r.refused(403, None);
        assert_eq!(
            refuse(&mut r, "signature_invalid", almost),
            None,
            "no relay code"
        );
        refuse(&mut r, "signature_invalid", 1);
        assert!(r.persistent().is_some());
        r.reset();
        assert_eq!(r.persistent(), None, "a reset ends the slow retry");
    }

    /// Also the codes this client does not know: a later relay may refuse a
    /// socket for a passing reason.
    #[test]
    fn other_refusals_never_count() {
        for code in [
            "token_invalid",
            "token_expired",
            "token_revoked",
            "rate_limited",
            "slow_down",
            "internal",
            "from_a_later_relay",
        ] {
            let mut r = Refusals::default();
            assert_eq!(refuse(&mut r, code, 100), None, "{code}");
        }
        let mut r = Refusals::default();
        for status in [429, 500, 502, 503] {
            for _ in 0..100 {
                r.refused(status, Some(ErrorCode::NonceInvalid));
                assert_eq!(r.persistent(), None);
            }
        }
    }

    #[test]
    fn the_slow_delay_is_jittered_around_the_interval() {
        let about = Duration::from_secs(900);
        let delays: Vec<_> = (0..200).map(|_| slow_delay(about)).collect();
        for d in &delays {
            assert!((720..=1080).contains(&d.as_secs()), "{d:?}");
        }
        assert!(delays.iter().any(|d| *d != delays[0]));
    }
}
