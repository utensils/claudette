//! A tiny streaming scanner for OSC 133 (FinalTerm semantic prompts).
//!
//! Ghostty's VT engine already parses OSC 133 into per-row and per-cell
//! semantic markers, and OSC 7 into [`super::engine::TerminalEngine::pwd`],
//! but the C API has no callback for "a command started / finished". The
//! sidebar's running-command indicator needs exactly that edge, so this
//! scanner watches the same byte stream (before it reaches the engine) for
//! the four marks:
//!
//! - `OSC 133;A` prompt start, `OSC 133;B` command input start,
//! - `OSC 133;C` command executed (output begins),
//! - `OSC 133;D[;exit]` command finished.
//!
//! Sequences may be split across PTY reads; the scanner keeps state between
//! [`OscScanner::scan`] calls and buffers at most [`MAX_BODY`] bytes of an
//! OSC body.

/// Longest OSC body buffered. `133;D;255;aid=…` fits easily.
const MAX_BODY: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticMark {
    PromptStart,
    InputStart,
    CommandExecuted,
    CommandFinished(Option<i32>),
}

/// The shell state OSC 133 implies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShellState {
    /// No OSC 133 seen yet (the shell has no integration installed).
    #[default]
    Unknown,
    /// At a prompt, or typing a command.
    Prompt,
    /// A command is running.
    Running,
    /// The last command exited (until the next prompt).
    Finished(Option<i32>),
}

impl ShellState {
    pub fn apply(self, mark: SemanticMark) -> Self {
        match mark {
            SemanticMark::PromptStart | SemanticMark::InputStart => Self::Prompt,
            SemanticMark::CommandExecuted => Self::Running,
            SemanticMark::CommandFinished(code) => Self::Finished(code),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Ground,
    Esc,
    /// Inside `ESC ]`, collecting the body.
    Osc,
    /// Inside an OSC, just saw `ESC` (maybe `ESC \` = ST).
    OscEsc,
}

#[derive(Debug, Default)]
pub struct OscScanner {
    state: State,
    body: Vec<u8>,
    overflow: bool,
    /// An explicit OSC 133 A promise to redraw the input on SIGWINCH.
    pub(super) redraw_prompt: bool,
}

impl OscScanner {
    /// Scan `bytes`, appending any complete OSC 133 marks to `out`.
    pub fn scan(&mut self, bytes: &[u8], out: &mut Vec<SemanticMark>) {
        for &b in bytes {
            match self.state {
                State::Ground => {
                    if b == 0x1b {
                        self.state = State::Esc;
                    } else if b == 0x9d {
                        // C1 OSC.
                        self.begin();
                    }
                }
                State::Esc => {
                    if b == b']' {
                        self.begin();
                    } else if b != 0x1b {
                        self.state = State::Ground;
                    }
                }
                State::Osc => match b {
                    0x07 | 0x9c => self.finish(out),
                    0x1b => self.state = State::OscEsc,
                    // CAN / SUB abort the sequence.
                    0x18 | 0x1a => self.state = State::Ground,
                    _ => self.push(b),
                },
                State::OscEsc => {
                    if b == b'\\' {
                        self.finish(out);
                    } else if b == b']' {
                        // An unterminated OSC followed by a new one.
                        self.begin();
                    } else {
                        self.state = State::Ground;
                    }
                }
            }
        }
    }

    fn begin(&mut self) {
        self.state = State::Osc;
        self.body.clear();
        self.overflow = false;
    }

    fn push(&mut self, b: u8) {
        if self.body.len() < MAX_BODY {
            self.body.push(b);
        } else {
            self.overflow = true;
        }
    }

    fn finish(&mut self, out: &mut Vec<SemanticMark>) {
        self.state = State::Ground;
        if !self.overflow
            && let Some(mark) = parse_133(&self.body)
        {
            if self.body.starts_with(b"133;A") {
                self.redraw_prompt = self.body.split(|&b| b == b';').any(|s| s == b"redraw=1");
            } else if matches!(
                mark,
                SemanticMark::CommandExecuted | SemanticMark::CommandFinished(_)
            ) {
                self.redraw_prompt = false;
            }
            out.push(mark);
        }
        self.body.clear();
    }
}

fn parse_133(body: &[u8]) -> Option<SemanticMark> {
    let rest = body.strip_prefix(b"133;")?;
    let mut parts = rest.split(|&b| b == b';');
    let kind = parts.next()?;
    Some(match kind {
        b"A" | b"P" | b"N" => SemanticMark::PromptStart,
        b"B" | b"I" => SemanticMark::InputStart,
        b"C" => SemanticMark::CommandExecuted,
        b"D" => {
            let code = parts
                .next()
                .and_then(|p| std::str::from_utf8(p).ok())
                .and_then(|s| s.parse::<i32>().ok());
            SemanticMark::CommandFinished(code)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(chunks: &[&[u8]]) -> Vec<SemanticMark> {
        let mut s = OscScanner::default();
        let mut out = Vec::new();
        for c in chunks {
            s.scan(c, &mut out);
        }
        out
    }

    #[test]
    fn parses_all_four_marks_with_bel_and_st() {
        let marks = scan(&[
            b"\x1b]133;A\x07$ ",
            b"\x1b]133;B\x1b\\ls\r\n",
            b"\x1b]133;C\x07output\r\n",
            b"\x1b]133;D;2\x07",
        ]);
        assert_eq!(
            marks,
            vec![
                SemanticMark::PromptStart,
                SemanticMark::InputStart,
                SemanticMark::CommandExecuted,
                SemanticMark::CommandFinished(Some(2)),
            ]
        );
    }

    #[test]
    fn survives_sequences_split_across_reads() {
        let marks = scan(&[
            b"abc\x1b",
            b"]13",
            b"3;C",
            b"\x1b",
            b"\\",
            b"\x1b]133;D\x07",
        ]);
        assert_eq!(
            marks,
            vec![
                SemanticMark::CommandExecuted,
                SemanticMark::CommandFinished(None)
            ]
        );
    }

    #[test]
    fn ignores_other_and_oversized_oscs() {
        let long = format!("\x1b]133;D;{}\x07", "9".repeat(200));
        let marks = scan(&[
            b"\x1b]0;title\x07",
            b"\x1b]7;file://host/tmp\x07",
            b"\x1b[31mred\x1b[0m",
            long.as_bytes(),
            b"\x1b]133;Z\x07",
        ]);
        assert!(marks.is_empty(), "{marks:?}");
    }

    #[test]
    fn shell_state_follows_marks() {
        let mut st = ShellState::default();
        assert_eq!(st, ShellState::Unknown);
        for (m, want) in [
            (SemanticMark::PromptStart, ShellState::Prompt),
            (SemanticMark::CommandExecuted, ShellState::Running),
            (
                SemanticMark::CommandFinished(Some(0)),
                ShellState::Finished(Some(0)),
            ),
            (SemanticMark::InputStart, ShellState::Prompt),
        ] {
            st = st.apply(m);
            assert_eq!(st, want);
        }
    }
}
