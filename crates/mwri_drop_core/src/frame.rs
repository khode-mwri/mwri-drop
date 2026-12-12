//! Versioned, length-prefixed binary framing.
//!
//! Wire layout of every frame (see `docs/PROTOCOL.md`):
//!
//! ```text
//! offset size field          notes
//! 0      4    magic          b"MWRD"
//! 4      2    proto_major    u16 big-endian
//! 6      1    frame_type     u8
//! 7      1    flags          u8, reserved — must be 0
//! 8      4    payload_len    u32 big-endian, <= MAX_PAYLOAD
//! 12     4    header_crc     CRC-32C over bytes 0..12
//! 16     N    payload        N == payload_len
//! ```
//!
//! The header is 16 bytes and is fixed: a peer can never send a header of a
//! different size, and the payload length is validated *before* any
//! allocation happens, so a malicious peer cannot force unbounded memory use.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::crc32c::crc32c;
use crate::error::{Error, Result};

pub const MAGIC: [u8; 4] = *b"MWRD";
pub const HEADER_LEN: usize = 16;
pub const PROTO_MAJOR: u16 = 1;
pub const PROTO_MINOR: u16 = 0;

/// Absolute ceiling for a single frame payload.
pub const MAX_PAYLOAD: u64 = 8 * 1024 * 1024;

/// Chunk size used by the transfer engine (4 MiB, per spec).
pub const CHUNK_SIZE: u64 = 4 * 1024 * 1024;

/// Every frame type on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FrameType {
    Hello = 0x01,
    HelloAck = 0x02,
    PairBegin = 0x03,
    PairResponse = 0x04,
    PairConfirm = 0x05,
    Manifest = 0x06,
    ManifestAck = 0x07,
    ChunkRequest = 0x08,
    ChunkData = 0x09,
    ChunkAck = 0x0A,
    FileHash = 0x0B,
    FileDone = 0x0C,
    TransferComplete = 0x0D,
    ResumeState = 0x0E,
    Ping = 0x0F,
    Pong = 0x10,
    Cancel = 0x11,
    Error = 0x12,
}

impl FrameType {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Per-type payload ceiling, always `<= MAX_PAYLOAD`.
    pub const fn max_payload(self) -> u64 {
        match self {
            // A chunk is CHUNK_SIZE bytes plus the 40-byte prologue
            // (u32 file index + u32 chunk index + 32-byte BLAKE3 digest).
            FrameType::ChunkData => CHUNK_SIZE + 40,
            // Large by nature: a manifest describes every file, and its
            // acknowledgement echoes every file name back. A tree of 10,000
            // small files produces a multi-megabyte MANIFEST_ACK, which used
            // to hit the 64 KiB default and fail the transfer with a bare
            // "early eof" (BUG-010). Still bounded by MAX_PAYLOAD, so a
            // hostile peer cannot make us allocate without limit.
            FrameType::Manifest | FrameType::ManifestAck | FrameType::ResumeState => MAX_PAYLOAD,
            _ => 64 * 1024,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            FrameType::Hello => "HELLO",
            FrameType::HelloAck => "HELLO_ACK",
            FrameType::PairBegin => "PAIR_BEGIN",
            FrameType::PairResponse => "PAIR_RESPONSE",
            FrameType::PairConfirm => "PAIR_CONFIRM",
            FrameType::Manifest => "MANIFEST",
            FrameType::ManifestAck => "MANIFEST_ACK",
            FrameType::ChunkRequest => "CHUNK_REQUEST",
            FrameType::ChunkData => "CHUNK_DATA",
            FrameType::ChunkAck => "CHUNK_ACK",
            FrameType::FileHash => "FILE_HASH",
            FrameType::FileDone => "FILE_DONE",
            FrameType::TransferComplete => "TRANSFER_COMPLETE",
            FrameType::ResumeState => "RESUME_STATE",
            FrameType::Ping => "PING",
            FrameType::Pong => "PONG",
            FrameType::Cancel => "CANCEL",
            FrameType::Error => "ERROR",
        }
    }
}

impl TryFrom<u8> for FrameType {
    type Error = Error;

