//! Photo attachments sent from a remote client (the phone), checked on the
//! host before they reach the chat send path.
//!
//! - **Type:** decided by the bytes, never the client's claim. Only PNG,
//!   JPEG, GIF and WebP are accepted ([`sniff_image`]); SVG (scriptable)
//!   and HEIC (no agent accepts it) are refused.
//! - **Size:** each photo at most [`MAX_PHOTO_BYTES`] (the desktop's own
//!   image cap), at most [`MAX_PHOTOS`] per message and
//!   [`MAX_TOTAL_PHOTO_BYTES`] together, so one request's base64 stays
//!   under the smallest transport limit (the relay's 16 MiB message cap;
//!   direct WebSocket allows 64 MiB). The limit is a cap, not chunking: a
//!   larger photo is refused and the client downsizes it. The encoded
//!   length is checked before anything is decoded.
//! - **Name:** chosen by the host (`photo-1.jpg`, ...). A client-supplied
//!   name is never read, so it cannot pick a path. The bytes are stored
//!   only as a row in the `attachments` table (SQLite blob), which
//!   `ON DELETE CASCADE`s with its chat message; nothing is written to
//!   disk under any name.
//! - **Retries:** a send names its `message_id`; [`send_once`] answers a
//!   repeat of a send that succeeded as already sent, removes what a failed
//!   send persisted so its retry really sends, and tells a copy that
//!   arrives mid-send to retry ([`SEND_IN_PROGRESS`]).
//!
//! The `attachments` of a plain `send_chat_message` or steer from another
//! device are checked in [`super::attachments`], which keeps the client's
//! name and claimed type once both are found good.

use std::collections::HashMap;
use std::sync::Mutex;

use base64::Engine as _;
use serde::Deserialize;

use super::OpsError;
use crate::db::Database;

/// Largest photo accepted, decoded: the desktop's image cap.
pub const MAX_PHOTO_BYTES: usize = 3_932_160;
/// Most photos on one message.
pub const MAX_PHOTOS: usize = 4;
/// Most photo bytes on one message, decoded (12 MiB as base64).
pub const MAX_TOTAL_PHOTO_BYTES: usize = 9 * 1024 * 1024;
/// Longest `message_id` accepted.
pub const MAX_MESSAGE_ID_LEN: usize = 128;

/// A photo as the client sends it. Only the bytes are read: a `filename`
/// or `media_type` the client adds is ignored.
#[derive(Debug, Clone, Deserialize)]
pub struct PhotoInput {
    pub data_base64: String,
}

/// A photo that passed every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Photo {
    /// From the bytes: `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
    pub media_type: &'static str,
    /// Host-chosen: `photo-<n>.<ext>`.
    pub filename: String,
    /// The client's base64, known to decode to these bytes.
    pub data_base64: String,
    pub size_bytes: usize,
}

