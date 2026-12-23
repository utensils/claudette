//! JSON-RPC over a pair of pipes, as the Language Server Protocol frames it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

/// No answer is this large; a broken length would otherwise eat the memory.
const MOST_BYTES: usize = 64 * 1024 * 1024;
/// What each message counts for at least, among those that wait to be read.
/// They wait in the pipe when there are [`MOST_BYTES`] of them.
const LEAST_BYTES: usize = 4 * 1024;
/// A server that reads nothing for this long is stuck.
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);

pub type Reader = Box<dyn AsyncRead + Send + Unpin>;
pub type Writer = Box<dyn AsyncWrite + Send + Unpin>;

#[derive(Debug)]
pub enum Incoming {
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    /// The pipe closed or broke. Nothing comes after it.
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The server is gone, or did not answer in time.
    Gone,
    /// What the server said, and its error code.
    Said(i64, String),
}

type Reply = Result<Value, Failure>;
/// A message, and its share of the memory that waiting ones may take.
pub struct Mail {
    pub what: Incoming,
    _room: Option<OwnedSemaphorePermit>,
}

pub type Inbox = mpsc::UnboundedReceiver<Mail>;
type Waiting = Arc<Mutex<HashMap<i64, oneshot::Sender<Reply>>>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone)]
pub struct Client {
    out: mpsc::UnboundedSender<Vec<u8>>,
    waiting: Waiting,
    next: Arc<AtomicI64>,
}

/// A request on its way. Dropping it tells the server to stop working on it.
pub struct Pending {
    id: i64,
    rx: oneshot::Receiver<Reply>,
    client: Client,
    done: bool,
}

impl Pending {
    pub async fn within(mut self, limit: Duration) -> Reply {
        match tokio::time::timeout(limit, &mut self.rx).await {
            Ok(reply) => {
                self.done = true;
                reply.unwrap_or(Err(Failure::Gone))
            }
            Err(_) => Err(Failure::Gone),
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.done && lock(&self.client.waiting).remove(&self.id).is_some() {
            self.client
                .notify("$/cancelRequest", json!({ "id": self.id }));
        }
    }
}

impl Client {
    /// Start reading and writing. Must run inside a Tokio runtime.
    pub fn start(reader: Reader, writer: Writer) -> (Self, Inbox) {
        let (out, rx) = mpsc::unbounded_channel();
        let (broken, broke) = oneshot::channel();
        let (events, incoming) = mpsc::unbounded_channel();
        let client = Self {
            out,
            waiting: Waiting::default(),
            next: Arc::new(AtomicI64::new(1)),
        };
        tokio::spawn(write(writer, rx, broken));
        let waiting = client.waiting.clone();
        tokio::spawn(async move {
            // A server that no longer listens is as good as gone, whatever
            // it still has to say.
            let broke = async {
                if broke.await.is_err() {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                () = read(BufReader::new(reader), &waiting, &events) => {}
                () = broke => {}
            }
            // Everybody who still waits hears that nothing will come.
            lock(&waiting).clear();
            let _ = events.send(Mail {
                what: Incoming::Closed,
                _room: None,
            });
        });
        (client, incoming)
    }

    fn send(&self, mut message: Value) {
        message["jsonrpc"] = "2.0".into();
        let _ = self.out.send(message.to_string().into_bytes());
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(json!({ "method": method, "params": params }));
    }

    pub fn request(&self, method: &str, params: Value) -> Pending {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.waiting).insert(id, tx);
        self.send(json!({ "id": id, "method": method, "params": params }));
        Pending {
            id,
            rx,
            client: self.clone(),
            done: false,
        }
    }

    pub fn respond(&self, id: Value, result: Value) {
        self.send(json!({ "id": id, "result": result }));
    }

