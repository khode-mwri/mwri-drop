//! The protocol test vectors, exercised against the public decoder.
//!
//! These same vectors ship to Android (`ProtocolVectors.kt`), so a frame this
//! test accepts is a frame the Android build accepts, byte for byte.

use mwri_drop_core::frame::{check_version, decode_header, Frame, FrameType, HEADER_LEN};
use mwri_drop_core::vectors::{Expect, VECTORS};

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("vector hex must be valid"))
        .collect()
}

/// Mirror of what `read_frame` does, minus the I/O: header, then version,
/// then the exact payload.
fn decode_like_network(bytes: &[u8]) -> Result<Frame, String> {
    if bytes.len() < HEADER_LEN {
        return Err("Protocol".into());
    }
    let mut hbuf = [0u8; HEADER_LEN];
    hbuf.copy_from_slice(&bytes[..HEADER_LEN]);
    let (hdr, _) = decode_header(&hbuf).map_err(|e| variant_name(&e))?;
    check_version(hdr.proto_major).map_err(|e| variant_name(&e))?;

    let want = HEADER_LEN + hdr.payload_len as usize;
    if bytes.len() != want {
        return Err("Protocol".into());
    }
    Ok(Frame {
        frame_type: hdr.frame_type,
        payload: bytes[HEADER_LEN..].to_vec(),
    })
}

fn variant_name(e: &mwri_drop_core::Error) -> String {
    use mwri_drop_core::Error::*;
    match e {
        BadMagic { .. } => "BadMagic",
        HeaderChecksum { .. } => "HeaderChecksum",
        FrameTooLarge { .. } => "FrameTooLarge",
        UnknownFrameType(_) => "UnknownFrameType",
        InvalidFlags(_) => "InvalidFlags",
        UnsupportedVersion { .. } => "UnsupportedVersion",
        _ => "Other",
    }
    .to_string()
}

#[test]
fn every_vector_holds() {
    assert!(!VECTORS.is_empty(), "no vectors loaded");
    for v in VECTORS {
        let bytes = unhex(v.hex);
        let got = decode_like_network(&bytes);

        match &v.expect {
            Expect::Error(want) => {
                let err = got.err().unwrap_or_else(|| {
                    panic!("vector {} should have been rejected with {want}", v.name)
                });
                assert_eq!(&err, want, "vector {} produced wrong error", v.name);
            }
            Expect::Frame {
                frame_type,
                payload_len,
            } => {
                let f = got.unwrap_or_else(|e| panic!("vector {} rejected: {e}", v.name));
                assert_eq!(
                    f.frame_type,
                    FrameType::try_from(type_code(frame_type)).unwrap(),
                    "vector {} frame type",
                    v.name
                );
                assert_eq!(
                    f.payload.len(),
                    *payload_len as usize,
                    "vector {} payload length",
                    v.name
                );

                // And the frame must re-encode to the identical bytes.
                let re = f.to_bytes().unwrap();
                assert_eq!(re, bytes, "vector {} did not round-trip", v.name);
            }
        }
    }
}

fn type_code(name: &str) -> u8 {
    match name {
        "HELLO" => 0x01,
        "HELLO_ACK" => 0x02,
        "PING" => 0x0F,
        "CHUNK_DATA" => 0x09,
        "MANIFEST" => 0x06,
        other => panic!("vector names unknown frame type {other}"),
    }
}

#[test]
fn vectors_cover_a_rejection_and_an_acceptance() {
    let rejects = VECTORS
        .iter()
        .filter(|v| matches!(v.expect, Expect::Error(_)))
        .count();
    let accepts = VECTORS.len() - rejects;
    assert!(rejects >= 3, "want several rejection vectors");
    assert!(accepts >= 2, "want several acceptance vectors");
}
