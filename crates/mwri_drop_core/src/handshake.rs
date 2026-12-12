//! Pairing: a password-authenticated key exchange bound to the 6-digit code.
//!
//! The receiver shows a short code out of band (on its screen). The sender is
//! told the code by the person standing between the two machines. SPAKE2
//! turns that shared low-entropy secret into a high-entropy key **without
//! ever putting the code on the wire**, so:
//!
//! * a passive observer on the same Wi-Fi learns nothing that lets them
//!   recover the code;
//! * an active attacker gets exactly one guess per connection, and a wrong
//!   guess fails confirmation.
//!
//! What this does *not* protect against is documented in `docs/SECURITY.md`:
//! chiefly, someone who can already read the receiver's screen, and an
//! attacker guessing codes at high volume (see the rate-limit note there).

use rand::Rng;
use spake2::{Ed25519Group, Identity, Password, Spake2};

use crate::error::{Error, Result};

pub const CODE_DIGITS: usize = 6;
const ID_SENDER: &[u8] = b"mwri-drop-sender";
const ID_RECEIVER: &[u8] = b"mwri-drop-receiver";
const DOMAIN_TRANSCRIPT: &[u8] = b"mwri-drop/v1/transcript";
const DOMAIN_TAG_SENDER: &[u8] = b"mwri-drop/v1/confirm/sender";
const DOMAIN_TAG_RECEIVER: &[u8] = b"mwri-drop/v1/confirm/receiver";

/// A six-digit pairing code.
///
/// `Debug` and `Display` are redacted so a stray `{:?}` in a log can never
/// leak the code. Use [`PairingCode::as_str`] at the one place that must show
/// it to the user.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingCode([u8; CODE_DIGITS]);

impl PairingCode {
    /// Uniformly random code, drawn from the OS RNG.
    pub fn generate() -> Self {
        let mut rng = rand::rngs::OsRng;
        // `gen_range` over a u32 range is unbiased.
        let n: u32 = rng.gen_range(0..1_000_000);
        Self::from_number(n)
    }

    pub fn from_number(n: u32) -> Self {
        assert!(n < 1_000_000, "code out of range");
        let s = format!("{n:06}");
        let mut out = [0u8; CODE_DIGITS];
        out.copy_from_slice(s.as_bytes());
        Self(out)
    }

    /// Parse what a human typed. Surrounding whitespace is tolerated; anything
    /// that is not exactly six digits is rejected.
    pub fn parse(input: &str) -> Result<Self> {
        let t = input.trim();
        if t.len() != CODE_DIGITS {
            return Err(Error::Handshake(format!(
                "pairing code must be exactly {CODE_DIGITS} digits"
            )));
        }
        let mut out = [0u8; CODE_DIGITS];
        for (i, b) in t.bytes().enumerate() {
            if !b.is_ascii_digit() {
                return Err(Error::Handshake("pairing code must be digits only".into()));
            }
            out[i] = b;
        }
        Ok(Self(out))
    }

    /// The one method that exposes the code. Call it where you print it, and
    /// nowhere else.
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).expect("digits are valid UTF-8")
    }

    /// Password material for SPAKE2, domain-separated so a code is never used
    /// raw as a key.
    fn password(&self) -> Password {
        let mut p = Vec::with_capacity(32);
        p.extend_from_slice(b"mwri-drop/v1/pairing-code\0");
        p.extend_from_slice(&self.0);
        Password::new(&p)
    }
}

impl std::fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PairingCode(<redacted>)")
    }
}

impl std::fmt::Display for PairingCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// A confirmed session key. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionKey([u8; 32]);

impl SessionKey {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for SessionKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionKey(<redacted>)")
    }
}

/// Constant-time byte comparison, so confirmation cannot be attacked by
/// timing how long a mismatch takes to surface.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn transcript(msg_a: &[u8], msg_b: &[u8], hello_a: &[u8], hello_b: &[u8]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(DOMAIN_TRANSCRIPT);
    for part in [msg_a, msg_b, hello_a, hello_b] {
        h.update(&(part.len() as u64).to_be_bytes());
        h.update(part);
    }
    *h.finalize().as_bytes()
}

fn confirm_tag(key: &[u8; 32], domain: &[u8], transcript: &[u8; 32]) -> [u8; 32] {
    let mut input = Vec::with_capacity(domain.len() + 32);
    input.extend_from_slice(domain);
    input.extend_from_slice(transcript);
    *blake3::keyed_hash(key, &input).as_bytes()
}

// ---------------------------------------------------------------- sender

/// Sender half of the pairing exchange.
#[derive(Debug)]
pub struct Sender {
    spake: Option<Spake2<Ed25519Group>>,
    msg_a: Vec<u8>,
    hello_a: Vec<u8>,
    hello_b: Vec<u8>,
}

