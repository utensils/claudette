//! The echo of a key, shown in the frame that sent it.
//!
//! A shell answers a key in well under a millisecond, but a frame that draws
//! at once shows the terminal as it was and the echo waits for the next
//! refresh. So the frame waits a moment for the answer. A program that is slow
//! to answer, or does not echo, is not waited for again until it answers in
//! time.

use std::time::{Duration, Instant};

use super::output::Output;

/// Longer than a local shell takes, shorter than a frame can spare.
const LIMIT: Duration = Duration::from_millis(3);
/// Late answers in a row before the wait stops.
const PATIENCE: u8 = 2;

#[derive(Debug, Default)]
pub struct Echo {
    /// The oldest key not answered yet.
    sent: Option<Instant>,
    late: u8,
}

impl Echo {
    /// Keys went out from `at` on. True once there is output to be drawn.
    pub fn sent(&mut self, output: &Output, at: Instant) -> bool {
        if let Some(since) = output.since() {
            // The echo may be in it already, but only what came after the
            // keys says how quick the program is.
            if since >= at {
                self.sent = Some(at);
            }
            return true;
        }
        if self.sent.replace(at).is_some() {
            self.late = self.late.saturating_add(1);
        }
        if self.late >= PATIENCE {
            return false;
        }
        output.wait(LIMIT);
        output.since().is_some()
    }

    /// Before the waiting output is taken.
    pub fn answered(&mut self, output: &Output) {
        let Some(at) = output.since() else { return };
        if let Some(sent) = self.sent.take() {
            let quick = at.saturating_duration_since(sent) <= LIMIT;
            self.late = if quick {
                0
            } else {
                self.late.saturating_add(1)
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::output::{Feed, channel};
    use super::*;

    fn after(feed: &Feed, delay: Duration, act: impl FnOnce()) {
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(delay);
                feed.push(b"x");
            });
            act();
        });
    }

    #[test]
    fn a_quick_echo_is_waited_for() {
        let (feed, output) = channel();
        let mut echo = Echo::default();
        after(&feed, Duration::ZERO, || {
            // The thread may start late on a busy machine: ask until it did.
            while !echo.sent(&output, Instant::now()) && output.since().is_none() {
                echo = Echo::default();
            }
        });
        assert!(output.since().is_some());
        echo.answered(&output);
        assert_eq!(echo.late, 0);
        assert!(echo.sent.is_none());
    }

    #[test]
    fn a_silent_program_is_waited_for_only_twice() {
        let (_feed, output) = channel();
        let mut echo = Echo::default();
        for _ in 0..3 {
            assert!(!echo.sent(&output, Instant::now()));
        }
        let start = Instant::now();
        for _ in 0..100 {
            assert!(!echo.sent(&output, Instant::now()));
        }
        assert!(start.elapsed() < LIMIT * 50);
    }

    #[test]
    fn a_slow_answer_stops_the_wait_and_a_quick_one_resumes_it() {
        let (feed, output) = channel();
        let mut echo = Echo::default();
        for _ in 0..PATIENCE {
            echo.sent = Some(Instant::now() - Duration::from_millis(40));
            feed.push(b"x");
            echo.answered(&output);
            output.take(8);
        }
        assert_eq!(echo.late, PATIENCE);
        echo.sent = Some(Instant::now());
        feed.push(b"x");
        // As close as the clock allows, however busy the machine is.
        echo.sent = output.since();
        echo.answered(&output);
        assert_eq!(echo.late, 0);
    }

    #[test]
    fn an_echo_that_came_at_once_is_drawn() {
        let (feed, output) = channel();
        let mut echo = Echo {
            late: PATIENCE,
            ..Echo::default()
        };
        let at = Instant::now();
        feed.push(b"x");
        assert!(echo.sent(&output, at));
        echo.answered(&output);
        assert_eq!(echo.late, 0, "it was quick");
    }

    #[test]
    fn output_from_before_the_key_says_nothing_about_its_echo() {
        let (feed, output) = channel();
        let mut echo = Echo {
            late: PATIENCE,
            ..Echo::default()
        };
        feed.push(b"flood");
        std::thread::sleep(Duration::from_millis(1));
        assert!(echo.sent(&output, Instant::now()), "drawn all the same");
        echo.answered(&output);
        assert_eq!(echo.late, PATIENCE);
    }
}