/// The image type of `bytes` by its signature, with the file extension.
pub fn sniff_image(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("image/jpeg", "jpg"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(("image/gif", "gif"))
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

/// Longest base64 text that can decode to at most `bytes`.
pub(crate) fn max_encoded_len(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4
}

/// Check every photo; the first failure refuses the whole message.
pub fn validate_photos(inputs: &[PhotoInput]) -> Result<Vec<Photo>, OpsError> {
    if inputs.len() > MAX_PHOTOS {
        return Err(OpsError::Validation(format!(
            "Too many photos: {} (at most {MAX_PHOTOS} per message)",
            inputs.len()
        )));
    }
    let mut total = 0usize;
    let mut out = Vec::with_capacity(inputs.len());
    for (i, input) in inputs.iter().enumerate() {
        let n = i + 1;
        if input.data_base64.len() > max_encoded_len(MAX_PHOTO_BYTES) {
            return Err(too_large(n));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(input.data_base64.as_bytes())
            .map_err(|_| OpsError::Validation(format!("Photo {n} is not valid base64")))?;
        if bytes.len() > MAX_PHOTO_BYTES {
            return Err(too_large(n));
        }
        let Some((media_type, ext)) = sniff_image(&bytes) else {
            return Err(OpsError::Validation(format!(
                "Photo {n} is not a PNG, JPEG, GIF or WebP image"
            )));
        };
        total += bytes.len();
        if total > MAX_TOTAL_PHOTO_BYTES {
            return Err(OpsError::Validation(format!(
                "Photos too large together (at most {MAX_TOTAL_PHOTO_BYTES} bytes per message)"
            )));
        }
        out.push(Photo {
            media_type,
            filename: format!("photo-{n}.{ext}"),
            data_base64: input.data_base64.clone(),
            size_bytes: bytes.len(),
        });
    }
    Ok(out)
}

fn too_large(n: usize) -> OpsError {
    OpsError::Validation(format!(
        "Photo {n} is too large (at most {MAX_PHOTO_BYTES} bytes)"
    ))
}

/// The error a send gets while another copy of the same `message_id` is
/// still running. Retryable: once that copy finishes, a retry is answered
/// as sent (it reached the agent) or really sends (it failed).
pub const SEND_IN_PROGRESS: &str =
    "A send with this message_id is still in progress; retry in a moment";

/// The reply to a repeat of a photo send that already reached the agent.
pub fn duplicate_reply() -> serde_json::Value {
    serde_json::json!({ "ok": true, "duplicate": true })
}

/// What [`SendOnce::begin`] decided.
#[derive(Debug)]
pub enum Begin<'a> {
    /// Send it; the id is reserved until the guard is finished or dropped.
    Proceed(SendGuard<'a>),
    /// An earlier send of this message reached the agent.
    AlreadySent,
}

/// Holds a `message_id` reserved while its send runs.
#[derive(Debug)]
pub struct SendGuard<'a> {
    owner: &'a SendOnce,
    chat_session_id: String,
    message_id: String,
}

impl SendGuard<'_> {
    /// The send failed: remove the message (and, by cascade, its photos)
    /// if this send persisted it, so a retry sends again rather than
    /// being answered as already sent. [`SendOnce::begin`] proved the row
    /// absent before this send began, so a row now is this send's.
    pub fn discard_failed(self, db: &Database) {
        match db.chat_session_of_message(&self.message_id) {
            Ok(Some(chat)) if chat == self.chat_session_id => {
                if let Err(e) = db.delete_chat_message(&self.message_id) {
                    tracing::warn!(
                        target: "claudette::chat",
                        message_id = %self.message_id,
                        error = %e,
                        "failed to remove the message of a failed photo send"
                    );
                }
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(
                target: "claudette::chat",
                message_id = %self.message_id,
                error = %e,
                "failed to look up the message of a failed photo send"
            ),
        }
    }
}

impl Drop for SendGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.owner.in_flight.lock() {
            map.remove(&self.message_id);
        }
    }
}

/// Exactly-once sends keyed by the client's `message_id`.
///
/// A message is answered "already sent" only once a send of it returned
/// success (the core send returns after handing the prompt to the agent).
/// A failed send removes what it persisted, and a copy that arrives while
/// another is running gets [`SEND_IN_PROGRESS`].
#[derive(Debug, Default)]
pub struct SendOnce {
    /// message id -> chat id, for sends in progress.
    in_flight: Mutex<HashMap<String, String>>,
}

/// Check a client's `message_id` before anything else is done with the
/// request.
pub fn check_message_id(message_id: &str) -> Result<(), OpsError> {
    if message_id.trim().is_empty() || message_id.len() > MAX_MESSAGE_ID_LEN {
        return Err(OpsError::Validation(
            "message_id is required (at most 128 characters)".into(),
        ));
    }
    Ok(())
}