impl Sender {
    /// Start pairing. Returns the state and the SPAKE2 message to put in
    /// `PAIR_BEGIN`.
    pub fn begin(code: &PairingCode, hello_a: &[u8], hello_b: &[u8]) -> Result<(Self, Vec<u8>)> {
        let (spake, msg_a) = Spake2::<Ed25519Group>::start_a(
            &code.password(),
            &Identity::new(ID_SENDER),
            &Identity::new(ID_RECEIVER),
        );
        let state = Self {
            spake: Some(spake),
            msg_a: msg_a.clone(),
            hello_a: hello_a.to_vec(),
            hello_b: hello_b.to_vec(),
        };
        Ok((state, msg_a))
    }

    /// Consume the receiver's `PAIR_RESPONSE` and its confirmation tag.
    ///
    /// On success returns the session key and the tag to reply with. A wrong
    /// code makes the tag comparison fail, yielding [`Error::PairingRejected`].
    pub fn finish(self, msg_b: &[u8], tag_r: &[u8]) -> Result<(SessionKey, [u8; 32])> {
        let spake = self
            .spake
            .ok_or_else(|| Error::Handshake("sender already finished".into()))?;

        let key = spake
            .finish(msg_b)
            .map_err(|e| Error::Handshake(format!("SPAKE2 rejected peer message: {e}")))?;
        let mut k = [0u8; 32];
        k.copy_from_slice(&key);

        let t = transcript(&self.msg_a, msg_b, &self.hello_a, &self.hello_b);
        let expected_r = confirm_tag(&k, DOMAIN_TAG_RECEIVER, &t);
        if !ct_eq(&expected_r, tag_r) {
            return Err(Error::PairingRejected);
        }

        let tag_s = confirm_tag(&k, DOMAIN_TAG_SENDER, &t);
        Ok((SessionKey(k), tag_s))
    }
}

// -------------------------------------------------------------- receiver

/// Receiver half of the pairing exchange.
#[derive(Debug)]
pub struct Receiver {
    spake: Option<Spake2<Ed25519Group>>,
    msg_a: Vec<u8>,
    msg_b: Vec<u8>,
    hello_a: Vec<u8>,
    hello_b: Vec<u8>,
}

/// What the receiver holds after a successful key derivation, before the
/// sender's tag has been checked.
#[derive(Debug)]
pub struct PendingConfirmation {
    session: SessionKey,
    expected_tag_s: [u8; 32],
    pub tag_r: [u8; 32],
}

impl PendingConfirmation {
    /// Check the sender's `PAIR_CONFIRM`. Only after this returns `true` may
    /// the data connection carry a single byte.
    pub fn verify_sender(self, tag_s: &[u8]) -> Result<SessionKey> {
        if ct_eq(&self.expected_tag_s, tag_s) {
            Ok(self.session)
        } else {
            Err(Error::PairingRejected)
        }
    }
}

impl Receiver {
    /// Start pairing against the sender's message A.
    ///
    /// Returns the state and the SPAKE2 message B for `PAIR_RESPONSE`.
    pub fn begin(
        code: &PairingCode,
        msg_a: &[u8],
        hello_a: &[u8],
        hello_b: &[u8],
    ) -> Result<(Self, Vec<u8>)> {
        let (spake, msg_b) = Spake2::<Ed25519Group>::start_b(
            &code.password(),
            &Identity::new(ID_SENDER),
            &Identity::new(ID_RECEIVER),
        );
        let state = Self {
            spake: Some(spake),
            msg_a: msg_a.to_vec(),
            msg_b: msg_b.clone(),
            hello_a: hello_a.to_vec(),
            hello_b: hello_b.to_vec(),
        };
        Ok((state, msg_b))
    }

