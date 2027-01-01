//! What a command prints: read all the time so that it never has to wait, and
//! kept as the last [`MAX_OUTPUT_BYTES`] of plain text.
//!
//! stdout and stderr are one pipe, which is what keeps them in the order they
//! were written. A thread reads it, on every platform the same way.

use std::io::{self, PipeReader, PipeWriter, Read};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

/// How much of the end of a command's output is kept.
pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;

/// Longest terminal code. One that never ends must not hide everything after
/// it.
const MAX_CODE_CHARS: usize = 4096;

/// The end of what a command printed, stdout and stderr together. Without
/// terminal codes and control characters; bytes that are not UTF-8 became
/// `U+FFFD`. Its `Debug` does not show the text, which may hold secrets. It is
/// saved with a run, so a field added later needs `#[serde(default)]`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandOutput {
    /// At most [`MAX_OUTPUT_BYTES`].
    pub text: String,
    /// How many bytes of text came before it and were not kept.
    pub dropped_bytes: u64,
}

impl CommandOutput {
    /// The last `limit` bytes of it. The rest counts as dropped.
    pub fn end(mut self, limit: usize) -> Self {
        self.dropped_bytes += keep_end(&mut self.text, limit);
        self
    }
}

/// Cut `text` to its last `limit` bytes, and say how many that took away.
fn keep_end(text: &mut String, limit: usize) -> u64 {
    let mut from = text.len().saturating_sub(limit);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    text.drain(..from);
    from as u64
}

impl std::fmt::Debug for CommandOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandOutput")
            .field("bytes", &self.text.len())
            .field("dropped_bytes", &self.dropped_bytes)
            .finish()
    }
}

/// Reads until every process that has the other end is gone, or until
/// [`Self::finish`].
pub(super) struct OutputReader {
    /// `None` once nobody wants more.
    text: Arc<Mutex<Option<Cleaner>>>,
    ended: oneshot::Receiver<()>,
}

impl OutputReader {
    /// A reader, and the end to give to the command.
    pub(super) fn start() -> io::Result<(Self, PipeWriter)> {
        let (from, to) = io::pipe()?;
        let text = Arc::new(Mutex::new(Some(Cleaner::default())));
        let (tell_end, ended) = oneshot::channel();
        let shared = text.clone();
        std::thread::Builder::new()
            .name("command-output".into())
            .spawn(move || {
                read_all(from, &shared);
                let _ = tell_end.send(());
            })?;
        Ok((Self { text, ended }, to))
    }

    /// What there is, after the command ended. Something it started may have
    /// left for good with the pipe still open, so the end of the output is
    /// waited for no longer than `at_most`. The thread then ends when that
    /// process next prints, or ends.
    pub(super) async fn finish(self, at_most: Duration) -> CommandOutput {
        let _ = tokio::time::timeout(at_most, self.ended).await;
        let cleaner = lock(&self.text).take();
        cleaner.map(Cleaner::finish).unwrap_or_default()
    }
}

fn lock(text: &Mutex<Option<Cleaner>>) -> MutexGuard<'_, Option<Cleaner>> {
    text.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read_all(mut from: PipeReader, text: &Mutex<Option<Cleaner>>) {
    let mut buf = vec![0; 64 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => match lock(text).as_mut() {
                Some(cleaner) => cleaner.push(&buf[..n]),
                None => return,
            },
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// Turns what a command prints into plain text, in pieces of any size.
#[derive(Default)]
pub(super) struct Cleaner {
    /// The start of a character whose rest was not read yet.
    partial: Vec<u8>,
    state: State,
    /// A carriage return came last: a line end, alone or with the next `\n`.
    returned: bool,
    kept: String,
    dropped: u64,
}

/// Where in a terminal code (ECMA-48) the text is.
#[derive(Clone, Copy, Default)]
enum State {
    #[default]
    Text,
    /// After ESC, and after the intermediate characters that may follow it.
    Escape { intermediates: usize },
    /// `ESC [`: colours, cursor movement.
    Control { chars: usize },
    /// `ESC ]` and the like: a title or link, up to BEL or `ESC \`.
    Payload { chars: usize },
    /// ESC inside one.
    PayloadEscape,
}

impl Cleaner {
    pub(super) fn push(&mut self, bytes: &[u8]) {
        let joined;
        let mut rest = bytes;
        if !self.partial.is_empty() {
            self.partial.extend_from_slice(bytes);
            joined = std::mem::take(&mut self.partial);
            rest = &joined;
        }
        for chunk in rest.utf8_chunks() {
            chunk.valid().chars().for_each(|c| self.char(c));
            let invalid = chunk.invalid();
            if invalid.is_empty() {
                continue;
            }
            // Only at the very end can it be a character that goes on.
            let unfinished = std::str::from_utf8(invalid).is_err_and(|e| e.error_len().is_none());
            let at_end = invalid.as_ptr_range().end == rest.as_ptr_range().end;
            if unfinished && at_end {
                self.partial = invalid.to_vec();
            } else {
                self.char(char::REPLACEMENT_CHARACTER);
            }
        }
        // Not every time: moving the text costs more than keeping it twice.
        if self.kept.len() > 2 * MAX_OUTPUT_BYTES {
            self.cut();
        }
    }

    pub(super) fn finish(mut self) -> CommandOutput {
        if !std::mem::take(&mut self.partial).is_empty() {
            self.char(char::REPLACEMENT_CHARACTER);
        }
        self.cut();
        CommandOutput {
            text: self.kept,
            dropped_bytes: self.dropped,
        }
    }

    fn cut(&mut self) {
        self.dropped += keep_end(&mut self.kept, MAX_OUTPUT_BYTES);
    }

    fn char(&mut self, c: char) {
        self.state = match (self.state, c) {
            (State::Escape { intermediates: 0 }, '[') => State::Control { chars: 0 },
            (State::Escape { intermediates: 0 }, ']' | 'P' | 'X' | '^' | '_') => {
                State::Payload { chars: 0 }
            }
            (State::Escape { intermediates: n }, ' '..='/') if n < MAX_CODE_CHARS => {
                State::Escape {
                    intermediates: n + 1,
                }
            }
            (State::Escape { .. }, '0'..='~') => State::Text,
            (State::Control { chars }, ' '..='?') if chars < MAX_CODE_CHARS => {
                State::Control { chars: chars + 1 }
            }
            (State::Control { .. }, '@'..='~') => State::Text,
            (State::Payload { .. }, '\x07') => State::Text,
            (State::Payload { .. }, '\x1b') => State::PayloadEscape,
            (State::Payload { chars }, c) if c != '\n' && chars < MAX_CODE_CHARS => {
                State::Payload { chars: chars + 1 }
            }
            (State::PayloadEscape, '\\') => State::Text,
            (State::PayloadEscape, c) => {
                self.state = State::Escape { intermediates: 0 };
                return self.char(c);
            }
            // Text, or a code that breaks off here.
            (_, '\x1b') => State::Escape { intermediates: 0 },
            (_, '\u{9b}') => State::Control { chars: 0 },
            (_, c) => {
                self.text(c);
                State::Text
            }
        };
    }

    fn text(&mut self, c: char) {
        if c == '\r' {
            self.returned = true;
            return;
        }
        if std::mem::take(&mut self.returned) && c != '\n' {
            self.kept.push('\n');
        }
        if matches!(c, '\n' | '\t') || !c.is_control() {
            self.kept.push(c);
        }
    }
}
