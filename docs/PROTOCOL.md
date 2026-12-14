# mwri-drop wire protocol — version 1.0

Status: **normative**. Changes to this document require a protocol version bump.
Machine-generated test vectors live in [`PROTOCOL_VECTORS.generated.md`](PROTOCOL_VECTORS.generated.md),
produced by `tools/gen_vectors.py`, which is also the source of the Rust and
Android conformance tests.

---

## 1. Design constraints

| Constraint | How the protocol satisfies it |
| --- | --- |
| Files of tens of GB | Every size/offset is `u64`; no field is 32-bit where it could overflow |
| Byte-for-byte integrity | BLAKE3 per chunk **and** per whole file, verified by the receiver |
| No unbounded memory | Payload length is validated *before* allocation; header and payload ceilings are fixed |
| Malicious peer cannot hang us | Every read and every handshake step has a deadline |
| Random LAN device cannot push files | The pairing code is bound into a PAKE (SPAKE2); the code is never transmitted |
| Resume after a kill | A sidecar manifest records only *verified* chunk indices |

## 2. Versioning

The protocol has a major and a minor version. The major version is carried in
every frame header, so a peer speaking a different major is rejected on the
very first frame it sends — before it can influence any allocation.

* **Major** changes are incompatible. Peers reject each other with
  `UnsupportedVersion`.
* **Minor** changes are additive: new frame types, new flags, new optional
  JSON fields. A v1.0 peer ignores frames it does not recognise *only* where
  this document says so explicitly; every frame type defined here must be
  understood.

This document specifies **major 1, minor 0**.

## 3. Frame format

Every frame is a 16-byte header followed by `payload_len` bytes.

| Offset | Size | Field | Notes |
| ---: | ---: | --- | --- |
| 0 | 4 | `magic` | ASCII `MWRD` = `4D 57 52 44` |
| 4 | 2 | `proto_major` | `u16` big-endian |
| 6 | 1 | `frame_type` | see §4 |
| 7 | 1 | `flags` | reserved, **must be 0** in v1 |
| 8 | 4 | `payload_len` | `u32` big-endian |
| 12 | 4 | `header_crc` | CRC-32C over bytes 0..12 inclusive |
| 16 | N | `payload` | exactly `payload_len` bytes |

### 3.1 Checksum

CRC-32C (Castagnoli), reflected, init `0xFFFFFFFF`, final XOR `0xFFFFFFFF`,
polynomial reversed `0x82F63B78`. Reference: `CRC-32C("123456789") = 0xE3069283`.

The checksum covers **the header only**, not the payload. Payload integrity is
the job of the BLAKE3 digests in §6 — a CRC is a corruption detector for the
header, not a cryptographic guarantee, and pretending otherwise would invite
the wrong threat model.

### 3.2 Hard limits

| Limit | Value | Enforced |
| --- | ---: | --- |
| Header size | 16 bytes, always | fixed by format; never negotiated |
| Maximum payload, any frame | 8 MiB (8 388 608 B) | on decode, before allocation |
| Maximum payload, `CHUNK_DATA` | 4 MiB + 40 B | on decode, before allocation |
| Maximum payload, `MANIFEST`, `MANIFEST_ACK`, `RESUME_STATE` | 8 MiB | on decode, before allocation |
| Maximum payload, all other types | 64 KiB | on decode, before allocation |

`MANIFEST` and `MANIFEST_ACK` describe **every file** in a transfer and echo
every destination name back, so they scale with the file count: a directory of
10,000 small files produces a multi-megabyte frame. Capping them at the 64 KiB
default broke exactly that case (see `docs/BUGS.md` BUG-010), which is why they
are allowed the full 8 MiB. The global ceiling still applies, so a hostile peer
cannot force an unbounded allocation.

Implementations **must not** assume a 64 KiB manifest. They may assume it never
exceeds 8 MiB, and must still reject anything larger without allocating.

### 3.3 Timeouts

Implementations **must** apply a deadline to every read and to every handshake
step. The reference implementation defaults to:

| Phase | Deadline |
| --- | ---: |
| Handshake step (each) | 30 s |
| Frame read on an idle control connection | 120 s |
| Frame read while a chunk is in flight | 60 s |

A peer that misses a deadline is dropped; the transfer becomes resumable
rather than hanging forever.

## 4. Frame types

| Code | Name | Payload encoding |
| ---: | --- | --- |
| `0x01` | `HELLO` | JSON (§5.1) |
| `0x02` | `HELLO_ACK` | JSON (§5.1) |
| `0x03` | `PAIR_BEGIN` | binary: SPAKE2 message A (§5.2) |
| `0x04` | `PAIR_RESPONSE` | binary: SPAKE2 message B (§5.2) |
| `0x05` | `PAIR_CONFIRM` | binary: 32-byte confirmation tag (§5.3) |
| `0x06` | `MANIFEST` | JSON (§6.1) |
| `0x07` | `MANIFEST_ACK` | JSON (§6.2) |
| `0x08` | `CHUNK_REQUEST` | binary, 8 bytes (§6.3) |
| `0x09` | `CHUNK_DATA` | binary, 36 + N bytes (§6.4) |
| `0x0A` | `CHUNK_ACK` | binary, 9 bytes (§6.5) |
| `0x0B` | `FILE_HASH` | binary, 40 bytes (§6.6) |
| `0x0C` | `FILE_DONE` | binary, 5 bytes (§6.7) |
| `0x0D` | `TRANSFER_COMPLETE` | JSON (§6.8) |
| `0x0E` | `RESUME_STATE` | JSON (§6.9) |
| `0x0F` | `PING` | empty |
| `0x10` | `PONG` | empty |
| `0x11` | `CANCEL` | JSON `{"reason": "..."}` |
| `0x12` | `ERROR` | JSON (§7) |

An unknown `frame_type` code is a **fatal** protocol violation in v1.

## 5. Connection lifecycle

```
sender                          receiver
  |---- TCP connect ------------->|        (control connection)
  |---- HELLO ------------------->|
  |<--- HELLO_ACK ----------------|
  |---- PAIR_BEGIN (spake A) ---->|
  |<--- PAIR_RESPONSE (spake B) --|
  |<--- PAIR_CONFIRM (tag_r) -----|
  |---- PAIR_CONFIRM (tag_s) ---->|
  |                              |        session key established
  |---- MANIFEST ---------------->|
  |<--- MANIFEST_ACK (+ resume) --|
  |                              |        N data connections opened
  |<======== CHUNK_DATA =========>|        parallel, disjoint chunk sets
  |---- FILE_HASH --------------->|
  |<--- FILE_DONE ----------------|
  |---- TRANSFER_COMPLETE ------->|
  |<--- TRANSFER_COMPLETE --------|
```

### 5.1 `HELLO` / `HELLO_ACK`

JSON, at most 64 KiB.

```json
{ "protocol": "1.0", "app": "mwri-drop 0.1.0", "platform": "windows", "device_name": "DESKTOP-7F2A" }
```

`HELLO_ACK` has the same shape plus `"code_required": true`, which tells the
sender it must run the pairing step. `device_name` is display-only and is
**never** used to build a filesystem path.

### 5.2 `PAIR_BEGIN` / `PAIR_RESPONSE`

The sender runs SPAKE2 as Alice with the pairing code as the password; the
receiver runs SPAKE2 as Bob with the same code. Roles are also bound as
identities (`"mwri-drop-sender"` and `"mwri-drop-receiver"`) so a reflected
message cannot be replayed against the other side.

The pairing code is **never** sent, in any form. A passive observer sees only
SPAKE2 elements, from which the code is not recoverable; an active attacker
gets exactly one guess per connection attempt, and wrong guesses are rejected
by confirmation failure. See `docs/SECURITY.md` for the full threat model,
including what this does *not* protect against.

### 5.3 Confirmation

Both sides derive a 32-byte transcript hash:

