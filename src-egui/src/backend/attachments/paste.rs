//! The native pasteboard may carry a bitmap without a text representation.
//! Inspect its types only for a Paste in a focused draft. Decode on a worker.
use super::super::{Event, ToastKind, Worker, chat_ops};
use std::ffi::c_void;

type Receive = unsafe extern "C" fn(*mut c_void, *const u8, usize, u8);
unsafe extern "C" {
    fn claudette_chat_paste_revision() -> isize;
    fn claudette_chat_read_paste(revision: isize, result: *mut c_void, receive: Receive);
    fn claudette_chat_compress_photo(
        bytes: *const u8,
        count: usize,
        result: *mut c_void,
        receive: Receive,
    );
}

#[derive(Default)]
struct Payload {
    kind: u8,
    bytes: Vec<u8>,
}

unsafe extern "C" fn receive(result: *mut c_void, bytes: *const u8, count: usize, kind: u8) {
    // SAFETY: the two synchronous bridge calls below supply a unique
    // Payload and a non-empty Data buffer that both outlive this call.
    unsafe {
        let slot = &mut *result.cast::<Payload>();
        slot.kind = kind;
        slot.bytes = std::slice::from_raw_parts(bytes, count).to_vec();
    }
}

pub fn revision() -> Option<isize> {
    // SAFETY: no arguments or retained objects.
    let rev = unsafe { claudette_chat_paste_revision() };
    (rev >= 0).then_some(rev)
}

pub(super) fn compress(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut payload = Payload::default();
    // SAFETY: input slice and output slot remain live throughout the call.
    unsafe {
        claudette_chat_compress_photo(
            bytes.as_ptr(),
            bytes.len(),
            (&raw mut payload).cast(),
            receive,
        )
    };
    (!payload.bytes.is_empty()).then_some(payload.bytes)
}

enum Pasted {
    File(std::path::PathBuf),
    Bytes(chat_ops::ComposerAttachment),
}

fn read(revision: isize) -> Result<Pasted, String> {
    let mut payload = Payload::default();
    // SAFETY: as above, only a synchronous copy crosses the FFI boundary.
    unsafe { claudette_chat_read_paste(revision, (&raw mut payload).cast(), receive) };
    if payload.bytes.is_empty() {
        return Err("Could not read the attachment. Try pasting again.".into());
    }
    let (name, mime) = match payload.kind {
        0 => {
            let path = String::from_utf8(payload.bytes).map_err(|_| "Invalid file path")?;
            return Ok(Pasted::File(path.into()));
        }
        1 => ("pasted-image.png", "image/png"),
        2 => ("pasted-image.jpg", "image/jpeg"),
        3 => ("pasted-image.gif", "image/gif"),
        4 => ("pasted-image.webp", "image/webp"),
        5 => ("pasted-document.pdf", "application/pdf"),
        _ => return Err("Unsupported clipboard type".into()),
    };
    super::input::from_file(name.to_owned(), mime, payload.bytes).map(Pasted::Bytes)
}

pub async fn attach(w: &Worker, chat_session_id: String, revision: isize) {
    match super::super::blocking(move || read(revision))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r)
    {
        Ok(Pasted::File(path)) => chat_ops::attach_paths(w, chat_session_id, vec![path]).await,
        Ok(Pasted::Bytes(file)) => w.emitter.emit(Event::AttachmentsAdded {
            chat_session_id,
            files: vec![file],
        }),
        Err(e) => w.emitter.toast(ToastKind::Error, e),
    }
}
