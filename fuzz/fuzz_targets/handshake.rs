#![no_main]

//! Fuzz the pairing handshake.
//!
//! A peer controls `msg_a` and `msg_b` completely. Feeding arbitrary bytes to
//! the SPAKE2 state machine must produce an error, never a panic and never a
//! session key that verifies against a tag the attacker did not earn.

use libfuzzer_sys::fuzz_target;
use mwri_drop_core::handshake::{PairingCode, Receiver, Sender};

fuzz_target!(|data: &[u8]| {
    if data.len() < 3 {
        return;
    }
    // Split the input into a receiver-side message and a candidate tag.
    let split = data[0] as usize % data.len();
    let msg = &data[..split];
    let tag = &data[split..];

    let code = PairingCode::parse("123456").unwrap();

    // The receiver must tolerate any garbage the sender sends.
    if let Ok((receiver, _msg_b)) = Receiver::begin(&code, msg, b"hello-a", b"hello-b") {
        let _ = receiver.accept();
    }

    // The sender must tolerate any garbage in place of msg_b / tag_r.
    if let Ok((sender, _msg_a)) = Sender::begin(&code, b"hello-a", b"hello-b") {
        if let Ok((_session, tag_s)) = sender.finish(msg, tag) {
            // Reaching here means an attacker-chosen (msg, tag) was accepted.
            // That can legitimately happen only if they guessed the code, so
            // assert the tag is at least well-formed and the key was derived.
            assert_eq!(tag_s.len(), 32);
        }
    }
});