```
transcript = BLAKE3( "mwri-drop/v1/transcript"
                     || len(msg_a) || msg_a
                     || len(msg_b) || msg_b
                     || len(hello_a) || hello_a
                     || len(hello_b) || hello_b )
tag_s = keyed_hash(key = K, input = "mwri-drop/v1/confirm/sender"   || transcript)
tag_r = keyed_hash(key = K, input = "mwri-drop/v1/confirm/receiver" || transcript)
```

where `K` is the SPAKE2 output key and `keyed_hash` is BLAKE3 in keyed mode.
The receiver sends `tag_r` first; the sender verifies it, then sends `tag_s`;
the receiver verifies it. A wrong pairing code makes both tags fail.

## 6. Transfer

### 6.1 `MANIFEST` (sender → receiver)

```json
{
  "transfer_id": "9f3c...64 hex chars",
  "files": [
    {
      "rel_path": "photos/2024/img.jpg",
      "size": 5368709120,
      "mtime_unix_nanos": 1733000000000000000,
      "mode": 420,
      "chunk_size": 4194304,
      "chunk_count": 1280,
      "digest": "hex BLAKE3 of the whole file"
    }
  ]
}
```

`rel_path` uses `/` as the separator on the wire regardless of the sender OS.
`mode` is the Unix permission mask, or `null` where the sender has no such
concept (Windows, SAF URIs). `mtime_unix_nanos` is `null` when unknown.

**Files are opaque bytes.** No extension, MIME type, or content inspection may
change how a file is transferred.

### 6.2 `MANIFEST_ACK` (receiver → sender)

```json
{
  "accepted": true,
  "reason": null,
  "data_port": 47821,
  "data_token": "hex 32 bytes",
  "files": [
    { "rel_path": "photos/2024/img.jpg", "final_name": "img.jpg", "verified": [0, 1, 2] }
  ]
}
```

`final_name` is the name the receiver actually chose after sanitizing
reserved names, case collisions and truncation — the sender logs it so the
user can find the file. `verified` lists chunks already on disk from a
previous attempt; the sender must not send those again.

`accepted: false` with a `reason` aborts cleanly before any byte moves (used
for "FAT32 cannot hold a 5 GiB file", "not enough free space", "user declined").

### 6.3 `CHUNK_REQUEST` (receiver → sender)

8 bytes: `u32 file_index | u32 chunk_index`. Sent when a chunk failed
verification, so only that chunk is re-sent.

### 6.4 `CHUNK_DATA` (either direction)

```
offset size field
0      4    file_index   u32 BE
4      4    chunk_index  u32 BE
8      32   digest       BLAKE3 of the bytes that follow
40     N    bytes        chunk payload, N <= 4 MiB
```

The digest travels **with** the chunk so the receiver can verify before
writing, without trusting any earlier message. A mismatch triggers a
`CHUNK_REQUEST` for that index alone.

### 6.5 `CHUNK_ACK`

9 bytes: `u32 file_index | u32 chunk_index | u8 status`, where status is
`0` = verified and written, `1` = digest mismatch (retry), `2` = write failed
(fatal for this file).

### 6.6 `FILE_HASH` (sender → receiver)

40 bytes: `u32 file_index | 32-byte BLAKE3 of the whole file`. Sent after the
sender believes every chunk of that file has been acknowledged.

### 6.7 `FILE_DONE` (receiver → sender)

5 bytes: `u32 file_index | u8 status` (`0` = verified and renamed into place,
`1` = hash mismatch, file remains partial and resumable).

### 6.8 `TRANSFER_COMPLETE`

JSON `{"ok": true}` once every file reached `status = 0`. The receiver only
sends this — and the sender only reports success — when the whole-file hash
matched. Chunk-level success is never reported as transfer success.

### 6.9 `RESUME_STATE`

Used when the sender reconnects to an existing transfer. JSON:

```json
{ "transfer_id": "9f3c...", "files": [ { "rel_path": "a.bin", "verified": [0,1,2] } ] }
```

If the `transfer_id` does not match the manifest the sender is about to send,
the receiver treats it as a new transfer.

## 7. Errors