    fn try_from(v: u8) -> Result<Self> {
        Ok(match v {
            0x01 => FrameType::Hello,
            0x02 => FrameType::HelloAck,
            0x03 => FrameType::PairBegin,
            0x04 => FrameType::PairResponse,
            0x05 => FrameType::PairConfirm,
            0x06 => FrameType::Manifest,
            0x07 => FrameType::ManifestAck,
            0x08 => FrameType::ChunkRequest,
            0x09 => FrameType::ChunkData,
            0x0A => FrameType::ChunkAck,
            0x0B => FrameType::FileHash,
            0x0C => FrameType::FileDone,
            0x0D => FrameType::TransferComplete,
            0x0E => FrameType::ResumeState,
            0x0F => FrameType::Ping,
            0x10 => FrameType::Pong,
            0x11 => FrameType::Cancel,
            0x12 => FrameType::Error,
            other => return Err(Error::UnknownFrameType(other)),
        })
    }
}

/// A decoded frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub proto_major: u16,
    pub frame_type: FrameType,
    pub flags: u8,
    pub payload_len: u32,
}

/// A fully decoded frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub frame_type: FrameType,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn new(frame_type: FrameType, payload: Vec<u8>) -> Result<Self> {
        if payload.len() as u64 > frame_type.max_payload() {
            return Err(Error::FrameTooLarge {
                len: payload.len() as u64,
                max: frame_type.max_payload(),
            });
        }
        Ok(Self {
            frame_type,
            payload,
        })
    }

    /// Serialize into a self-contained byte vector (header + payload).
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.payload.len());
        let hdr = encode_header(PROTO_MAJOR, self.frame_type, 0, self.payload.len() as u32);
        out.extend_from_slice(&hdr);
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    /// Decode a frame that is expected to occupy exactly `bytes`.
    ///
    /// A frame carrying a foreign major version is rejected here for the same
    /// reason `read_frame` rejects it: it is not a v1 frame, so treating it as
    /// one would mean re-encoding it into something it never was. (Found by the
    /// `frame_parser` fuzz target: a header with major 27210 decoded, then
    /// re-encoded as major 1, and the round-trip assertion caught the lie.)
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < HEADER_LEN {
            return Err(Error::Protocol(format!(
                "frame truncated: {} bytes < {} header bytes",
                bytes.len(),
                HEADER_LEN
            )));
        }
        let mut hbuf = [0u8; HEADER_LEN];
        hbuf.copy_from_slice(&bytes[..HEADER_LEN]);
        let (hdr, _) = decode_header(&hbuf)?;
        check_version(hdr.proto_major)?;
        let want = HEADER_LEN + hdr.payload_len as usize;
        if bytes.len() != want {
            return Err(Error::Protocol(format!(
                "frame length mismatch: header says {want}, buffer holds {}",
                bytes.len()
            )));
        }
        Ok(Frame {
            frame_type: hdr.frame_type,
            payload: bytes[HEADER_LEN..].to_vec(),
        })
    }
}

/// Build the 16-byte header, including its own CRC-32C.
pub fn encode_header(proto_major: u16, ty: FrameType, flags: u8, payload_len: u32) -> [u8; 16] {
    let mut h = [0u8; 16];
    h[0..4].copy_from_slice(&MAGIC);
    h[4..6].copy_from_slice(&proto_major.to_be_bytes());
    h[6] = ty.as_u8();
    h[7] = flags;
    h[8..12].copy_from_slice(&payload_len.to_be_bytes());
    let crc = crc32c(&h[0..12]);
    h[12..16].copy_from_slice(&crc.to_be_bytes());
    h
}

/// Validate and decode a 16-byte header.
pub fn decode_header(buf: &[u8; 16]) -> Result<(Header, u32)> {
    if buf[0..4] != MAGIC {
        let mut got = [0u8; 4];
        got.copy_from_slice(&buf[0..4]);
        return Err(Error::BadMagic {
            expected: MAGIC,
            got,
        });
    }

    let stored = u32::from_be_bytes([buf[12], buf[13], buf[14], buf[15]]);
    let computed = crc32c(&buf[0..12]);
    if stored != computed {
        return Err(Error::HeaderChecksum { stored, computed });
    }

    let proto_major = u16::from_be_bytes([buf[4], buf[5]]);
    let flags = buf[7];
    if flags != 0 {
        return Err(Error::InvalidFlags(flags));
    }

    let ty = FrameType::try_from(buf[6])?;
    let payload_len = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]);

    // Enforce both the global ceiling and the per-type ceiling *before* the
    // caller allocates anything.
    if payload_len as u64 > MAX_PAYLOAD {
        return Err(Error::FrameTooLarge {
            len: payload_len as u64,
            max: MAX_PAYLOAD,
        });
    }
    if payload_len as u64 > ty.max_payload() {
        return Err(Error::FrameTooLarge {
            len: payload_len as u64,
            max: ty.max_payload(),
        });
    }

    Ok((
        Header {
            proto_major,
            frame_type: ty,
            flags,
            payload_len,
        },
        stored,
    ))
}

