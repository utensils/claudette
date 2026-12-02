//! A log file that never grows past a cap and keeps the most recent bytes.
//!
//! When a write would cross the cap, the file is rewritten to a marker line
//! plus the newest `cap / 2` bytes, so compaction is rare (at most once per
//! `cap / 2` bytes written) and the copy it does is bounded.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// First line of a log whose older output was dropped.
pub const TRUNCATED_MARKER: &[u8] = b"[claudette: earlier output truncated]\n";

pub struct TailLog {
    file: File,
    len: u64,
    cap: u64,
}

impl TailLog {
    /// Create (or truncate) the log at `path`, owner-only on Unix: it holds
    /// whatever the wrapped command prints.
    pub fn create(path: &Path, cap: u64) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(path)?;
        // `mode` only applies when the file is created; tighten a file that
        // already existed too.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        // Room for the marker plus a useful tail.
        let cap = cap.max(4 * TRUNCATED_MARKER.len() as u64);
        Ok(Self { file, len: 0, cap })
    }

    /// A log over an already-open file (tests inject a failing one).
    #[cfg(test)]
    pub fn from_file(file: File, cap: u64) -> Self {
        Self { file, len: 0, cap }
    }

    #[cfg(test)]
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        if self.len + data.len() as u64 > self.cap {
            return self.compact_then_write(data);
        }
        self.file.write_all(data)?;
        self.len += data.len() as u64;
        Ok(())
    }

    fn compact_then_write(&mut self, data: &[u8]) -> io::Result<()> {
        let keep = self.cap / 2;
        let data = if data.len() as u64 > keep {
            &data[data.len() - keep as usize..]
        } else {
            data
        };
        let from_file = (keep - data.len() as u64).min(self.len);
        let mut tail = vec![0u8; from_file as usize];
        self.file.seek(SeekFrom::Start(self.len - from_file))?;
        self.file.read_exact(&mut tail)?;
        self.file.set_len(0)?;
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(TRUNCATED_MARKER)?;
        self.file.write_all(&tail)?;
        self.file.write_all(data)?;
        self.len = (TRUNCATED_MARKER.len() + tail.len() + data.len()) as u64;
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