    pub fn refuse(&self, id: Value, method: &str) {
        let message = format!("{method} is not supported");
        self.send(json!({ "id": id, "error": { "code": -32601, "message": message } }));
    }
}

/// `broken` is sent when the server cannot be written to, and dropped when
/// there is nothing more to write.
async fn write(
    mut writer: Writer,
    mut rx: mpsc::UnboundedReceiver<Vec<u8>>,
    broken: oneshot::Sender<()>,
) {
    while let Some(body) = rx.recv().await {
        let head = format!("Content-Length: {}\r\n\r\n", body.len());
        let send = async {
            writer.write_all(head.as_bytes()).await?;
            writer.write_all(&body).await?;
            writer.flush().await
        };
        if !matches!(tokio::time::timeout(WRITE_TIMEOUT, send).await, Ok(Ok(()))) {
            let _ = broken.send(());
            return;
        }
    }
}

/// The next message and its length. `None`: the pipe closed, or what came is
/// no message.
async fn message(reader: &mut BufReader<Reader>) -> Option<(Value, usize)> {
    let mut length = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        // Headers are short. Whatever else a server prints is skipped.
        let n = (&mut *reader)
            .take(64 * 1024)
            .read_until(b'\n', &mut line)
            .await
            .ok()?;
        if n == 0 {
            return None;
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        if text.is_empty() {
            if let Some(length) = length.take() {
                let mut body = vec![0; length];
                reader.read_exact(&mut body).await.ok()?;
                return Some((serde_json::from_slice(&body).ok()?, length));
            }
            continue;
        }
        // Output without a line break can come before the first header.
        let lower = text.to_ascii_lowercase();
        if let Some(at) = lower.rfind("content-length:") {
            let n: usize = lower[at + 15..].trim().parse().ok()?;
            if n > MOST_BYTES {
                return None;
            }
            length = Some(n);
        }
    }
}

async fn read(
    mut reader: BufReader<Reader>,
    waiting: &Waiting,
    events: &mpsc::UnboundedSender<Mail>,
) {
    let room = Arc::new(Semaphore::new(MOST_BYTES));
    while let Some((mut m, length)) = message(&mut reader).await {
        let id = m.get("id").filter(|id| !id.is_null()).cloned();
        let method = m.get("method").and_then(Value::as_str).map(str::to_owned);
        let event = match (method, id) {
            (Some(method), id) => {
                let params = m.get_mut("params").map(Value::take).unwrap_or_default();
                match id {
                    Some(id) => Incoming::Request { id, method, params },
                    None => Incoming::Notification { method, params },
                }
            }
            (None, Some(id)) => {
                let tx = id.as_i64().and_then(|id| lock(waiting).remove(&id));
                if let Some(tx) = tx {
                    let reply = match m.get("error").filter(|e| !e.is_null()) {
                        Some(e) => Err(Failure::Said(
                            e.get("code").and_then(Value::as_i64).unwrap_or(0),
                            e.get("message")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                        )),
                        None => Ok(m.get_mut("result").map(Value::take).unwrap_or_default()),
                    };
                    let _ = tx.send(reply);
                }
                continue;
            }
            (None, None) => continue,
        };
        // Once nobody listens, only answers matter: to the goodbye.
        if events.is_closed() {
            continue;
        }
        let share = length.clamp(LEAST_BYTES, MOST_BYTES) as u32;
        let _ = events.send(Mail {
            what: event,
            _room: room.clone().acquire_many_owned(share).await.ok(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Client, Inbox, tokio::io::DuplexStream) {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let (r, w) = tokio::io::split(ours);
        let (client, incoming) = Client::start(Box::new(r), Box::new(w));
        (client, incoming, theirs)
    }

    async fn next(io: &mut tokio::io::DuplexStream) -> Value {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(io.read_u8().await.unwrap());
        }
        let head = String::from_utf8(head).unwrap();
        let n = head.trim().rsplit(' ').next().unwrap().parse().unwrap();
        let mut body = vec![0; n];
        io.read_exact(&mut body).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    fn frame(v: Value) -> Vec<u8> {
        let body = v.to_string();
        format!(
            "Content-Type: x\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    const LONG: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn answers_find_their_request_in_any_order_and_through_noise() {
        let (client, mut incoming, mut io) = pair();
        let (a, b) = (
            client.request("a", json!({ "é": 1 })),
            client.request("b", json!(null)),
        );
        let (first, second) = (next(&mut io).await, next(&mut io).await);
        assert_eq!(first["params"]["é"], 1);
        io.write_all(b"npm warn something\n\nready ").await.unwrap();
        let error = json!({ "code": -32803, "message": "no" });
        io.write_all(&frame(json!({ "id": second["id"], "error": error })))
            .await
            .unwrap();
        io.write_all(&frame(json!({ "method": "hello", "params": [1] })))
            .await
            .unwrap();
        io.write_all(&frame(json!({ "id": first["id"], "result": "🦀" })))
            .await
            .unwrap();
        assert_eq!(
            b.within(LONG).await,
            Err(Failure::Said(-32803, "no".into()))
        );
        assert_eq!(a.within(LONG).await, Ok(json!("🦀")));
        assert!(matches!(
            incoming.recv().await.unwrap().what,
            Incoming::Notification { method, .. } if method == "hello"
        ));
    }

    /// Its stdin is closed, and its stdout stays open.
    #[tokio::test]
    async fn a_server_that_cannot_be_written_to_is_gone() {
        let (reader, _open) = tokio::io::duplex(64);
        let (writer, gone) = tokio::io::duplex(64);
        drop(gone);
        let (client, mut incoming) = Client::start(Box::new(reader), Box::new(writer));
        let asked = client.request("a", Value::Null);
        assert_eq!(asked.within(LONG).await, Err(Failure::Gone));
        let closed = tokio::time::timeout(LONG, incoming.recv()).await;
        assert!(matches!(closed.unwrap().unwrap().what, Incoming::Closed));
    }

    #[tokio::test]
    async fn a_flood_waits_in_the_pipe() {
        let (_client, incoming, mut io) = pair();
        let one = frame(json!({ "method": "x", "params": "y".repeat(1 << 20) }));
        let mut sent = 0;
        while sent < 3 * MOST_BYTES {
            let write = io.write_all(&one);
            if tokio::time::timeout(LONG, write).await.is_err() {
                break;
            }
            sent += one.len();
        }
        assert!(incoming.len() * one.len() <= MOST_BYTES);
        assert!(sent < 2 * MOST_BYTES, "{sent} bytes were taken");
    }

    #[tokio::test]
    async fn the_goodbye_is_heard_when_nobody_listens_any_more() {
        let (client, incoming, mut io) = pair();
        drop(incoming);
        let bye = client.request("shutdown", Value::Null);
        for m in [json!({ "method": "x" }), json!({ "id": 1, "result": 7 })] {
            io.write_all(&frame(m)).await.unwrap();
        }
        assert_eq!(bye.within(LONG).await, Ok(json!(7)));
    }

    #[tokio::test]
    async fn a_dropped_or_late_request_is_cancelled_and_a_closed_pipe_ends_them_all() {
        let (client, mut incoming, mut io) = pair();
        drop(client.request("slow", json!({})));
        let slow = next(&mut io).await;
        let cancel = next(&mut io).await;
        assert_eq!(cancel["method"], "$/cancelRequest");
        assert_eq!(cancel["params"]["id"], slow["id"]);
        let late = client.request("late", json!({}));
        assert_eq!(
            late.within(Duration::from_millis(5)).await,
            Err(Failure::Gone)
        );
        next(&mut io).await;
        assert_eq!(next(&mut io).await["method"], "$/cancelRequest");
        let open = client.request("open", json!({}));
        drop(io);
        assert_eq!(open.within(LONG).await, Err(Failure::Gone));
        assert!(matches!(
            incoming.recv().await.unwrap().what,
            Incoming::Closed
        ));
    }

    #[tokio::test]
    async fn an_absurd_length_closes_the_connection() {
        let (_client, mut incoming, mut io) = pair();
        io.write_all(b"Content-Length: 99999999999\r\n\r\n")
            .await
            .unwrap();
        assert!(matches!(
            incoming.recv().await.unwrap().what,
            Incoming::Closed
        ));
    }
}