/// Reject a peer whose major protocol version this build does not speak.
///
/// Minor versions are compatible by design: a v1.3 peer and a v1.0 peer can
/// talk, and features are negotiated by frame presence rather than by number.
pub fn check_version(peer_major: u16) -> Result<()> {
    if peer_major != PROTO_MAJOR {
        return Err(Error::UnsupportedVersion {
            peer: peer_major,
            supported: PROTO_MAJOR,
        });
    }
    Ok(())
}

/// Read one frame, enforcing a deadline on the whole operation.
///
/// The header is read first and validated; only then is the payload buffer
/// allocated, and never larger than the validated length.
pub async fn read_frame<R>(reader: &mut R, timeout: Duration) -> Result<Frame>
where
    R: AsyncRead + Unpin,
{
    let mut hbuf = [0u8; HEADER_LEN];
    tokio::time::timeout(timeout, reader.read_exact(&mut hbuf))
        .await
        .map_err(|_| Error::Timeout(timeout))??;

    let (hdr, _) = decode_header(&hbuf)?;

    // Version check happens here so an incompatible peer is rejected before
    // it can influence any allocation.
    check_version(hdr.proto_major)?;

    let mut payload = vec![0u8; hdr.payload_len as usize];
    if hdr.payload_len > 0 {
        tokio::time::timeout(timeout, reader.read_exact(&mut payload))
            .await
            .map_err(|_| Error::Timeout(timeout))??;
    }

    Ok(Frame {
        frame_type: hdr.frame_type,
        payload,
    })
}