impl SendOnce {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserve `message_id` for a send to `chat_session_id`. The same
    /// text refuses an id used by any other chat, so a caller learns
    /// nothing about chats outside its scope beyond "taken".
    pub fn begin(
        &self,
        db: &Database,
        chat_session_id: &str,
        message_id: &str,
    ) -> Result<Begin<'_>, OpsError> {
        check_message_id(message_id)?;
        let in_use = || OpsError::Validation("message_id is already in use".into());
        let mut map = self
            .in_flight
            .lock()
            .map_err(|_| OpsError::Other("send guard poisoned".into()))?;
        if let Some(chat) = map.get(message_id) {
            return if chat == chat_session_id {
                Err(OpsError::Other(SEND_IN_PROGRESS.into()))
            } else {
                Err(in_use())
            };
        }
        match db.chat_session_of_message(message_id)? {
            Some(chat) if chat == chat_session_id => Ok(Begin::AlreadySent),
            Some(_) => Err(in_use()),
            None => {
                map.insert(message_id.to_string(), chat_session_id.to_string());
                Ok(Begin::Proceed(SendGuard {
                    owner: self,
                    chat_session_id: chat_session_id.to_string(),
                    message_id: message_id.to_string(),
                }))
            }
        }
    }
}

/// How [`send_once`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// `send` ran and succeeded.
    Sent,
    /// An earlier send of this message succeeded; `send` did not run.
    AlreadySent,
}

/// The desktop send path's error when the chat's agent session vanished
/// while it ran (`send.rs`, `ok_or("Session lost")`). The send path has no
/// typed error, and it uses this text both before and after it hands the
/// prompt to the agent. So it is treated as "may have reached the agent":
/// the persisted message is kept and a retry answers
/// [`SendOutcome::AlreadySent`] rather than risk running the prompt twice.
/// A source-guard test on the desktop side fails if the text changes.
pub const SESSION_LOST: &str = "Session lost";