    /// Derive the session key and produce the tag to send in `PAIR_CONFIRM`.
    pub fn accept(self) -> Result<PendingConfirmation> {
        let spake = self
            .spake
            .ok_or_else(|| Error::Handshake("receiver already accepted".into()))?;

        let key = spake
            .finish(&self.msg_a)
            .map_err(|e| Error::Handshake(format!("SPAKE2 rejected peer message: {e}")))?;
        let mut k = [0u8; 32];
        k.copy_from_slice(&key);

        let t = transcript(&self.msg_a, &self.msg_b, &self.hello_a, &self.hello_b);
        let tag_r = confirm_tag(&k, DOMAIN_TAG_RECEIVER, &t);
        let tag_s = confirm_tag(&k, DOMAIN_TAG_SENDER, &t);

        Ok(PendingConfirmation {
            session: SessionKey(k),
            expected_tag_s: tag_s,
            tag_r,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello_s() -> Vec<u8> {
        br#"{"protocol":"1.0","device_name":"laptop"}"#.to_vec()
    }
    fn hello_r() -> Vec<u8> {
        br#"{"protocol":"1.0","device_name":"phone"}"#.to_vec()
    }

    #[test]
    fn matching_code_establishes_key() {
        let code = PairingCode::parse("123456").unwrap();
        let (s, msg_a) = Sender::begin(&code, &hello_s(), &hello_r()).unwrap();
        let (r, msg_b) = Receiver::begin(&code, &msg_a, &hello_s(), &hello_r()).unwrap();

        let pending = r.accept().unwrap();
        let tag_r = pending.tag_r;

        let (sender_key, tag_s) = s.finish(&msg_b, &tag_r).unwrap();
        let receiver_key = pending.verify_sender(&tag_s).unwrap();

        assert_eq!(sender_key.as_bytes(), receiver_key.as_bytes());
    }

    #[test]
    fn wrong_code_is_rejected() {
        let right = PairingCode::parse("123456").unwrap();
        let wrong = PairingCode::parse("123457").unwrap();

        let (s, msg_a) = Sender::begin(&wrong, &hello_s(), &hello_r()).unwrap();
        let (r, msg_b) = Receiver::begin(&right, &msg_a, &hello_s(), &hello_r()).unwrap();

        let pending = r.accept().unwrap();
        let err = s.finish(&msg_b, &pending.tag_r).unwrap_err();
        assert!(matches!(err, Error::PairingRejected));
    }

    #[test]
    fn tampered_sender_tag_rejected() {
        let code = PairingCode::parse("000000").unwrap();
        let (s, msg_a) = Sender::begin(&code, &hello_s(), &hello_r()).unwrap();
        let (r, msg_b) = Receiver::begin(&code, &msg_a, &hello_s(), &hello_r()).unwrap();
        let pending = r.accept().unwrap();
        let (_key, mut tag_s) = s.finish(&msg_b, &pending.tag_r).unwrap();

        tag_s[0] ^= 0xFF;
        assert!(pending.verify_sender(&tag_s).is_err());
    }

    #[test]
    fn tampered_hello_changes_transcript() {
        let code = PairingCode::parse("424242").unwrap();
        let (s, msg_a) = Sender::begin(&code, &hello_s(), &hello_r()).unwrap();
        // Receiver believes a different HELLO was exchanged.
        let (r, msg_b) = Receiver::begin(&code, &msg_a, b"tampered", &hello_r()).unwrap();
        let pending = r.accept().unwrap();
        assert!(s.finish(&msg_b, &pending.tag_r).is_err());
    }

    #[test]
    fn message_a_is_not_replayable_as_b() {
        let code = PairingCode::parse("111111").unwrap();
        let (s, msg_a) = Sender::begin(&code, &hello_s(), &hello_r()).unwrap();
        // The receiver is handed the sender's own message as if it were msg_b.
        let err = s.finish(&msg_a, &[0u8; 32]).unwrap_err();
        assert!(matches!(err, Error::Handshake(_) | Error::PairingRejected));
    }

    #[test]
    fn code_is_redacted_in_debug_and_display() {
        let code = PairingCode::parse("987654").unwrap();
        let dbg = format!("{code:?}");
        let disp = format!("{code}");
        assert!(!dbg.contains("987654"));
        assert!(!disp.contains("987654"));
        assert!(dbg.contains("redacted"));
        // The explicit accessor is the only way to see it.
        assert_eq!(code.as_str(), "987654");
    }

    #[test]
    fn session_key_is_redacted() {
        let code = PairingCode::parse("135790").unwrap();
        let (s, msg_a) = Sender::begin(&code, &hello_s(), &hello_r()).unwrap();
        let (r, msg_b) = Receiver::begin(&code, &msg_a, &hello_s(), &hello_r()).unwrap();
        let pending = r.accept().unwrap();
        let (key, tag_s) = s.finish(&msg_b, &pending.tag_r).unwrap();
        let _ = pending.verify_sender(&tag_s).unwrap();
        assert!(format!("{key:?}").contains("redacted"));
    }

    #[test]
    fn parse_validation() {
        assert!(PairingCode::parse("123456").is_ok());
        assert!(PairingCode::parse(" 123456 ").is_ok());
        assert!(PairingCode::parse("12345").is_err());
        assert!(PairingCode::parse("1234567").is_err());
        assert!(PairingCode::parse("12345a").is_err());
        assert!(PairingCode::parse("").is_err());
        assert!(PairingCode::parse("١٢٣٤٥٦").is_err()); // Arabic-Indic digits
    }

    #[test]
    fn generated_codes_are_six_digits_and_vary() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            let c = PairingCode::generate();
            assert_eq!(c.as_str().len(), 6);
            assert!(c.as_str().bytes().all(|b| b.is_ascii_digit()));
            seen.insert(c.as_str().to_string());
        }
        assert!(seen.len() > 190, "codes should not repeat much");
    }

    #[test]
    fn from_number_pads() {
        assert_eq!(PairingCode::from_number(7).as_str(), "000007");
        assert_eq!(PairingCode::from_number(999999).as_str(), "999999");
    }

    #[test]
    fn ct_eq_behaviour() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
    }
}
