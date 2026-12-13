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

**Same class, twice more.** Two later tests asserted invariants that are false
once a transfer *completes*:

* `exhausted_retries_leave_no_bad_file` required "no file at all" after a
  failed send (BUG-005) — but a file fully verified and renamed before the
  sender noticed the dropped control channel is a success, not corruption;
* `fifty_random_kills_never_lose_a_verified_chunk` required the verified-chunk
  count never to decrease — but on completion the receiver **deletes the
  manifest**, so the count legitimately drops to zero for the next attempt.

Both now assert what actually matters: a file that exists at the final path
must hash identically to the source, and the manifest must never lose chunks
*while the transfer is still incomplete*. The pattern is consistent enough to
state plainly: **in this protocol, completion is terminal, and any invariant
phrased over "after an attempt" has to say whether that attempt finished.**

---

## BUG-007 — `cargo deny` blocked the build on two real findings

**Area:** CI / supply chain
**Debug pass:** 3 (first CI run)
**Severity:** medium — the gate was correct, the configuration was not

**Symptom.** `cargo deny` failed with `advisories FAILED, bans FAILED`.

**Root cause, part 1 — wildcard dependencies.** `bans.wildcards = "deny"`
flagged `mwri_drop_core = { path = "..." }` in three manifests, because a path
dependency without a `version` is treated as `*`. Fixed by adding
`version = "0.1.0"` next to every path dependency, which is also better
practice: it documents the API contract the dependent expects.

**Root cause, part 2 — a genuine advisory.** `RUSTSEC-2026-0620`: a scalar
multiplication bug in `curve25519-dalek`'s AVX-512 backend, reached through
`spake2`, which pins dalek 4.x. This is the one finding in this log that is
about a real dependency rather than our own code.

**Assessment.** Not reachable in this project. The AVX-512 backend is only
compiled with `--cfg curve25519_dalek_backend="avx512"`, with
`target_feature=+avx512ifma,+avx512vl`, or with `-C target-cpu=native` on an
AVX-512 host — none of which this workspace does. The `serial`/`fiat` backend
is selected.

**Fix.** Recorded as an explicit, documented `ignore` in `deny.toml` with the
reason and a removal condition (drop it when `spake2` moves to dalek
>= 5.1.0). Suppressing a crypto advisory silently would be indefensible;
suppressing it with the reasoning and the exit condition in the same file is
the honest option.

**Follow-up.** Track `spake2` upstream for a dalek 5.x release.

---

## BUG-006 — The fuzz targets never actually ran

**Area:** CI / fuzzing
**Debug pass:** 3 (first CI run)
**Severity:** high for confidence — a gate that silently does nothing is worse
than no gate

**Symptom.** All four fuzz jobs failed instantly with:

```
error: current package believes it's in a workspace when it's not
```

**Root cause.** `fuzz/Cargo.toml` sits under the workspace root, so Cargo
treats it as a member — but it was not listed in `workspace.members`, and
`cargo-fuzz` builds it with its own manifest. Cargo refuses to build a package
that is inside a workspace directory but not a member.

**Fix.** Added `exclude = ["fuzz", "android"]` to the workspace. `fuzz` is a
cargo-fuzz project with its own lockfile and nightly sanitizer flags; `android`
holds Gradle, not Rust.

**Regression test.** CI itself — the fuzz jobs now reach the actual fuzzing
loop.

---

## BUG-005 — A fault-injection test asserted the wrong invariant

**Area:** tests / transfer finalisation
**Debug pass:** 3 (first CI run, `ubuntu-24.04-arm`)
**Severity:** medium — the product was right, the test was wrong

**Symptom.** On the slower ARM runner, `exhausted_retries_leave_no_bad_file`
failed with "a failed transfer left a file that looks complete".

**Root cause.** The test asserted that when `send_to` returns an error, no
final file may exist. That is not the invariant. Finalisation is
receiver-driven: if every chunk was verified and the whole-file hash matched,
the receiver renames the partial into place — and the *sender* can still see an
error afterwards if the control channel drops. A correctly finalised file in
that state is a success, not a corruption. The test only passed on faster x64
machines because the sender errored before the receiver finished.

**Fix.** Assert what actually matters: if a final file exists, its SHA-256 must
match the source; if it does not exist, the sender must have errored. Never a
final file with wrong bytes.

**Regression test.** `exhausted_retries_leave_no_corrupt_file`, which now
expresses the invariant instead of a timing-dependent shortcut.

---

## BUG-008 — Fuzzer found a decoder that accepted a foreign major version

**Area:** framing / fuzz target
**Debug pass:** 4 (first run with fuzzing actually enabled)
**Severity:** high — the decoder and encoder disagreed about what a frame is

**Symptom.** `libFuzzer: deadly signal` after 10 minutes, with a 16-byte crashing
input preserved as an artifact:

```
4D 57 52 44 6A 4A 01 00 00 00 00 00 11 54 65 EC
```