/// Run `send` at most once per (`chat_session_id`, `message_id`): a repeat
/// of a successful send is [`SendOutcome::AlreadySent`]. A failed send
/// leaves nothing behind, so a retry runs `send` again, except
/// [`SESSION_LOST`], which keeps the message (see there).
pub async fn send_once<F, Fut>(
    once: &SendOnce,
    db_path: &std::path::Path,
    chat_session_id: &str,
    message_id: &str,
    send: F,
) -> Result<SendOutcome, OpsError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let guard = {
        let db = Database::open(db_path)?;
        match once.begin(&db, chat_session_id, message_id)? {
            Begin::AlreadySent => return Ok(SendOutcome::AlreadySent),
            Begin::Proceed(guard) => guard,
        }
    };
    match send().await {
        Ok(()) => Ok(SendOutcome::Sent),
        Err(e) if e == SESSION_LOST => {
            tracing::warn!(
                target: "claudette::chat",
                chat_session_id,
                "photo send lost its session; keeping the message so a retry is not run twice"
            );
            drop(guard);
            Err(OpsError::Other(e))
        }
        Err(e) => {
            match Database::open(db_path) {
                Ok(db) => guard.discard_failed(&db),
                Err(err) => tracing::warn!(
                    target: "claudette::chat",
                    error = %err,
                    "failed to open the database to clean up a failed photo send"
                ),
            }
            Err(OpsError::Other(e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::db::test_support::{make_chat_msg, make_repo, make_workspace};
    use crate::model::ChatRole;

    fn b64(bytes: &[u8]) -> PhotoInput {
        PhotoInput {
            data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        }
    }

    fn jpeg(len: usize) -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0];
        v.resize(len.max(4), 0);
        v
    }

    #[test]
    fn type_comes_from_the_bytes_and_the_host_names_the_file() {
        let png = b"\x89PNG\r\n\x1a\nrest".to_vec();
        let photos = validate_photos(&[b64(&jpeg(10)), b64(&png)]).unwrap();
        assert_eq!(photos[0].media_type, "image/jpeg");
        assert_eq!(photos[0].filename, "photo-1.jpg");
        assert_eq!(photos[1].media_type, "image/png");
        assert_eq!(photos[1].filename, "photo-2.png");
    }

    /// A client-supplied name or type is never read.
    #[test]
    fn client_name_and_type_are_ignored() {
        let input: PhotoInput = serde_json::from_value(serde_json::json!({
            "data_base64": base64::engine::general_purpose::STANDARD.encode(jpeg(8)),
            "filename": "../../etc/passwd",
            "media_type": "image/png",
        }))
        .unwrap();
        let photo = &validate_photos(&[input]).unwrap()[0];
        assert_eq!(photo.filename, "photo-1.jpg");
        assert_eq!(photo.media_type, "image/jpeg");
    }

    #[test]
    fn non_images_are_refused() {
        for bytes in [
            b"%PDF-1.7".to_vec(),
            b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
            b"\x00\x00\x00\x18ftypheic".to_vec(),
            b"hello".to_vec(),
        ] {
            let err = validate_photos(&[b64(&bytes)]).unwrap_err().to_string();
            assert!(err.contains("not a PNG"), "{err}");
        }
    }

    #[test]
    fn oversized_photo_is_refused() {
        assert!(validate_photos(&[b64(&jpeg(MAX_PHOTO_BYTES))]).is_ok());
        let err = validate_photos(&[b64(&jpeg(MAX_PHOTO_BYTES + 1))])
            .unwrap_err()
            .to_string();
        assert!(err.contains("too large"), "{err}");
    }

    /// Text far past the cap is refused on its length, before decoding.
    #[test]
    fn oversized_text_is_refused_before_decoding() {
        let input = PhotoInput {
            data_base64: "!".repeat(max_encoded_len(MAX_PHOTO_BYTES) + 1),
        };
        let err = validate_photos(&[input]).unwrap_err().to_string();
        assert!(err.contains("too large"), "{err}");
    }

    #[test]
    fn count_and_total_are_capped() {
        let small = || b64(&jpeg(10));
        let five: Vec<_> = (0..MAX_PHOTOS + 1).map(|_| small()).collect();
        assert!(
            validate_photos(&five)
                .unwrap_err()
                .to_string()
                .contains("Too many")
        );

        let big = || b64(&jpeg(MAX_PHOTO_BYTES));
        let err = validate_photos(&[big(), big(), big()])
            .unwrap_err()
            .to_string();
        assert!(err.contains("together"), "{err}");
    }

    /// The largest accepted request fits the relay's 16 MiB message cap.
    #[test]
    fn largest_request_fits_one_relay_message() {
        let encoded = max_encoded_len(MAX_TOTAL_PHOTO_BYTES);
        assert!(encoded + 64 * 1024 < crate::relay::session::frame::MAX_MESSAGE);
    }

    fn chat_db() -> (tempfile::TempDir, std::path::PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let db = Database::open(&path).unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "w1"))
            .unwrap();
        let chat = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        (dir, path, chat)
    }

    /// A fake core send: persists the message (as `send_chat_message`
    /// does before it starts the agent), then succeeds or fails.
    fn persist(path: &std::path::Path, id: &str) {
        let db = Database::open(path).unwrap();
        db.insert_chat_message(&make_chat_msg(&db, id, "w1", ChatRole::User, "hi"))
            .unwrap();
    }

    /// A send that succeeded is answered "already sent" and runs once.
    #[tokio::test]
    async fn a_successful_send_is_not_sent_again() {
        let (_d, path, chat) = chat_db();
        let once = SendOnce::new();
        let runs = AtomicUsize::new(0);
        for expected in [SendOutcome::Sent, SendOutcome::AlreadySent] {
            let out = send_once(&once, &path, &chat, "m1", || async {
                runs.fetch_add(1, Ordering::SeqCst);
                persist(&path, "m1");
                Ok(())
            })
            .await
            .unwrap();
            assert_eq!(out, expected);
        }
        assert_eq!(runs.into_inner(), 1);
        // The same id in another chat is refused, not reported as sent.
        let db = Database::open(&path).unwrap();
        assert!(once.begin(&db, "other-chat", "m1").is_err());
        assert!(once.begin(&db, &chat, "").is_err());
    }

    /// A send that failed after persisting leaves nothing, so the retry
    /// really sends.
    #[tokio::test]
    async fn a_retry_after_a_failure_past_persisting_sends_again() {
        let (_d, path, chat) = chat_db();
        let once = SendOnce::new();
        let err = send_once(&once, &path, &chat, "m1", || async {
            persist(&path, "m1");
            Err("Failed to spawn the agent".to_string())
        })
        .await
        .unwrap_err();
        assert!(err.to_string().contains("Failed to spawn"));
        let db = Database::open(&path).unwrap();
        assert_eq!(db.chat_session_of_message("m1").unwrap(), None);

        let runs = AtomicUsize::new(0);
        let out = send_once(&once, &path, &chat, "m1", || async {
            runs.fetch_add(1, Ordering::SeqCst);
            persist(&path, "m1");
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(out, SendOutcome::Sent);
        assert_eq!(runs.into_inner(), 1);
    }

    /// "Session lost" may come after the agent has the prompt, so the
    /// message is kept and a retry is answered as already sent, without
    /// running the send again.
    #[tokio::test]
    async fn a_lost_session_keeps_the_message_and_the_retry_is_a_duplicate() {
        let (_d, path, chat) = chat_db();
        let once = SendOnce::new();
        let runs = AtomicUsize::new(0);
        let err = send_once(&once, &path, &chat, "m1", || async {
            runs.fetch_add(1, Ordering::SeqCst);
            persist(&path, "m1");
            Err(SESSION_LOST.to_string())
        })
        .await
        .unwrap_err();
        assert_eq!(err.to_string(), SESSION_LOST);
        let db = Database::open(&path).unwrap();
        assert_eq!(
            db.chat_session_of_message("m1").unwrap(),
            Some(chat.clone())
        );

        let out = send_once(&once, &path, &chat, "m1", || async {
            runs.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(out, SendOutcome::AlreadySent);
        assert_eq!(runs.into_inner(), 1);
    }

    /// A copy arriving while the first runs is told to retry, never
    /// "already sent"; after the first fails, the retry sends.
    #[tokio::test]
    async fn an_in_flight_copy_is_told_to_retry_and_then_sends() {
        let (_d, path, chat) = chat_db();
        let once = SendOnce::new();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let first = send_once(&once, &path, &chat, "m1", || async {
            persist(&path, "m1");
            started_tx.send(()).unwrap();
            release_rx.await.unwrap();
            Err("spawn failed".to_string())
        });
        let second = async {
            started_rx.await.unwrap();
            let err = send_once(&once, &path, &chat, "m1", || async {
                panic!("a copy ran while the first was in flight")
            })
            .await
            .unwrap_err();
            assert_eq!(err.to_string(), SEND_IN_PROGRESS);
            release_tx.send(()).unwrap();
        };
        let (first, ()) = tokio::join!(first, second);
        assert!(first.is_err());
        let out = send_once(&once, &path, &chat, "m1", || async {
            persist(&path, "m1");
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(out, SendOutcome::Sent);
    }

    /// Racing copies of one send: exactly one runs.
    #[test]
    fn concurrent_copies_send_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        Database::open(&path).unwrap();
        let once = SendOnce::new();
        const COPIES: usize = 8;
        let proceeded = AtomicUsize::new(0);
        let asked = AtomicUsize::new(0);
        let barrier = std::sync::Barrier::new(COPIES);
        std::thread::scope(|s| {
            for _ in 0..COPIES {
                s.spawn(|| {
                    let db = Database::open(&path).unwrap();
                    barrier.wait();
                    let begin = once.begin(&db, "chat", "m1");
                    asked.fetch_add(1, Ordering::SeqCst);
                    if let Ok(Begin::Proceed(guard)) = begin {
                        proceeded.fetch_add(1, Ordering::SeqCst);
                        // Hold the reservation until every copy has asked.
                        while asked.load(Ordering::SeqCst) < COPIES {
                            std::thread::yield_now();
                        }
                        drop(guard);
                    }
                });
            }
        });
        assert_eq!(proceeded.into_inner(), 1);
    }
}
