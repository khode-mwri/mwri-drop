# Security model

This document describes what mwri-drop protects against, what it explicitly
does not, and why. It is written to be read by someone deciding whether the
tool is appropriate for what they are about to send.

## Summary

| Property | Status in v1 |
| --- | --- |
| Payload integrity (no silent corruption) | **Guaranteed** — BLAKE3 per chunk and per whole file |
| Integrity of the control channel (headers) | **Guaranteed** — CRC-32C per frame header |
| Authenticity of the sender | **Guaranteed against a network attacker who does not know the code** |
| Pairing-code confidentiality on the wire | **Guaranteed** — SPAKE2 never transmits it |
| Payload confidentiality | **Not provided** — bytes are on the wire in clear |
| Protection from a malicious *receiver* who has your code | **Not provided** |
| Protection from someone reading the receiver's screen | **Not provided** |

**Send files accordingly.** On a network you do not trust — hotel Wi-Fi, a
co-working space, a cafe — assume a passive observer can read what you send.
If that matters, put the file in an encrypted container first. Nothing in this
tool stops you from doing that, and it is the honest recommendation.

## Assets

1. The **file contents** being transferred.
2. The **6-digit pairing code**, which is the only access control.
3. The **session key** derived from the code.
4. The **destination filesystem** — what may be written, and where.

## Adversaries

### A1 — Passive listener on the same network

Can capture every packet between sender and receiver, cannot modify traffic.

- **Can see:** the manifest (file names, sizes, timestamps), all file bytes,
  and the SPAKE2 handshake messages.
- **Cannot see:** the pairing code, in any form. SPAKE2 elements are
  independent of the password; recovering it requires solving a discrete log.
- **Cannot do:** inject a transfer, hijack one, or cause corruption — a chunk
  is never written without matching its BLAKE3 digest.

*Consequence: file names and contents are visible to a passive observer.*

### A2 — Active attacker who can inject and modify traffic

Additionally can spoof packets, replay messages, drop connections, and start
its own connections to the receiver.

- **Cannot authenticate without the code.** Confirmation tags require the
  session key, which requires the code.
- **Gets one guess per connection.** A wrong guess fails confirmation, and the
  receiver logs it. A new connection is needed for a new guess.
- **Cannot replay** a captured handshake: SPAKE2 messages are fresh per
  connection, and the confirmation transcript covers both handshake messages
  and both HELLO payloads.
- **Can deny service.** Overwhelming the receiver with connection attempts is
  a network-level attack we cannot prevent on a shared LAN.

*Consequence: to push a file, the attacker must guess a 6-digit code in the
window before the legitimate transfer starts.*

### A3 — The code-guessing problem, stated plainly

A 6-digit code has 10^6 = 1,000,000 possibilities. The spec asks for six
digits; that is what is implemented. Its strength depends entirely on how
many guesses an attacker can attempt:

| Guesses attempted | Chance of success | Realistic timeframe |
| --- | ---: | --- |
| 1 | 0.0001% | one connection |
| 100 | 0.01% | seconds, if unthrottled |
| 1,000 | 0.1% | under an hour, if unthrottled |
| 10,000 | 1% | if unthrottled, confidently |

**Therefore the receiver MUST throttle.** The receiver in this repository:

- accepts **one** pairing attempt per listening session by default, and exits
  the pairing phase on the first failure;
- performs each handshake step under a 30-second deadline, so an attacker
  cannot hold the state machine open cheaply;
- logs every failed attempt with the peer address (never the code).

An attacker is therefore limited to roughly one guess per receiver restart,
not a thousand per minute. This is a **rate limit based on protocol design**,
not a network-level defence; a determined local attacker who can trigger
receiver restarts has more options, and the honest answer is that a 6-digit
code cannot be made strong against unlimited guesses.

If you need stronger access control, that is a v2 feature request: longer
codes, or a persistent connection-level allow/deny list.

### A4 — The receiver, or anyone who can see its screen

