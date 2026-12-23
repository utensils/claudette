//! Shell output waiting for the UI thread, bounded by bytes.
//!
//! macOS hands a PTY reader a few dozen bytes at a time, so a queue counted
//! in chunks lets only a few kilobytes through per frame. Counting bytes
//! keeps a full frame's worth ready. When the buffer is full the reader
//! waits, which back-pressures the program instead of buffering without
//! bound.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Two frames of the drain budget: enough that the UI never runs dry, small
/// enough that Ctrl+C shows its effect at once.
pub const CAPACITY: usize = 2 * super::DRAIN_BUDGET;

#[derive(Default)]
struct Buffer {
    bytes: Vec<u8>,
    /// When the oldest byte still here arrived.
    since: Option<Instant>,
    eof: bool,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    buffer: Mutex<Buffer>,
    room: Condvar,
    filled: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Buffer> {
        self.buffer.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The UI's half. Dropping it releases a waiting reader.
pub struct Output(Arc<Shared>);

/// The reader thread's half.
pub struct Feed(Arc<Shared>);

pub fn channel() -> (Feed, Output) {
    let shared = Arc::new(Shared::default());
    (Feed(shared.clone()), Output(shared))
}

/// What a push did.
#[derive(Debug, PartialEq, Eq)]
pub enum Pushed {
    /// The buffer was empty: the UI needs waking.
    First,
    /// The UI already has output to collect.
    More,
    /// The session is gone.
    Closed,
}

impl Feed {
    /// Queue `bytes`, waiting while the buffer is full.
    pub fn push(&self, bytes: &[u8]) -> Pushed {
        let mut buffer = self.0.lock();
        while buffer.bytes.len() >= CAPACITY && !buffer.closed {
            buffer = self.0.room.wait(buffer).unwrap_or_else(|e| e.into_inner());
        }
        if buffer.closed {
            return Pushed::Closed;
        }
        let first = buffer.bytes.is_empty();
        buffer.bytes.extend_from_slice(bytes);
        if !first {
            return Pushed::More;
        }
        buffer.since = Some(Instant::now());
        drop(buffer);
        self.0.filled.notify_one();
        Pushed::First
    }

    /// The program closed its side of the terminal.
    pub fn finish(&self) {
        self.0.lock().eof = true;
    }
}

impl Output {
    /// When the oldest waiting byte arrived.
    pub fn since(&self) -> Option<Instant> {
        let buffer = self.0.lock();
        buffer.since.filter(|_| !buffer.bytes.is_empty())
    }

    /// Wait for output, at most `limit`.
    pub fn wait(&self, limit: Duration) {
        let buffer = self.0.lock();
        drop(
            self.0
                .filled
                .wait_timeout_while(buffer, limit, |b| b.bytes.is_empty() && !b.eof),
        );
    }

    /// Up to `budget` bytes, and whether more is waiting.
    pub fn take(&self, budget: usize) -> (Vec<u8>, bool) {
        let mut buffer = self.0.lock();
        let rest = if buffer.bytes.len() > budget {
            buffer.bytes.split_off(budget)
        } else {
            Vec::new()
        };
        let more = !rest.is_empty();
        let out = std::mem::replace(&mut buffer.bytes, rest);
        drop(buffer);
        self.0.room.notify_one();
        (out, more)
    }

    /// A message from the app itself, shown after what is already queued.
    pub fn note(&self, bytes: &[u8]) {
        self.0.lock().bytes.extend_from_slice(bytes);
    }

    /// The program closed the terminal and every byte was taken.
    pub fn finished(&self) -> bool {
        let buffer = self.0.lock();
        buffer.eof && buffer.bytes.is_empty()
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.0.lock().closed = true;
        self.0.room.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_small_reads_fill_one_drain() {
        let (feed, output) = channel();
        assert_eq!(feed.push(b"x"), Pushed::First);
        for _ in 0..4_999 {
            assert_eq!(feed.push(b"x"), Pushed::More);
        }
        assert_eq!(output.take(4_000), (vec![b'x'; 4_000], true));
        assert_eq!(output.take(4_000), (vec![b'x'; 1_000], false));
        assert_eq!(feed.push(b"y"), Pushed::First);
    }

    #[test]
    fn a_full_buffer_holds_the_reader_until_there_is_room() {
        let (feed, output) = channel();
        feed.push(&vec![0; CAPACITY]);
        let reader = std::thread::spawn(move || {
            let pushed = feed.push(b"end");
            feed.finish();
            pushed
        });
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert!(!reader.is_finished());
        assert_eq!(output.take(CAPACITY).0.len(), CAPACITY);
        assert_eq!(reader.join().unwrap(), Pushed::First);
        assert!(!output.finished());
        assert_eq!(output.take(16), (b"end".to_vec(), false));
        assert!(output.finished());
    }

    #[test]
    fn closing_the_session_releases_a_waiting_reader() {
        let (feed, output) = channel();
        feed.push(&vec![0; CAPACITY]);
        let reader = std::thread::spawn(move || feed.push(b"late"));
        std::thread::sleep(std::time::Duration::from_millis(30));
        drop(output);
        assert_eq!(reader.join().unwrap(), Pushed::Closed);
    }
}
