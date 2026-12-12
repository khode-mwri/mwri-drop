# Design decisions

Why the implementation looks the way it does, including the places where the
obvious reading of a requirement conflicts with another requirement and
something had to give. Each entry states the tension, the decision, and what it
costs.

---

## 1. Per-chunk hashing rules out naive zero-copy

**The tension.** The specification asks for two things that fight each other:

- every 4 MiB chunk carries its own BLAKE3 digest, verified before writing, so
  a bad chunk is re-requested individually;
- the file-to-socket path should be zero-copy (`sendfile`, `TransmitFile`) on
  desktop.

`sendfile` moves bytes from a file descriptor to a socket **without the
application ever seeing them**. If the application never sees the bytes, it
cannot compute a digest over them. Taken naively, the two requirements are
mutually exclusive.

**What this build does.** Buffered reads everywhere. Correct, integrity-checked,
and measurably fast on loopback (211 MB/s at one stream), but not zero-copy.
Claiming zero-copy while hashing would be false.

**The design that resolves it.** Two passes over the file:

1. **Digest pass** — stream the file once, computing the BLAKE3 of each chunk.
   This is a sequential disk read, which is cheap relative to any network link
   (an NVMe SSD reads at ~2-3 GB/s; Wi-Fi delivers tens to hundreds of MB/s).
2. **Send pass** — `sendfile` each chunk range straight to the socket, with the
   pre-computed digest in the frame prologue.

Disk is read twice; the socket path is zero-copy; integrity is unchanged
because the digests are computed from the same bytes the kernel will send,
and the receiver still verifies every chunk and the whole file. This is the
right shape for a future version, and it is written down here so the next
person does not have to rediscover why the naive version cannot work.

Cost when implemented: roughly double the read I/O, plus a chunk-digest table
held in memory (32 bytes per 4 MiB chunk — 8 KiB per GiB, negligible).

---

## 2. More streams is slower on loopback, and that is expected

Measured: 211.6 MB/s at 1 stream, 199.1 at 4, 165.5 at 8.

On loopback the bottleneck is CPU and lock contention, not the link: extra
streams add writer-task contention and thread wakeups for no gain. A real
Wi-Fi link has the opposite profile — a single TCP stream rarely saturates a
5 GHz radio because of window limits and loss recovery — which is why the
protocol supports N streams at all.

**Decision:** keep the default at 4 streams, and say plainly in the README
that loopback does not justify it. The number that would is recorded by
`bench/run_wifi.sh` on two physical devices, and until that exists the
default is a reasonable convention, not a measured optimum.

---

## 3. CRC-32C on the header, BLAKE3 on the payload

A frame header is 16 bytes of structure. A checksum catches truncation and
bit-flips from resume bugs and middleboxes — a real bug class in protocol
implementations. It is not a MAC and provides no authentication.

Payload authenticity comes from BLAKE3 digests, which are independent of the
header checksum. Using CRC-32C for the header is honest about what it does;
using it for the payload would have been a security theatre shortcut.

---

## 4. A 6-digit code, plus a rate limit that is protocol-shaped

1,000,000 codes. Against an attacker with unlimited guesses that is nothing;
against one guess per connection attempt it is workable.

**Decision:** the receiver performs exactly one pairing attempt per listening
session and exits the pairing phase on failure, so an attacker gets roughly one
guess per receiver restart rather than a thousand per minute. Every handshake
step also carries a deadline, so an attacker cannot hold the state machine open
cheaply.

This is a protocol-level rate limit, not a network-level defence, and
[`SECURITY.md`](SECURITY.md) says so with the probability table rather than
implying that six digits are strong. A longer code or a persistent allow/deny
list is the v2 answer.

---

## 5. Android stages to app storage before MediaStore

`MediaStore` has no atomic rename and no filesystem path, but the protocol
depends on both: the partial file is renamed into place only after the
whole-file hash matches, and the resume manifest is a sidecar next to it.

**Decision:** the core writes into `filesDir/incoming`, then the Kotlin side
publishes each verified file into `MediaStore.Downloads` under
`Download/mwri-drop`.

**Cost:** peak disk use is about 2× one file during publication. Streaming
directly into MediaStore would require a chunk sink in the core, which is a
larger change than v1 justified.

---

## 6. The source is a trait, not a path

Android files arrive as `content://` URIs and frequently have no path at all —
the document may live in Drive or inside a zip. Rather than special-casing
Android in the engine, `SourceFile` holds a `FileReader`, with a `PathReader`
implementation for desktops and an FFI-backed one for SAF. The engine never
asks "where is this file", only "give me bytes 4 MiB..8 MiB".

This also made the sender simpler: one `read_at` call replaced per-stream file
handles and seek state.

---

## 7. QUIC is behind a flag and is not implemented

The specification is explicit: QUIC must not become the default unless real
Wi-Fi benchmarks beat TCP, and those need hardware. Wiring `quinn` in without
being able to measure it would produce a flag that sounds supported and is not.

**Decision:** `--transport quic` parses, prints a clear notice, and falls back
to TCP. [`TEST_MATRIX.md`](TEST_MATRIX.md) marks it **not implemented**, and
the CHANGELOG says the same. When it lands it inherits the same framing codec
and the same test matrix, because both transports carry identical frames.

---

## 8. Planning is side-effect free; consent gates every write

An early version created directories and pre-allocated partial files while
building the transfer plan — which happens before the receiver is asked to
accept. Declining a transfer left files behind (BUG-003).

**Decision:** planning reads (existing names, existing manifests) and never
writes. `prepare_destination` runs only after acceptance. A refused transfer
leaves the destination byte-for-byte unchanged, and a test proves it.

---

## 9. Finalisation is receiver-driven, so "sender failed" is not "file bad"

A file that the receiver verified and renamed is complete even if the sender
then lost its control connection. Treating those as the same thing produced a
flaky assertion that only passed on fast machines (BUG-005).

**Decision:** the invariant is *no corrupt final file*, not *no final file*.
Tests assert the hash, not the absence of the path.
