# Bug log

Every bug found during development, with the symptom, the root cause, the fix,
and the test that now covers it. Bugs are listed newest-first.

The rule this log follows: **fix the root cause, not the symptom.** A fix that
makes the failing test pass without explaining *why* the bug existed is not a
fix.

---

## BUG-004 — Truncation could leave a Windows-illegal name

**Area:** path safety / destination name handling
**Debug pass:** 2 (property testing)
**Severity:** high — silent data loss risk, exactly the failure mode the spec
forbids

**Symptom.** A file whose name is longer than 255 bytes could arrive on Windows
with a name ending in `.` or a space. Windows silently strips those on create,
so the file would be stored under a different name than the one logged, and a
second file could then collide with it.

**Root cause.** `sanitize_component` applied the Windows cleanup rules (trim
trailing dots/spaces, reject device names) **before** truncating to 255 bytes.
Truncation then reintroduced exactly the characters the cleanup had removed.
The ordering made the two rules fight each other.

**Found by.** `sanitize_always_yields_a_usable_component`, a proptest that
generates arbitrary names. It shrank to a 300-byte input whose 255-byte
truncation landed on a `.`.

**Fix.** Run the Windows cleanup *after* truncation as well, and re-check the
device-name rule there. Added a final length guard so the post-truncation
cleanup cannot itself exceed the cap.

**Regression test.** `truncated_name_never_ends_with_dot_or_space` (unit), plus
the property test that found it, plus `sanitize_is_idempotent`.

---

## BUG-003 — Receiver wrote to the destination before the user consented

**Area:** transfer engine / confirmation flow
**Debug pass:** 1 (integration testing)
**Severity:** high — a declined transfer left files behind

**Symptom.** Declining a transfer still created the destination directory and
a `.mwridrop-partial` file for every file in the manifest.

**Root cause.** `build_plan` created directories and pre-allocated partial
files while *planning*, and planning happens before the confirmation callback
is consulted. The side effect was in the wrong place in the lifecycle.

**Found by.** `declined_transfer_writes_nothing`, which asserts the
destination is empty after a refusal.

**Fix.** Made planning strictly side-effect free and introduced
`prepare_destination`, which runs only after acceptance. Planning still reads
(existing names, existing manifests) because it must — it just never writes.

**Regression test.** `declined_transfer_writes_nothing`,
`unauthenticated_peer_writes_nothing`.

---

## BUG-002 — Empty files never existed, so their hash check failed

**Area:** transfer engine / file creation
**Debug pass:** 1 (integration testing)
**Severity:** high — 0-byte files are explicitly required to work

**Symptom.** A transfer containing only an empty file failed with
`i/o error: early eof`. The receiver closed the control connection because it
could not hash a file that did not exist.

**Root cause.** Partial files were created lazily on the first chunk write. An
empty file has zero chunks, so it was never created — but the whole-file
verification step still tried to hash it.

**Found by.** `empty_file_alone_transfers`.

**Fix.** Pre-allocate every partial file in `prepare_destination`, at its final
size, before any chunk is requested. This also makes "destination is full"
surface before the transfer rather than midway through it.

**Regression test.** `empty_file_alone_transfers`, `roundtrip_file_suite`.

---

## BUG-001 — Every full 4 MiB chunk exceeded its own frame limit

**Area:** framing / chunk transfer
**Debug pass:** 1 (integration testing)
**Severity:** critical — no transfer of 4 MiB or more could succeed

**Symptom.** Every transfer of a file larger than 4 MiB failed immediately
with:

```
frame payload length 4194344 exceeds maximum 4194336
```

**Root cause.** `FrameType::ChunkData::max_payload()` returned
`CHUNK_SIZE + 32`, accounting for the 32-byte digest but forgetting the two
4-byte index fields that precede it. The real prologue is 40 bytes, so a
full 4 MiB chunk was 8 bytes over its own declared ceiling.

**Found by.** `roundtrip_file_suite` and `eight_streams_work`. The unit tests
for framing all used small payloads, so the ceiling was never exercised at the
boundary — which is precisely the gap integration testing exists to close.

**Fix.** Corrected the ceiling to `CHUNK_SIZE + 40` and derived it from the
same constant the writer uses, so the two cannot drift again.

**Regression test.** `roundtrip_file_suite`, `eight_streams_work`,
`per_type_limit_enforced_on_encode`.

---

## Test-harness bug (not a product bug, recorded for honesty)

During the same pass, six integration tests failed because `Harness::sources`
sent the temporary directory *itself* rather than its contents. That is
correct product behaviour — `mwri-drop send ./folder` sends `folder/…` — but
the test then compared the destination root against the source root. The
harness now sends each top-level entry, matching `mwri-drop send *`.

Recorded because a test bug that makes a product look broken is worth the same
attention as the reverse.

---

## Known limitations carried forward

Not bugs, but things a reader should not have to discover by surprise:

1. **No payload encryption in v1.** Integrity yes, confidentiality no.
   Documented in [`SECURITY.md`](SECURITY.md).
2. **6-digit codes are guessable given unlimited attempts.** The receiver
   accepts one pairing attempt per session; see the rate-limit discussion in
   [`SECURITY.md`](SECURITY.md).
3. **QUIC is parseable but not implemented.**
4. **Zero-copy paths are not implemented**; buffered reads are used everywhere.
5. **Android receive stages to app storage**, so peak disk use is ~2× the file
   size for one file at a time.
6. **Android 8/9** fall back to the app's external files directory because
   `MediaStore.Downloads` needs API 29.
