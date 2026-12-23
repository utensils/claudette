//! The workspace's read-only Claudette terminal. Use the core's bounded
//! transcript, never an arbitrary output path supplied by a saved tab.
use claudette::agent::background::{append_terminal_output_sync, workspace_terminal_output_path};
use claudette::ops::workspace::{SetupOutputSink, SetupOutputStream};
use claudette::plugin_runtime::host_api::{OutputStream, StreamingSink};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

pub fn path(ws: &str) -> Option<PathBuf> {
    (!ws.is_empty() && ws != "." && ws != ".." && !ws.contains(['/', '\\', ':']))
        .then(|| workspace_terminal_output_path(ws))
}

pub struct Sink {
    path: PathBuf,
    previous: Mutex<String>,
}

impl Sink {
    pub fn new(ws: &str) -> Option<Arc<Self>> {
        Some(Arc::new(Self {
            path: path(ws)?,
            previous: Mutex::default(),
        }))
    }
    fn append(&self, source: &str, line: String) {
        let mut previous = self.previous.lock().unwrap_or_else(|e| e.into_inner());
        let mut output = String::new();
        if *previous != source {
            output = format!("\r\n\x1b[1;36m── {source} ──\x1b[0m\r\n");
            source.clone_into(&mut previous);
        }
        output.push_str(&line);
        output.push_str("\r\n");
        let _ = append_terminal_output_sync(&self.path, output.as_bytes());
    }
}

impl SetupOutputSink for Sink {
    fn line(&self, _: SetupOutputStream, line: String) {
        self.append("setup-script", line);
    }
}
impl StreamingSink for Sink {
    fn line(&self, plugin: &str, _: OutputStream, line: String) {
        self.append(plugin, line);
    }
}

/// Normalize terminal line endings without splitting UTF-8 or doubling CRLF.
pub(crate) fn normalize(input: &[u8], pending_cr: &mut bool, bytes: &mut Vec<u8>) {
    for &b in input {
        if std::mem::take(pending_cr) && b != b'\n' {
            bytes.extend_from_slice(b"\r\x1b[K");
        }
        match b {
            b'\r' => *pending_cr = true,
            b'\n' => bytes.extend_from_slice(b"\r\n"),
            _ => bytes.push(b),
        }
    }
}

pub(crate) fn crlf(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut pending = false;
    normalize(text.as_bytes(), &mut pending, &mut bytes);
    if pending {
        bytes.extend_from_slice(b"\r\x1b[K");
    }
    String::from_utf8(bytes).expect("only ASCII controls replaced")
}

const CHUNK: u64 = 64 * 1024;
fn read_chunk(path: &Path, offset: &mut Option<u64>) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Ok(Vec::new());
    }
    let len = meta.len();
    let start = offset.unwrap_or(len.saturating_sub(CHUNK));
    let mut bytes = Vec::new();
    let start = if len < start {
        bytes.extend_from_slice(b"\x1bc");
        0
    } else {
        start
    };
    if start < len {
        file.seek(SeekFrom::Start(start))?;
        let n = file.take(CHUNK).read_to_end(&mut bytes)?;
        *offset = Some(start + n as u64);
    } else {
        *offset = Some(start);
    }
    Ok(bytes)
}

#[derive(Debug)]
pub struct Tail {
    pub chunks: mpsc::Receiver<Vec<u8>>,
    // Dropping the pane disconnects both ends, including a blocked sender.
    _cancel: mpsc::Sender<()>,
}
impl Tail {
    pub fn start(ctx: egui::Context, path: PathBuf) -> Result<Self, String> {
        let (send, chunks) = mpsc::sync_channel(4);
        let (_cancel, stop) = mpsc::channel();
        std::thread::Builder::new()
            .name("workspace-transcript".into())
            .spawn(move || {
                let mut offset = None;
                loop {
                    let mut delay = Duration::from_millis(250);
                    match read_chunk(&path, &mut offset) {
                        Ok(bytes) if !bytes.is_empty() => {
                            delay = if bytes.len() >= CHUNK as usize {
                                Duration::ZERO
                            } else {
                                Duration::from_millis(33)
                            };
                            if send.send(bytes).is_err() {
                                break;
                            }
                            ctx.request_repaint();
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => offset = None,
                        _ => {}
                    }
                    if !matches!(
                        stop.recv_timeout(delay),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { chunks, _cancel })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seed_is_bounded_then_appends_and_rotation_are_seen_once() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("output");
        std::fs::write(&file, vec![b'x'; CHUNK as usize + 50]).unwrap();
        let mut offset = None;
        assert_eq!(
            read_chunk(&file, &mut offset).unwrap().len(),
            CHUNK as usize
        );
        append_terminal_output_sync(&file, b"fresh").unwrap();
        assert_eq!(read_chunk(&file, &mut offset).unwrap(), b"fresh");
        assert!(read_chunk(&file, &mut offset).unwrap().is_empty());
        std::fs::write(&file, b"rotated").unwrap();
        assert_eq!(read_chunk(&file, &mut offset).unwrap(), b"\x1bcrotated");
    }
    #[test]
    fn workspace_boundaries_and_line_endings() {
        for bad in ["", "..", "../x", "/x", "x\\y", "C:x"] {
            assert!(path(bad).is_none());
        }
        assert_eq!(crlf("a\nb\r\nc"), "a\r\nb\r\nc");
        assert_eq!(crlf("working…\rdone\n"), "working…\r\x1b[Kdone\r\n");
        let tmp = tempfile::tempdir().unwrap();
        let sink = Sink {
            path: tmp.path().join("test"),
            previous: Mutex::default(),
        };
        for source in ["a", "a", "b"] {
            sink.append(source, "message".into());
        }
        let text = std::fs::read_to_string(sink.path).unwrap();
        assert_eq!(text.matches("── a ──").count(), 1);
        assert_eq!(text.matches("message\r\n").count(), 3);
    }
}
