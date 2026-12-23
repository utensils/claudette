//! A Claude Code background Bash result names a growing task output file.
//! Only the live binding can start this reader. Saved tabs and task
//! notifications never supply paths. The pane tails the aggregate only.
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use claudette::agent::background::append_terminal_output_sync;
use tokio::sync::oneshot;

use crate::backend::remote::forward;
use crate::backend::{blocking, spawn_detached};
use crate::terminal::transcript;

const CHUNK: usize = 32 * 1024;

/// Keep one file handle once the CLI creates the output. An untrusted
/// command can print a path, point a symlink elsewhere or substitute a FIFO.
pub(super) fn open_output(source: &Path, task: &str) -> io::Result<File> {
    let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
    if !source.is_absolute()
        || source.file_name().and_then(|s| s.to_str()) != Some(&format!("{task}.output"))
        || !source.parent().is_some_and(|dir| dir.ends_with("tasks"))
        || source
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(denied());
    }
    let mut roots = vec![std::env::temp_dir()];
    #[cfg(unix)]
    roots.push(PathBuf::from("/tmp"));
    if let Some(root) = std::env::var_os("CLAUDE_CODE_TMPDIR") {
        roots.push(root.into());
    }
    // On macOS /tmp and /var are aliases for /private/tmp and /private/var.
    if !roots.iter().any(|r| {
        source.starts_with(r) || r.canonicalize().is_ok_and(|root| source.starts_with(root))
    }) {
        return Err(denied());
    }
    let canonical = source.canonicalize()?;
    if !roots
        .iter()
        .filter_map(|r| r.canonicalize().ok())
        .any(|r| canonical.starts_with(r))
        || !canonical.parent().is_some_and(|dir| dir.ends_with("tasks"))
        || canonical.file_name() != source.file_name()
        || !source.symlink_metadata()?.is_file()
    {
        return Err(denied());
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = options.open(&canonical)?;
    let meta = f.metadata()?;
    if !meta.is_file() {
        return Err(denied());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
            return Err(denied());
        }
    }
    Ok(f)
}

/// Do not decode a chunk independently. UTF-8, CSI and CRLF can all
/// straddle reads. A bare CR redraws the line.
#[derive(Default)]
struct Output {
    file: Option<File>,
    offset: u64,
    pending_cr: bool,
    /// The shell tab paired clients know this output by.
    tab: Option<i64>,
}

impl Output {
    fn pump(&mut self, source: &Path, task: &str, dest: &Path, finish: bool) -> io::Result<bool> {
        if self.file.is_none() {
            self.file = Some(open_output(source, task)?);
        }
        let file = self.file.as_mut().unwrap();
        let end = file.metadata()?.len();
        if end < self.offset {
            file.seek(SeekFrom::Start(0))?;
            self.offset = 0;
            self.pending_cr = false;
            if let Some(tab) = self.tab {
                forward::task_output(tab, &[], true);
            }
        }
        if self.offset == end && !self.pending_cr {
            return Ok(false);
        }
        // On completion drain exactly the bytes present at notification
        // time, even if the process finished before the first poll.
        loop {
            let mut buf = [0; CHUNK];
            let n = file.take(end - self.offset).read(&mut buf)?;
            self.offset += n as u64;
            let mut bytes = Vec::with_capacity(n);
            transcript::normalize(&buf[..n], &mut self.pending_cr, &mut bytes);
            if self.pending_cr && (n == 0 || (finish && self.offset == end)) {
                bytes.extend_from_slice(b"\r\x1b[K");
                self.pending_cr = false;
            }
            if !bytes.is_empty() {
                append_terminal_output_sync(dest, &bytes)?;
                if let Some(tab) = self.tab {
                    forward::task_output(tab, &bytes, false);
                }
            }
            if n == 0 || self.offset >= end || !finish {
                return Ok(n != 0);
            }
        }
    }
}

pub(super) fn start(
    source: PathBuf,
    task: String,
    dest: PathBuf,
    tab: Option<i64>,
) -> oneshot::Sender<()> {
    let (stop, mut cancelled) = oneshot::channel();
    spawn_detached(async move {
        let mut output = Output {
            tab,
            ..Default::default()
        };
        let mut finish = false;
        loop {
            let job = (source.clone(), task.clone(), dest.clone());
            let Ok((next, result)) = blocking(move || {
                let result = output.pump(&job.0, &job.1, &job.2, finish);
                (output, result)
            })
            .await
            else {
                break;
            };
            output = next;
            if finish {
                break;
            }
            let ms = match result {
                Ok(true) => 16,
                Ok(false) => 200,
                Err(e) if e.kind() == io::ErrorKind::NotFound => 100,
                Err(e) => {
                    tracing::warn!(target: "claudette::terminal", error = %e, "cannot mirror Bash output");
                    break;
                }
            };
            tokio::select! {
                _ = &mut cancelled => finish = true,
                _ = tokio::time::sleep(Duration::from_millis(ms)) => {}
            }
        }
    });
    stop
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    #[test]
    fn streams_once_handles_split_sequences_and_drains_short_lived_jobs() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("tasks/a.output");
        fs::create_dir(src.parent().unwrap()).unwrap();
        let dest = tmp.path().join("terminal.output");
        let mut f = File::create(&src).unwrap();
        let mut output = Output::default();
        f.write_all(b"28%\r9%\r").unwrap();
        assert!(output.pump(&src, "a", &dest, false).unwrap());
        f.write_all(b"\n\xe2").unwrap();
        output.pump(&src, "a", &dest, false).unwrap();
        f.write_all(b"\x9c\x93\n").unwrap();
        output.pump(&src, "a", &dest, false).unwrap();
        assert!(!output.pump(&src, "a", &dest, false).unwrap());
        assert_eq!(fs::read_to_string(&dest).unwrap(), "28%\r\x1b[K9%\r\n✓\r\n");
        let mut fresh = Output::default();
        let large = vec![b'x'; CHUNK * 3 + 42];
        fs::write(&src, &large).unwrap();
        fs::write(&dest, []).unwrap();
        fresh.pump(&src, "a", &dest, true).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), large);
        fs::write(&src, "rotated\n").unwrap();
        fresh.pump(&src, "a", &dest, true).unwrap();
        assert!(fs::read(&dest).unwrap().ends_with(b"rotated\r\n"));
    }

    #[test]
    fn will_not_follow_arbitrary_files_or_task_aliases() {
        let tmp = tempfile::tempdir().unwrap();
        let random = tmp.path().join("a.output");
        fs::write(&random, "private").unwrap();
        assert!(open_output(&random, "a").is_err());
        let src = tmp.path().join("tasks/a.output");
        fs::create_dir(src.parent().unwrap()).unwrap();
        fs::write(&src, "ok").unwrap();
        assert!(open_output(&src.canonicalize().unwrap(), "a").is_ok());
        assert!(open_output(&src, "b").is_err());
        assert!(open_output(Path::new("tasks/a.output"), "a").is_err());
        #[cfg(unix)]
        {
            fs::remove_file(&src).unwrap();
            std::os::unix::fs::symlink(&random, &src).unwrap();
            assert!(open_output(&src, "a").is_err());
        }
    }
}
