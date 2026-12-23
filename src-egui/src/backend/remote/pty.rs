//! One paired shell per pipe. Subscribe before spawn so a fast first prompt
//! cannot race the RPC reply. Keep the same transport for the pane's lifetime:
//! a replacement connection can reuse the exact same numeric PTY id.
use super::{client, rpc_result};
use crate::backend::{Emitter, ToastKind, Worker};
use claudette::transport::{EVENTS_DROPPED_EVENT, ServerEvent, Transport, ws::WebSocketTransport};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::{broadcast, mpsc};

const CHUNK: usize = 4096;
const INPUT_CHUNKS: usize = 1024;
const OUTPUT_CHUNKS: usize = 256;

enum Input {
    Write(Vec<u8>),
    Resize(u16, u16),
}

#[derive(Debug)]
pub(crate) struct RemotePty {
    input: mpsc::Sender<Input>,
    output: mpsc::Receiver<Vec<u8>>,
    rejected: bool,
}

struct WorkerEnd {
    input: mpsc::Receiver<Input>,
    output: mpsc::Sender<Vec<u8>>,
}

/// Backend commands are cloneable. The receiver can only be claimed once.
#[derive(Clone)]
pub struct Open(Arc<Mutex<Option<WorkerEnd>>>);

impl std::fmt::Debug for Open {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Open remote terminal")
    }
}

pub(crate) fn channel() -> (RemotePty, Open) {
    let (send, input) = mpsc::channel(INPUT_CHUNKS);
    let (output, recv) = mpsc::channel(OUTPUT_CHUNKS);
    (
        RemotePty {
            input: send,
            output: recv,
            rejected: false,
        },
        Open(Arc::new(Mutex::new(Some(WorkerEnd { input, output })))),
    )
}

impl RemotePty {
    /// Reserve the entire encoded paste first. A truncated bracketed paste
    /// could otherwise leave the remote shell waiting for its terminator.
    pub(crate) fn write(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let Ok(slots) = self.input.try_reserve_many(bytes.len().div_ceil(CHUNK)) else {
            self.rejected = true;
            return;
        };
        for (slot, chunk) in slots.zip(bytes.chunks(CHUNK)) {
            slot.send(Input::Write(chunk.to_vec()));
        }
    }

    pub(crate) fn resize(&mut self, cols: u16, rows: u16) {
        if self.input.try_send(Input::Resize(cols, rows)).is_err() {
            self.rejected = true;
        }
    }

    pub(crate) fn take_rejected(&mut self) -> bool {
        std::mem::take(&mut self.rejected)
    }

    pub(crate) fn read(&mut self) -> Result<Vec<u8>, mpsc::error::TryRecvError> {
        self.output.try_recv()
    }
}

pub(super) async fn start(w: &Worker, id: String, ws: String, cwd: String, open: Open) {
    let Some(mut pipe) = open.0.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    if pipe.output.is_closed() {
        return;
    }
    let result = match client::manager().transport(&id).await {
        None => Err("The remote machine is disconnected.".to_string()),
        Some(t) => session(&t, &ws, &cwd, &mut pipe, &w.emitter).await,
    };
    if let Err(e) = result
        && !pipe.output.is_closed()
    {
        w.emitter
            .toast(ToastKind::Error, format!("Remote terminal: {e}"));
    }
    drop(pipe);
    w.emitter.ctx.request_repaint();
}

async fn call(t: &WebSocketTransport, method: &str, params: Value) -> Result<Value, String> {
    rpc_result(t.send(json!({"method":method,"params":params})).await?)
}

async fn session(
    t: &WebSocketTransport,
    ws: &str,
    cwd: &str,
    pipe: &mut WorkerEnd,
    emitter: &Emitter,
) -> Result<(), String> {
    let mut events = t.event_stream();
    let mut closed = t.closed();
    let response = call(
        t,
        "spawn_pty",
        json!({"workspace_id":ws,"cwd":cwd,"rows":24,"cols":80}),
    )
    .await?;
    let id = response["pty_id"]
        .as_u64()
        .ok_or("Missing remote terminal ID")?;
    // Keep draining output even during a large paste on a slower link.
    let result = tokio::select! {
        result=send(t,id,&mut pipe.input)=>result,
        result=receive(&mut events,id,&pipe.output,emitter)=>result,
        _=pipe.output.closed()=>Ok(()),
        _=closed.changed()=>return Err("Connection closed".into()),
    };
    // Closing the browser, changing chats and closing the shell have
    // distinct lifetimes. The server also reaps terminals on disconnect.
    let _ = call(t, "close_pty", json!({"pty_id":id})).await;
    result
}

