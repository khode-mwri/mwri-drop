#!/usr/bin/env bash
# Generate the benchmark data set.
#
#   ./gen_data.sh [dir]
#
# Produces exactly the three shapes the benchmark asks for:
#   random-10g.bin   10 GiB of random bytes   (throughput on incompressible data)
#   zeros-2g.bin      2 GiB of zeros          (throughput when the disk is idle)
#   tree/            10,000 small files       (per-file overhead)
#
# Random data is generated with the OS RNG, so it is genuinely incompressible
# and does not accidentally flatter the wire.

set -euo pipefail

DIR="${1:-./bench/data}"
mkdir -p "$DIR"

echo "==> random-10g.bin (10 GiB, incompressible)"
if [ ! -f "$DIR/random-10g.bin" ] || [ "$(stat -c %s "$DIR/random-10g.bin" 2>/dev/null || stat -f %z "$DIR/random-10g.bin")" != "10737418240" ]; then
  if command -v dd >/dev/null; then
    dd if=/dev/urandom of="$DIR/random-10g.bin" bs=1M count=10240 status=progress
  else
    echo "no dd; falling back to a portable generator" >&2
    python3 - "$DIR/random-10g.bin" <<'PY'
import os, sys
path, total = sys.argv[1], 10 * 1024**3
chunk = 8 * 1024**2
with open(path, "wb") as f:
    written = 0
    while written < total:
        n = min(chunk, total - written)
        f.write(os.urandom(n))
        written += n
PY
  fi
fi

echo "==> zeros-2g.bin (2 GiB of zeros)"
if [ ! -f "$DIR/zeros-2g.bin" ]; then
  # Sparse: the point is to measure the wire, not the disk.
  truncate -s 2G "$DIR/zeros-2g.bin" 2>/dev/null || \
    dd if=/dev/zero of="$DIR/zeros-2g.bin" bs=1M count=2048 status=progress
fi

echo "==> tree/ (10,000 small files)"
if [ ! -d "$DIR/tree" ]; then
  python3 - "$DIR/tree" <<'PY'
import os, sys
root = sys.argv[1]
os.makedirs(root, exist_ok=True)
for i in range(10_000):
    d = os.path.join(root, f"d{i // 100:03d}")
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, f"f{i:05d}.txt"), "wb") as f:
        f.write(f"file {i}\n".encode() * 8)
PY
fi

echo
echo "data set ready in $DIR"
du -sh "$DIR"/* 2>/dev/null || true
