//! Plaintext framing inside the Noise session (`relay/PROTOCOL.md` §10.4):
//! a one-byte frame type, then a body. JSON messages larger than one frame
//! are split into `RPC_MORE` chunks ending with one `RPC_FINAL`.

use super::SessionError;

/// The last (or only) chunk of one JSON message.
pub const RPC_FINAL: u8 = 0x01;
/// A non-final chunk of one JSON message.
pub const RPC_MORE: u8 = 0x02;
/// One complete JSON control object.
pub const CONTROL: u8 = 0x03;
/// Empty: the sender rekeyed its sending direction after this frame.
pub const REKEY: u8 = 0x04;

/// Largest Noise transport message (snow's `MAXMSGLEN`), which is also the
/// relay's fixed pipe frame cap.
pub const MAX_CIPHERTEXT: usize = 65_535;
/// ChaChaPoly tag.
pub const TAG_LEN: usize = 16;
/// Largest plaintext of one frame.
pub const MAX_PLAINTEXT: usize = MAX_CIPHERTEXT - TAG_LEN;
/// Largest body of one frame (the plaintext minus the type byte).
pub const MAX_BODY: usize = MAX_PLAINTEXT - 1;
/// Largest reassembled JSON message.
pub const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// One decrypted frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    RpcChunk { last: bool, body: Vec<u8> },
    Control(Vec<u8>),
    Rekey,
}

impl Frame {
    /// Parse a decrypted plaintext. An unknown type is
    /// [`SessionError::UnknownFrame`].
    pub fn parse(plaintext: &[u8]) -> Result<Self, SessionError> {
        let Some((&kind, body)) = plaintext.split_first() else {
            return Err(SessionError::UnknownFrame(None));
        };
        Ok(match kind {
            RPC_FINAL => Frame::RpcChunk {
                last: true,
                body: body.to_vec(),
            },
            RPC_MORE => Frame::RpcChunk {
                last: false,
                body: body.to_vec(),
            },
            CONTROL => Frame::Control(body.to_vec()),
            REKEY if body.is_empty() => Frame::Rekey,
            other => return Err(SessionError::UnknownFrame(Some(other))),
        })
    }
}

/// Plaintext of one frame: the type byte, then the body.
pub fn plaintext(kind: u8, body: &[u8]) -> Vec<u8> {
    debug_assert!(body.len() <= MAX_BODY);
    let mut out = Vec::with_capacity(body.len() + 1);
    out.push(kind);
    out.extend_from_slice(body);
    out
}

/// Split one JSON message into frame plaintexts: zero or more `RPC_MORE`,
/// then one `RPC_FINAL`. An empty message is one empty `RPC_FINAL`.
pub fn chunk_message(json: &[u8]) -> Result<Vec<Vec<u8>>, SessionError> {
    if json.len() > MAX_MESSAGE {
        return Err(SessionError::MessageTooLarge);
    }
    if json.is_empty() {
        return Ok(vec![plaintext(RPC_FINAL, &[])]);
    }
    let chunks: Vec<&[u8]> = json.chunks(MAX_BODY).collect();
    let last = chunks.len() - 1;
    Ok(chunks
        .into_iter()
        .enumerate()
        .map(|(i, c)| plaintext(if i == last { RPC_FINAL } else { RPC_MORE }, c))
        .collect())
}

/// Reassembles chunks into messages, enforcing [`MAX_MESSAGE`] while it
/// accumulates (a peer cannot make it buffer past the cap).
#[derive(Debug, Default)]
pub struct Reassembler {
    buf: Vec<u8>,
}

impl Reassembler {
    /// Add one chunk. Returns the whole message on the final chunk.
    pub fn push(&mut self, last: bool, body: &[u8]) -> Result<Option<Vec<u8>>, SessionError> {
        if self.buf.len() + body.len() > MAX_MESSAGE {
            self.buf = Vec::new();
            return Err(SessionError::MessageTooLarge);
        }
        self.buf.extend_from_slice(body);
        Ok(last.then(|| std::mem::take(&mut self.buf)))
    }
}
