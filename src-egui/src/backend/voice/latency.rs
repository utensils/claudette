//! One log event per start, on the `claudette::voice` target: how long the
//! microphone took to open after the click, or why it did not.

use std::time::Duration;

use super::engine::Outcome;

pub(super) fn log(provider_id: &str, total: Duration, outcome: &Outcome) {
    let total_ms = total.as_millis() as u64;
    match outcome {
        Outcome::Opened(open) => tracing::info!(
            target: "claudette::voice",
            provider_id,
            total_ms,
            stream_open_ms = open.as_millis() as u64,
            "voice start recording latency"
        ),
        Outcome::Cancelled => tracing::info!(
            target: "claudette::voice",
            provider_id,
            total_ms,
            "voice start cancelled"
        ),
        Outcome::Failed(error) => tracing::error!(
            target: "claudette::voice",
            provider_id,
            total_ms,
            error = %error,
            "voice start recording failed"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);
    impl Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn logged(outcome: Outcome) -> String {
        let lines = Lines::default();
        let writer = lines.clone();
        let subscriber = tracing_subscriber::fmt()
            .compact()
            .with_ansi(false)
            .without_time()
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            log(
                "voice-platform-system",
                Duration::from_millis(312),
                &outcome,
            );
        });
        let bytes = lines.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap().trim().to_owned()
    }

    #[test]
    fn every_start_logs_its_timings_or_its_error() {
        let line = logged(Outcome::Opened(Duration::from_millis(308)));
        assert_eq!(
            line,
            "INFO claudette::voice: voice start recording latency provider_id=\"voice-platform-system\" total_ms=312 stream_open_ms=308"
        );
        let line = logged(Outcome::Failed("Microphone access is off.".into()));
        assert!(line.starts_with("ERROR claudette::voice: "), "{line}");
        assert!(line.ends_with("total_ms=312 error=Microphone access is off."));
        assert!(logged(Outcome::Cancelled).starts_with("INFO claudette::voice: "));
    }
}
