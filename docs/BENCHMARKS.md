# Benchmarks

Two kinds of numbers live here, and they must never be confused:

- **Loopback** — sender and receiver in one machine, over the loopback
  interface. These measure this implementation's own overhead. They say
  *nothing* about Wi-Fi.
- **Real Wi-Fi** — two physical devices, one radio. These are the numbers that
  decide whether QUIC should become the default and how many streams to use.
  They require hardware, so they are still pending; the script that produces
  them is `bench/run_wifi.sh`.

## Loopback results

Measured 2026-12-12 on:

| | |
| --- | --- |
| CPU | Intel Core i5-11400H (11th gen, 6C/12T) |
| RAM | 16 GB |
| OS | Windows 11 build 10.0.26300 |
| Disk | NVMe SSD (source and destination on the same volume) |
| Rust | 1.100.1, `x86_64-pc-windows-gnu`, release profile (LTO thin, 1 codegen unit) |
| Payload | 256 MiB of random (incompressible) bytes, one file |
| Chunk size | 4 MiB (fixed by protocol v1) |

| Streams | Transport | Wall time | Throughput | Integrity |
| ---: | --- | ---: | ---: | --- |
| 1 | TCP | 1.21 s | **211.6 MB/s** | SHA-256 match |
| 4 | TCP | 1.29 s | **199.1 MB/s** | SHA-256 match |
| 8 | TCP | 1.55 s | **165.5 MB/s** | SHA-256 match |
| 1 | QUIC | 2.94 s | **87.2 MB/s** | SHA-256 match |
| 4 | QUIC | 2.89 s | **88.6 MB/s** | SHA-256 match |

QUIC is **2.3× slower than TCP on loopback**, which is why it is not the
default. That is not a surprise: it pays for TLS record framing, packet
numbering and per-packet crypto, and a loopback link rewards none of it. A real
Wi-Fi link with loss might close the gap — that measurement needs two devices
and is exactly what `bench/run_wifi.sh` produces. Until then, the honest
statement is "measured worse where we could measure it".

Also note that QUIC's throughput is nearly flat between 1 and 4 streams, which
suggests the bottleneck is per-packet overhead rather than stream count.

An earlier run with a 20 MiB payload across three files (including a 0-byte
file and a Persian filename) completed in 0.116 s ≈ 180 MB/s, also
byte-identical.

### Large inputs

Measured with `cargo test --release --test large_files -- --ignored` on the same
machine:

| Case | Size | Time | Throughput | Result |
| --- | ---: | ---: | ---: | --- |
| Single file just over 4 GiB | 4 299 161 600 B | 14.7 s | **279 MB/s** | SHA-256 identical |
| 10,000 small files in 100 directories | 10,000 files | 105.7 s | ~95 files/s | all contents verified |

Two things worth knowing from those numbers:

- **Crossing 4 GiB costs nothing.** Throughput at 4.3 GiB is *higher* than the
  256 MiB run (279 vs 211 MB/s) because per-transfer overhead is amortised.
  Nothing in the engine special-cases 32-bit boundaries, and this is the test
  that would have caught it if something did — the file is a sparse skeleton
  with a unique 16-byte marker at the start of every 4 MiB chunk, so a chunk
  written to the wrong offset would be visible in the hash.
- **10,000 small files is dominated by per-file cost, not bytes.** 105 s for
  ~500 KB total means the cost is opening, hashing, `fsync`ing and renaming
  10,000 files, plus one control round-trip per file to verify each one. That
  is a real characteristic of the current design, not a bug — but it is the
  obvious thing to optimise if trees of small files ever matter more than
  single large files.

### What this says

On loopback, **more streams is slower**. That is the expected shape and it is
worth writing down rather than hiding:

- The bottleneck is CPU and memory bandwidth, not the link. Extra streams add
  lock contention in the writer task and more thread wakeups for no benefit.
- A real Wi-Fi link has the opposite profile: a single TCP stream rarely
  saturates a 5 GHz radio because of per-connection window and loss-recovery
  behaviour. That is exactly why the protocol supports N streams.

**Consequence for the default:** the default of 4 streams is *not* justified by
these numbers — it is justified by the Wi-Fi measurement the manual checklist
requires. Until that measurement exists, 4 stays the default because it is the
common choice for this workload, and this document says so rather than
pretending loopback endorsed it. Loopback suggests 1 stream is enough when the
link is not the constraint.

## Not yet measured

| Scenario | Why missing | How to get it |
| --- | --- | --- |
| Real Wi-Fi, every platform pair | needs two physical devices per pair | `bench/run_wifi.sh` |
| QUIC vs TCP on real Wi-Fi | QUIC transport not implemented yet | after QUIC lands |
| Android default stream count | needs a device on a real network | `MANUAL_TEST.md` §9 |
| 10 GiB and 50 GiB soak | needs a long-running job | `soak` CI job |

## Reproducing

```bash
./bench/gen_data.sh              # 10 GiB random, 2 GiB zeros, 10k small files
./bench/run_loopback.sh          # the table above, on your machine
./bench/run_wifi.sh <ip:port> <code>   # real Wi-Fi; paste the table back
```

Loopback numbers from a different CPU are not comparable to the table above;
record your own hardware next to whatever you paste in.