Out of scope. If an attacker can read the receiver's screen, they have the
code, and this design — like every short-code design — is defeated. Physical
proximity and screen privacy are the mitigation.

### A5 — Malicious sender with a valid code

If someone has the code, they can send files. The receiver mitigates what
lands and where:

- **Path traversal is impossible**: absolute paths, `..`, drive prefixes, UNC
  paths and `~` are rejected before any write, and every resolved path is
  re-checked to be lexically inside the output directory.
- **Nothing is overwritten**: existing files are never replaced; a counter
  suffix is applied (`name (1).ext`).
- **The user sees the file list and total size** before accepting, unless
  `--yes` was passed explicitly.
- **Filesystem limits are checked up front**, so a FAT32 destination refuses a
  5 GiB file before transferring 5 GiB.

What a valid-code sender *can* still do: fill your disk (bounded by the
capacity check), send files with deceptive names (`invoice.pdf` that is
actually something else — extensions are never trusted for behaviour, and
never should be), and send a very large number of small files.

## What the pairing code protects, in one sentence

**It protects against a device on the same network pushing files without
human consent.** It does not make the transfer confidential, and it does not
survive a compromised receiver screen.

## Cryptography

| Purpose | Primitive | Notes |
| --- | --- | --- |
| PAKE | SPAKE2 (Ed25519 group) | via the `spake2` crate, the same construction used by magic-wormhole |
| Key confirmation | BLAKE3 keyed hash over a length-prefixed transcript | sender and receiver tags are domain-separated |
| Chunk integrity | BLAKE3, 256-bit, per 4 MiB chunk | digest travels with the chunk |
| Whole-file integrity | BLAKE3, 256-bit | verified by the receiver before rename |
| Header corruption detection | CRC-32C | **not** a security control; corruption detection only |
| Pairing code generation | OS RNG (`getrandom`), uniform over 000000–999999 | no `rand()` seeding, no time-based entropy |

### Why CRC-32C on the header and BLAKE3 on the payload?

The header is 16 bytes of structure. A checksum catches truncation and bit
flips caused by resume bugs or proxy mangling — a real class of bug in
protocol implementations — but it is not a MAC and provides no authentication.
Claiming otherwise would be worse than not having it. Payload authenticity
comes from BLAKE3 digests, which are unrelated to the header checksum.

### Why is the payload not encrypted?

Because the spec did not ask for it, and because adding encryption badly is
worse than documenting its absence clearly. Payload encryption is a natural
v2 feature: the session key already exists and is already authenticated, so
the missing piece is an AEAD layer over the data streams. Until then, this
document says plainly that LAN traffic is readable.

## Logging

The following are **never** logged, at any verbosity:

- the pairing code (the type redacts it in `Debug` and `Display`, so an
  accidental `{:?}` cannot leak it — see `handshake.rs`);
- the session key (same redaction);
- SPAKE2 private scalars or any key material;
- file contents.

What *is* logged: device names, addresses, file names and sizes, digests,
renames, failed pairing attempts, and error codes. All of it is information
the two endpoints already have.

## Anti-features, deliberately

- **No telemetry, analytics, crash reporting, or update pings.** Not enabled
  by a flag, not enabled by a build feature — absent from the dependency tree,
  and `deny.toml` bans the common offenders so it stays that way.
- **No network traffic except the LAN transfer.** No STUN, no relay, no
  rendezvous server, no DNS lookup for a service endpoint. mDNS is multicast
  on the local link only. The one non-LAN call is an optional
  `local_ip()` interface lookup, which reads the local routing table and sends
  no packets.
- **No automatic trust.** Discovery finds a receiver; it never authorises one.
  The code does that, and only the code.

## Supply chain

- `cargo audit` and `cargo deny` run on every push.
- Dependency versions are pinned in `Cargo.lock`; the lockfile is committed.
- Gradle dependency verification and `dependencyCheck` run in Android CI.
- No repository secrets are ever committed; keystores and certificates enter
  only through GitHub Actions secrets, and only for releases.

## Reporting

Open a private security advisory on the repository rather than a public issue.
