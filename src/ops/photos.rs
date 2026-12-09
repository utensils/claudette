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
//! - **Retries:** a send names its `message_id`; [`SendOnce`] makes a
//!   repeat of the same id (a retry after reconnect, or two racing copies)
//!   a no-op instead of a second message.
//!
//! Desktop-host follow-up #1201 can reuse [`validate_photos`] for the plain
//! `send_chat_message` path.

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
fn max_encoded_len(bytes: usize) -> usize {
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

/// What [`SendOnce::begin`] decided.
#[derive(Debug)]
pub enum Begin<'a> {
    /// Send it; the id is reserved until the guard drops.
    Proceed(SendGuard<'a>),
    /// This chat already has the message, or a copy is being sent now.
    AlreadySent,
}

/// Holds a `message_id` reserved while its send runs.
#[derive(Debug)]
pub struct SendGuard<'a> {
    owner: &'a SendOnce,
    message_id: String,
}

impl Drop for SendGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.owner.in_flight.lock() {
            map.remove(&self.message_id);
        }
    }
}

/// Exactly-once sends keyed by the client's `message_id`.
#[derive(Debug, Default)]
pub struct SendOnce {
    /// message id -> chat id, for sends in progress.
    in_flight: Mutex<HashMap<String, String>>,
}

impl SendOnce {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserve `message_id` for a send to `chat_session_id`, unless the
    /// chat already holds that message or another send of it is running.
    /// An id that belongs to a different chat is refused.
    pub fn begin(
        &self,
        db: &Database,
        chat_session_id: &str,
        message_id: &str,
    ) -> Result<Begin<'_>, OpsError> {
        if message_id.trim().is_empty() || message_id.len() > MAX_MESSAGE_ID_LEN {
            return Err(OpsError::Validation(
                "message_id is required (at most 128 characters)".into(),
            ));
        }
        let in_use = || OpsError::Validation("message_id is already in use".into());
        let mut map = self
            .in_flight
            .lock()
            .map_err(|_| OpsError::Other("send guard poisoned".into()))?;
        if let Some(chat) = map.get(message_id) {
            return if chat == chat_session_id {
                Ok(Begin::AlreadySent)
            } else {
                Err(in_use())
            };
        }
        let existing = db.chat_session_of_message(message_id)?;
        match existing {
            Some(chat) if chat == chat_session_id => Ok(Begin::AlreadySent),
            Some(_) => Err(in_use()),
            None => {
                map.insert(message_id.to_string(), chat_session_id.to_string());
                Ok(Begin::Proceed(SendGuard {
                    owner: self,
                    message_id: message_id.to_string(),
                }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{make_chat_msg, setup_db_with_workspace};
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

    #[test]
    fn a_sent_message_is_not_sent_again() {
        let db = setup_db_with_workspace();
        let msg = make_chat_msg(&db, "m1", "w1", ChatRole::User, "hi");
        db.insert_chat_message(&msg).unwrap();
        let once = SendOnce::new();
        assert!(matches!(
            once.begin(&db, &msg.chat_session_id, "m1").unwrap(),
            Begin::AlreadySent
        ));
        // The same id in another chat is refused, not reported as sent.
        assert!(once.begin(&db, "other-chat", "m1").is_err());
        assert!(once.begin(&db, &msg.chat_session_id, "").is_err());
    }

    /// Racing copies of one send: exactly one proceeds; the id frees once
    /// that send finishes.
    #[test]
    fn concurrent_copies_send_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        Database::open(&path).unwrap();
        let once = SendOnce::new();
        use std::sync::atomic::{AtomicUsize, Ordering};
        const COPIES: usize = 8;
        let proceeded = AtomicUsize::new(0);
        let asked = AtomicUsize::new(0);
        let barrier = std::sync::Barrier::new(COPIES);
        std::thread::scope(|s| {
            for _ in 0..COPIES {
                s.spawn(|| {
                    let db = Database::open(&path).unwrap();
                    barrier.wait();
                    let begin = once.begin(&db, "chat", "m1").unwrap();
                    asked.fetch_add(1, Ordering::SeqCst);
                    if let Begin::Proceed(guard) = begin {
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
        let db = Database::open(&path).unwrap();
        assert!(matches!(
            once.begin(&db, "chat", "m1").unwrap(),
            Begin::Proceed(_)
        ));
    }
}