**Analysis.** That is one complete header: valid magic, valid CRC, zero flags,
frame type `HELLO`, zero-length payload — and **major version 27210**.

`Frame::from_bytes` validated magic, CRC, flags, type and length, but not the
version. So it returned `Ok(Frame { HELLO, [] })` for a frame that explicitly
claims to speak a different protocol. Re-encoding stamps the *current* major
(1), so the round-trip assertion fired and aborted the process.

This is BUG-001's shape again: the decoder and the encoder disagreeing. Here
the disagreement was about identity rather than size.

**Root cause.** `decode_header` validates *structure*; `read_frame` then calls
`check_version`; `from_bytes` — the in-memory path used by tests and tooling —
did neither. Two entry points, one rule, enforced in only one of them.

**Fix.** `Frame::from_bytes` now calls `check_version` too, so there is exactly
one definition of "this is a v1 frame" and both paths apply it. The fuzz target
gained a comment explaining why the round-trip assertion is now valid.

**Regression test.** `foreign_major_version_rejected_before_reencoding`, which
uses the exact 16 bytes the fuzzer produced.

**Note.** The crash was in the assertion, not a memory-safety bug — but it was
a genuine protocol-correctness bug that the assertion exposed. That is the
whole point of running the fuzzer rather than trusting that the paths agree.

---

## BUG-009 — Kotlin bindings could not resolve, so every core symbol was an error type

**Area:** Android / UniFFI integration
**Debug pass:** 4
**Severity:** medium — blocks the Android build entirely
**Status:** mitigation applied; confirming CI run pending

**Symptom.** After the manifest and icon were fixed, `:app:compileDebugKotlin`
reported two errors:

```
saf/SafSource.kt:87  Type mismatch: inferred type is 'ERROR CLASS: ...'
transfer/TransferEngine.kt:25  Property delegate must have a 'getValue(...)'
```

**Analysis.** Both errors are the *same* failure. Only two files reference the
generated bindings directly, and in both the type resolves to `ERROR CLASS` —
which Kotlin reports when a referenced class failed to compile. So the
generated file itself was not compiling, and the `by lazy` error was a cascade,
not a separate problem.

**Root cause.** The generator ran, reported success, and wrote **nothing**:
its `--out-dir` was a directory that did not exist yet, and `uniffi-bindgen`
does not create it. With no bindings, every core symbol resolved to
`ERROR CLASS`, which is exactly what both reported errors said.

The coroutines dependency added in the previous commit was a plausible but
*wrong* diagnosis: it is genuinely needed for `suspend fun`, but it was not
what was breaking this build. The generated-file-missing evidence only became
visible after the step was changed to print what it produced.

**Fix.** `mkdir -p` before generating, plus a hard assertion that at least one
`.kt` file appeared under `uniffi/`, so a silent no-op can never masquerade as
a successful generation again.

**Resolved.** Three separate silent failure modes, all now understood:

1. **It does not create its `--out-dir`.** Writing into a missing directory
   produced nothing at all, and the step reported success.
2. **It resolves the full dependency graph by default.** `cargo metadata`
   without a warm registry fails, surfacing only as
   `error running cargo metadata`. `--metadata-no-deps` avoids it.
3. **A cross-compiled library is the wrong input.** Pointing `--library` at
   `libmwri_drop_ffi.so` for `aarch64-linux-android` makes library mode find
   zero components, write nothing, and **exit 0**. It must be the host
   artifact; `--crate mwri_drop_ffi` also has to be the real flag name
   (`--crate-name` does not exist and errors out).

The generator is now run by `tools/gen_android_bindings.sh` with all four
fixes, and the output is **committed**. CI re-runs it into a temporary
directory and diffs, so the checked-in copy cannot drift.

Two lessons recorded because they cost the most time:

* a build step that can succeed while doing nothing is a trap — assert on the
  output, always;
* when a tool misbehaves, read its `--help` before crafting fixes. The flag
  was `--crate`, not `--crate-name`.

**Lesson recorded.** The first CI failure was a *task ordering* problem
(aapt before Kotlin), so it hid the compile error entirely. CI now surfaces
the bindings artifact on every run.

---

## BUG-010 — A directory of 10,000 files failed with a bare "early eof"

**Area:** framing / manifest exchange
**Debug pass:** 5 (large-input tests)
**Severity:** high — the spec explicitly requires deep trees of 10,000 small files

**Symptom.** A transfer of 10,000 small files failed:

```
10,000-file transfer must succeed: Io(Custom { kind: UnexpectedEof, error: "early eof" })
```

No protocol error, no clue about which frame, just a closed socket.

**Root cause.** `MANIFEST_ACK` carries one entry per file — the relative path,
the final name chosen on the receiver, and the already-verified chunk list. For
10,000 files that frame is several megabytes. `FrameType::max_payload` gave
every type except `CHUNK_DATA` and `MANIFEST` the 64 KiB default, so the
receiver could not *encode* its own acknowledgement. `Frame::new` returned
`FrameTooLarge`, the receiver dropped the connection, and the sender reported
the only thing it could see: an unexpected EOF.