`ERROR` carries `{"code": "...", "message": "...", "resumable": true|false}`.

**A receiver that fails after it has already acknowledged the manifest must send
`ERROR` before closing the connection.** Dropping the socket silently leaves
the sender able to report only an unexpected EOF, which is unactionable: the
receiver is the only side that knows the destination was read-only, or that a
path was refused. Implementations should send it best-effort with a short
deadline so that a peer which is already gone cannot stall shutdown, and the
sender must treat `ERROR` arriving where another frame was expected as that
error rather than as a protocol violation.

| Code | Meaning | Resumable |
| --- | --- | --- |
| `unsupported_version` | Major version mismatch | no |
| `pairing_rejected` | Confirmation tag did not verify | no (one retry allowed) |
| `destination_too_small` | Filesystem cannot hold a file | no |
| `unsafe_path` | Path failed validation | no |
| `disk_full` | Out of space mid-transfer | yes |
| `destination_busy` | File locked by antivirus/indexer | yes |
| `io_error` | Receiver could not read or write a path (read-only directory, refused path, volume full without ENOSPC) | yes |
| `source_changed` | Source file mutated during transfer | yes |
| `timeout` | Peer exceeded a deadline | yes |
| `cancelled` | Either side cancelled | yes |

A receiver **must** treat an unknown error code as fatal and non-resumable
rather than guessing.

## 8. Chunking

* Chunk size: 4 MiB (4 194 304 bytes), fixed in v1.
* `chunk_count = ceil(size / chunk_size)`, and `0` for an empty file.
* Chunk `i` covers `[i * chunk_size, min((i+1) * chunk_size, size))`.
* Empty files transfer zero chunks but **do** transfer their metadata and
  their BLAKE3 digest (`af1349b9...`, the hash of the empty string), so an
  empty file is verified like any other.

## 9. Resume

A receiver keeps, next to the destination file:

* `<name>.mwridrop-partial` — the bytes, written at absolute offsets.
* `<name>.mwridrop-manifest.json` — the verified chunk set.

A chunk index enters the manifest **only after** its BLAKE3 matched and the
bytes were written. Therefore every entry can be trusted on resume, and the
protocol invariant holds: *a verified chunk is never sent twice*.

The partial file is renamed to its final name atomically, and only after the
whole-file hash matched. A crash at any point leaves a resumable state, never
a file that looks complete but is not.

## 11. Transports

The protocol above is **transport-independent**. The same frames, the same
handshake, the same chunk framing and the same verification cross either
transport; only the plumbing that moves bytes differs.

### 11.1 TCP (default)

One control connection, then N additional TCP connections to the `data_port`
announced in `MANIFEST_ACK`. Each data connection begins with a 36-byte
preamble: the 32-byte `data_token` followed by the stream's `u32` id.

### 11.2 QUIC (`--transport quic`)

One QUIC connection carries everything:

* the **first** bidirectional stream the client opens is the control channel;
* the next N bidirectional streams carry the same 36-byte preamble and then the
  same chunk frames.

`MANIFEST_ACK.data_port` is `0` on QUIC, because the streams live on a
connection that already exists. A sender **must** ignore that field when it is
using QUIC and read `streams` instead.

The QUIC connection is authenticated by TLS with an **ephemeral self-signed
certificate**, and the client does not verify it. This is safe *only* because
TLS is not what authenticates this protocol: the pairing code runs SPAKE2 on
the control stream, and a peer without it cannot produce valid confirmation
tags regardless of its certificate. See `docs/SECURITY.md`.

Because QUIC encrypts what it carries, the QUIC path also gives payload
confidentiality that the TCP path does not.

## 12. Conformance

An implementation conforms to v1.0 if it passes:

1. Every vector in [`PROTOCOL_VECTORS.generated.md`](PROTOCOL_VECTORS.generated.md).
2. The rejection vectors specifically — accepting a frame with a bad CRC,
   bad magic, non-zero flags, unknown frame type, oversized payload, or future
   major version is a conformance failure, not a warning.
3. A round trip with any other conforming implementation, in both directions.
