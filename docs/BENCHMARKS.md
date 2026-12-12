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

An earlier run with a 20 MiB payload across three files (including a 0-byte
file and a Persian filename) completed in 0.116 s ≈ 180 MB/s, also
byte-identical.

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