Two design mistakes met here:

1. the limits were chosen per frame *type* without asking which types scale
   with the number of files;
2. the receiver's failure was invisible to the sender. A `CANCEL` or `ERROR`
   frame before closing would have said exactly what went wrong.

**Fix.** `MANIFEST`, `MANIFEST_ACK` and `RESUME_STATE` may use the full 8 MiB
payload; the global ceiling still bounds them, so a hostile peer cannot force
an unbounded allocation. `docs/PROTOCOL.md` §3.2 now states that a manifest
scales with file count and must not be assumed small.

**Found by.** `ten_thousand_small_files_transfer`, a `#[ignore]`d test written
specifically because the integration suite only covered small trees. The
requirement said "deep directory trees, 10,000 small files"; the test suite had
never actually tried it.

**Regression test.** `manifest_ack_holds_a_large_tree` (a 4 MiB ack must
encode, one byte over `MAX_PAYLOAD` must not) plus the 10,000-file test itself.

---

## BUG-011 — Lint blocked the Android build on correct generated code

**Area:** Android / lint
**Debug pass:** 6
**Severity:** low in itself, but it blocked the whole Android job
**Status:** resolved

**Symptom.** `:app:lintDebug` failed with four `[NewApi]` errors, then three:

```
MediaStorePublisher.kt:53  Field requires API level 29 (current min is 26)
uniffi/mwri_drop_ffi.kt:1475  Call requires API level 33: java.lang.ref.Cleaner#create
```

**Two different findings wearing the same badge.**

*The first was real.* `MediaStore.Downloads` is API 29+ and minSdk is 26. The
runtime guard existed in `publish()`, but the guard was in the **caller**, so
the callee had to state the contract. `@RequiresApi(Build.VERSION_CODES.Q)`
on `publishViaMediaStore` is both the fix and the documentation.

*The second was lint being wrong.* The generated UniFFI bindings reference
`java.lang.ref.Cleaner`, which only exists from API 33 — but the generated
code already handles that: it probes with `Class.forName` and falls back to a
JNA-based cleaner on older devices. Lint cannot see through reflection, so it
reports the guarded call as unguarded.

**Fix.** A scoped `lint.xml` ignores `NewApi` for `src/main/java/uniffi/**`
only. Disabling `NewApi` project-wide was the tempting shortcut and would have
hidden the MediaStore bug that the same check had just caught — which is the
clearest possible argument for scoping it instead.

The bindings are committed generated code, so hand-editing the generated file
would have been reverted on the next regeneration.

**Lesson.** When two identical-looking lint errors appear, check whether they
have the same cause before fixing either. Here one was a genuine API-level bug
in our code and the other was a false positive in third-party generated code.

---

## BUG-012 — CI reported failures without executing anything

**Area:** CI / account configuration
**Debug pass:** 7
**Severity:** high for confidence — a gate that never runs is worse than no gate

**Symptom.** Consecutive runs for `e79995e3`, `db0e4eb7`, `b7e8cfe8`,
`fb3ce138`, `b1655c22` and `9c6feaf9` each reported **every job failed within
about two seconds**, with an **empty step list** and job logs returning 404. The
API simultaneously reported the run as `queued`, which cannot be true of a run
whose jobs have finished.

**Root cause — account, not code.** The account carried five *Budgets and
alerts* entries, all capped at `$0.00`, one of them named explicitly
`khode-mwri · Actions` and marked **Usage blocked**. Actions minutes on a
*private* repository are metered, so any usage beyond the free allowance counts
as spending, and a zero-dollar budget blocks all of it. Every job therefore died
before its first step — which is exactly what "failed with no steps" means.

**My first diagnosis was wrong**, and it is recorded rather than tidied away: I
concluded the workflow was too heavy to be picked up and that
`cancel-in-progress` was killing runs before they started. Both observations
were real — runs *were* cancelled by later pushes, and the workflow *was*
heavy — but neither was the cause. The split into `ci.yml` and `nightly.yml`
stays, because a fast gate plus a scheduled heavy pass is worth doing anyway;
it just fixed nothing.

**Fix.** The repository was made public (with the owner's explicit approval),
where Actions usage is free and unmetered, so the zero-dollar budget no longer
applies. CI executed immediately: run `49147475587` on `9c6feaf9`, 13 of 14 jobs
green, 0 failed, with the Intel macOS runner still queued for availability.

**Detection added.** `tools/check_workflows.py` runs on every push and asserts
both workflow files parse, contain the expected job names, keep the heavy jobs
out of the fast gate, and never cancel a nightly run in progress.

**Lesson.** "Failed with no steps" is a distinct state from "failed", and it
means the job never started. Any CI health check must distinguish them, because
a status badge renders both identically as red — and a red gate that never ran
and a green gate that never ran are the same lie.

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