/// Write one frame with a deadline. The header and payload are written as a
/// single logical unit; partial writes are handled by `write_all`.
pub async fn write_frame<W>(writer: &mut W, frame: &Frame, timeout: Duration) -> Result<()>
where
    W: AsyncWrite + Unpin,
{
    let bytes = frame.to_bytes()?;
    tokio::time::timeout(timeout, writer.write_all(&bytes))
        .await
        .map_err(|_| Error::Timeout(timeout))??;
    tokio::time::timeout(timeout, writer.flush())
        .await
        .map_err(|_| Error::Timeout(timeout))??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_roundtrip() {
        let h = encode_header(PROTO_MAJOR, FrameType::Hello, 0, 7);
        let (decoded, crc) = decode_header(&h).unwrap();
        assert_eq!(decoded.frame_type, FrameType::Hello);
        assert_eq!(decoded.payload_len, 7);
        assert_eq!(decoded.proto_major, PROTO_MAJOR);
        assert_eq!(crc, crc32c(&h[0..12]));
    }

    #[test]
    fn bad_magic_rejected() {
        let mut h = encode_header(PROTO_MAJOR, FrameType::Ping, 0, 0);
        h[0] = b'X';
        assert!(matches!(decode_header(&h), Err(Error::BadMagic { .. })));
    }

    #[test]
    fn corrupted_header_detected() {
        let mut h = encode_header(PROTO_MAJOR, FrameType::Ping, 0, 0);
        h[8] = 0xFF; // payload length tampered -> CRC no longer matches
        assert!(matches!(
            decode_header(&h),
            Err(Error::HeaderChecksum { .. })
        ));
    }

    #[test]
    fn oversized_payload_rejected_before_allocation() {
        // Craft a header claiming 4 GiB; CRC must be valid so the *size*
        // check is what rejects it.
        let mut h = [0u8; 16];
        h[0..4].copy_from_slice(&MAGIC);
        h[4..6].copy_from_slice(&PROTO_MAJOR.to_be_bytes());
        h[6] = FrameType::ChunkData.as_u8();
        h[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
        let crc = crc32c(&h[0..12]);
        h[12..16].copy_from_slice(&crc.to_be_bytes());
        assert!(matches!(
            decode_header(&h),
            Err(Error::FrameTooLarge { .. })
        ));
    }

    #[test]
    fn nonzero_flags_rejected() {
        let h = encode_header(PROTO_MAJOR, FrameType::Ping, 0b1, 0);
        assert!(matches!(decode_header(&h), Err(Error::InvalidFlags(1))));
    }

    #[test]
    fn unknown_frame_type_rejected() {
        let h = encode_header(PROTO_MAJOR, FrameType::Ping, 0, 0);
        let mut h2 = h;
        h2[6] = 0xEE;
        let crc = crc32c(&h2[0..12]);
        h2[12..16].copy_from_slice(&crc.to_be_bytes());
        assert!(matches!(
            decode_header(&h2),
            Err(Error::UnknownFrameType(0xEE))
        ));
    }

    #[test]
    fn foreign_major_version_rejected_before_reencoding() {
        // Regression for a crash the `frame_parser` fuzz target found: this
        // 16-byte header has a valid CRC, magic, flags and length, but major
        // version 27210. It used to decode, then re-encode as major 1, so the
        // round-trip assertion fired. It must now be rejected outright.
        let bytes: [u8; 16] = [
            0x4D, 0x57, 0x52, 0x44, 0x6A, 0x4A, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x11, 0x54,
            0x65, 0xEC,
        ];
        match Frame::from_bytes(&bytes) {
            Err(Error::UnsupportedVersion { peer, supported }) => {
                assert_eq!(peer, 27210);
                assert_eq!(supported, PROTO_MAJOR);
            }
            other => panic!("expected UnsupportedVersion, got {other:?}"),
        }
    }

    #[test]
    fn frame_roundtrip() {
        let f = Frame::new(FrameType::Ping, vec![1, 2, 3]).unwrap();
        let bytes = f.to_bytes().unwrap();
        assert_eq!(bytes.len(), HEADER_LEN + 3);
        assert_eq!(Frame::from_bytes(&bytes).unwrap(), f);
    }

    #[test]
    fn manifest_ack_holds_a_large_tree() {
        // Regression for BUG-010: a MANIFEST_ACK for 10,000 files is several
        // megabytes. It used to be capped at the 64 KiB default, so the
        // receiver failed to send it and the sender saw only "early eof".
        let ack = vec![b'x'; 4 * 1024 * 1024];
        assert!(
            Frame::new(FrameType::ManifestAck, ack.clone()).is_ok(),
            "a multi-megabyte MANIFEST_ACK must fit its own limit"
        );

        // Still bounded: one byte over MAX_PAYLOAD is rejected.
        let too_big = vec![0u8; MAX_PAYLOAD as usize + 1];
        assert!(matches!(
            Frame::new(FrameType::ManifestAck, too_big),
            Err(Error::FrameTooLarge { .. })
        ));
    }

    #[test]
    fn small_frames_stay_small() {
        // Widening the manifest limits must not widen everything.
        assert_eq!(FrameType::Ping.max_payload(), 64 * 1024);
        assert_eq!(FrameType::Hello.max_payload(), 64 * 1024);
        assert_eq!(FrameType::ChunkData.max_payload(), CHUNK_SIZE + 40);
    }

    #[test]
    fn per_type_limit_enforced_on_encode() {
        let too_big = vec![0u8; (64 * 1024) + 1];
        assert!(matches!(
            Frame::new(FrameType::Ping, too_big),
            Err(Error::FrameTooLarge { .. })
        ));
    }

    #[tokio::test]
    async fn async_roundtrip() {
        let (mut a, mut b) = tokio::io::duplex(4096);
        let f = Frame::new(FrameType::Manifest, b"hello".to_vec()).unwrap();
        write_frame(&mut a, &f, Duration::from_secs(5))
            .await
            .unwrap();
        let got = read_frame(&mut b, Duration::from_secs(5)).await.unwrap();
        assert_eq!(got, f);
    }

    #[tokio::test]
    async fn stalled_peer_times_out() {
        let (_a, mut b) = tokio::io::duplex(64);
        let err = read_frame(&mut b, Duration::from_millis(50))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Timeout(_)));
    }

    #[tokio::test]
    async fn future_major_version_rejected() {
        let (mut a, mut b) = tokio::io::duplex(64);
        let h = encode_header(99, FrameType::Hello, 0, 0);
        tokio::io::AsyncWriteExt::write_all(&mut a, &h)
            .await
            .unwrap();
        let err = read_frame(&mut b, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::UnsupportedVersion { peer: 99, .. }));
    }
}
