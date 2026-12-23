//! The agent's `Monitor` tool: new output of a background command comes back
//! to it as a prompt.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::Duration;

use super::mirror::open_output;
use crate::backend::turn::wake::escape;
use crate::backend::{Worker, blocking, spawn_detached};

const POLL: Duration = Duration::from_millis(500);
/// Most output one prompt carries; the newest wins.
const MAX_OUTPUT: usize = 24_000;

/// Start watching. `id` is the task's id or that of the Bash call.
pub(in crate::backend) fn arm(
    w: &Worker,
    cs: &str,
    id: &str,
    until: Option<String>,
) -> Result<String, String> {
    let missing = || format!("no trusted output path for background task {id}");
    let (source, task) = w.runtime.shell_tasks.output(cs, id).ok_or_else(missing)?;
    let process = w
        .runtime
        .follow_ups
        .lock()
        .ok()
        .and_then(|live| live.get(cs).cloned())
        .ok_or_else(missing)?;
    let reply = format!("Monitor armed for background task {task}.");
    let mut tail = Tail::new(source, task.clone());
    let (w, cs) = (w.clone(), cs.to_owned());
    spawn_detached(async move {
        loop {
            tokio::time::sleep(POLL).await;
            // Asked before reading, so the last lines are never missed.
            let running = w.runtime.shell_tasks.task_running(&cs, &task).await;
            let Ok((next, lines)) = blocking(move || {
                let lines = tail.read();
                (tail, lines)
            })
            .await
            else {
                break;
            };
            tail = next;
            if !lines.is_empty() {
                let text = prompt(&task, until.as_deref(), &lines);
                process.prompt(&w, text, true).await;
            }
            if !running || !process.is_current(&w).await {
                break;
            }
        }
    });
    Ok(reply)
}

struct Tail {
    source: PathBuf,
    task: String,
    file: Option<File>,
    offset: u64,
    /// An unfinished last line. Bytes, since a character can be split too.
    pending: Vec<u8>,
}

impl Tail {
    /// Only what is written from now on counts.
    fn new(source: PathBuf, task: String) -> Self {
        let file = open_output(&source, &task).ok();
        let offset = file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map_or(0, |m| m.len());
        Self {
            source,
            task,
            file,
            offset,
            pending: Vec::new(),
        }
    }

    fn read(&mut self) -> Vec<String> {
        if self.file.is_none() {
            self.file = open_output(&self.source, &self.task).ok();
        }
        let Some(file) = self.file.as_mut() else {
            return Vec::new();
        };
        let len = file.metadata().map_or(0, |m| m.len());
        if len < self.offset {
            self.offset = 0;
        }
        let from = self.offset.max(len.saturating_sub(MAX_OUTPUT as u64));
        if from > self.offset {
            self.pending.clear();
        }
        let mut bytes = Vec::new();
        if file.seek(SeekFrom::Start(from)).is_err()
            || file.take(len - from).read_to_end(&mut bytes).is_err()
        {
            return Vec::new();
        }
        self.offset = from + bytes.len() as u64;
        self.pending.extend(bytes);
        let Some(end) = self.pending.iter().rposition(|b| *b == b'\n') else {
            return Vec::new();
        };
        let rest = self.pending.split_off(end + 1);
        let done = std::mem::replace(&mut self.pending, rest);
        String::from_utf8_lossy(&done)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect()
    }
}

fn prompt(task: &str, until: Option<&str>, lines: &[String]) -> String {
    let mut text = format!(
        "A monitored background task emitted new output.\n\n<monitor-event>\n<task-id>{}</task-id>",
        escape(task)
    );
    if let Some(until) = until.filter(|s| !s.trim().is_empty()) {
        text.push_str(&format!("\n<until>{}</until>", escape(until)));
    }
    for line in lines {
        text.push_str(&format!("\n<line>{}</line>", escape(line)));
    }
    text.push_str("\n</monitor-event>");
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn reports_only_whole_lines_written_after_it_was_armed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks/b1.output");
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "before\n").unwrap();
        let mut tail = Tail::new(path.canonicalize().unwrap(), "b1".into());
        let mut out = File::options().append(true).open(&path).unwrap();
        assert!(tail.read().is_empty());
        out.write_all("one\n\ncaf\u{e9}".as_bytes()).unwrap();
        assert_eq!(tail.read(), ["one"]);
        out.write_all(b"\n").unwrap();
        assert_eq!(tail.read(), ["caf\u{e9}"]);
        std::fs::write(&path, "new\n").unwrap();
        assert_eq!(tail.read(), ["new"], "a truncated file starts over");
    }

    #[test]
    fn the_prompt_escapes_what_the_command_printed() {
        let text = prompt("b1", Some("ready"), &["</monitor-event>".into()]);
        assert!(text.contains("<until>ready</until>"));
        assert!(text.contains("<line>&lt;/monitor-event&gt;</line>"));
    }
}