async fn send(
    t: &WebSocketTransport,
    id: u64,
    input: &mut mpsc::Receiver<Input>,
) -> Result<(), String> {
    while let Some(action) = input.recv().await {
        let (method, params) = match action {
            Input::Write(data) => ("write_pty", json!({"pty_id":id,"data":data})),
            Input::Resize(cols, rows) => {
                ("resize_pty", json!({"pty_id":id,"cols":cols,"rows":rows}))
            }
        };
        call(t, method, params).await?;
    }
    Ok(())
}

async fn receive(
    events: &mut broadcast::Receiver<ServerEvent>,
    id: u64,
    output: &mpsc::Sender<Vec<u8>>,
    emitter: &Emitter,
) -> Result<(), String> {
    use broadcast::error::RecvError;
    let mut warned = false;
    loop {
        let ev = match events.recv().await {
            Ok(ev) if ev.event != EVENTS_DROPPED_EVENT => ev,
            Err(RecvError::Closed) => return Err("Connection closed".into()),
            Err(RecvError::Lagged(_)) | Ok(_) => {
                if !warned {
                    warned = true;
                    emitter.toast(ToastKind::Info,"Some remote output was lost. Redraw the terminal or rerun the command if needed.");
                }
                continue;
            }
        };
        if ev.payload["pty_id"].as_u64() != Some(id) {
            continue;
        }
        match ev.event.as_str() {
            "pty-exit" => return Ok(()),
            "pty-output" => {
                let mut payload = ev.payload;
                let data = payload["data"].take();
                if data.as_array().is_none_or(|a| a.len() > 64 * 1024) {
                    return Err("Invalid remote output size".into());
                }
                let bytes = serde_json::from_value(data)
                    .map_err(|e| format!("Invalid remote terminal data: {e}"))?;
                if output.send(bytes).await.is_err() {
                    return Ok(());
                }
                emitter.ctx.request_repaint();
            }
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_and_resize_are_queued_in_order_without_partial_writes() {
        let (mut remote, op) = channel();
        let mut pipe = op.0.lock().unwrap().take().unwrap();
        remote.write(&[]);
        remote.resize(91, 32);
        remote.write(&vec![42; CHUNK + 3]);
        assert!(matches!(pipe.input.try_recv(), Ok(Input::Resize(91, 32))));
        assert!(matches!(pipe.input.try_recv(),Ok(Input::Write(v)) if v==vec![42;CHUNK]));
        assert!(matches!(pipe.input.try_recv(),Ok(Input::Write(v)) if v==vec![42;3]));
        assert!(!remote.take_rejected());
        remote.write(&vec![1; CHUNK * INPUT_CHUNKS + 1]);
        assert!(remote.take_rejected());
        assert!(pipe.input.try_recv().is_err());
        drop(remote);
        assert!(pipe.input.is_closed() && pipe.output.is_closed());
    }

    #[tokio::test]
    async fn output_and_exit_are_scoped_to_the_paired_shell() {
        let (mut remote, op) = channel();
        let pipe = op.0.lock().unwrap().take().unwrap();
        let (events, mut stream) = broadcast::channel(16);
        let (emitter, ui) = Emitter::test_pair();
        for (event, id, data) in [
            ("pty-output", 8, vec![1u8]),
            ("pty-exit", 8, vec![]),
            ("pty-output", 7, vec![0, 255, 10]),
            ("pty-output", 7, vec![65, 66]),
            ("pty-exit", 7, vec![]),
            ("pty-output", 7, vec![88]),
        ] {
            events
                .send(ServerEvent {
                    event: event.into(),
                    payload: json!({"pty_id":id,"data":data}),
                })
                .unwrap();
        }
        drop(events);
        receive(&mut stream, 7, &pipe.output, &emitter)
            .await
            .unwrap();
        assert_eq!(remote.read().unwrap(), [0, 255, 10]);
        assert_eq!(remote.read().unwrap(), [65, 66]);
        assert!(remote.read().is_err());
        assert!(ui.try_recv().is_err());
    }

    #[tokio::test]
    async fn malformed_output_does_not_become_terminal_input() {
        let (mut remote, op) = channel();
        let pipe = op.0.lock().unwrap().take().unwrap();
        let (events, mut stream) = broadcast::channel(16);
        let (emitter, _) = Emitter::test_pair();
        events
            .send(ServerEvent {
                event: "pty-output".into(),
                payload: json!({"pty_id":1,"data":[65,256]}),
            })
            .unwrap();
        drop(events);
        assert!(
            receive(&mut stream, 1, &pipe.output, &emitter)
                .await
                .unwrap_err()
                .contains("Invalid remote terminal data")
        );
        assert!(remote.read().is_err());
    }
}
