#!/usr/bin/env bash
# Loopback benchmark: sanity check, not a Wi-Fi measurement.
#
#   ./run_loopback.sh [data-dir]
#
# Runs a receiver and a sender on the same machine, for each stream count, and
# prints one table. Loopback numbers tell you whether the engine's per-chunk
# overhead is sane. They tell you nothing about a real radio — use
# run_wifi.sh for that.

set -euo pipefail

DATA="${1:-./bench/data}"
BIN="${MWRI_DROP_BIN:-./target/release/mwri-drop}"
PORT="${PORT:-47831}"

if [ ! -x "$BIN" ]; then
  echo "building release binary…" >&2
  cargo build --release -p mwri_drop_cli
fi
if [ ! -f "$DATA/random-10g.bin" ]; then
  echo "run ./gen_data.sh first" >&2
  exit 1
fi

OUT="${OUT:-./bench/results}"
mkdir -p "$OUT"

printf '%-8s %-8s %-14s %-12s %-10s %s\n' \
  "case" "streams" "size" "seconds" "MB/s" "cpu(user,sys)"
printf '%.0s-' {1..76}; echo

run_case() {
  local label="$1" streams="$2" file="$3"
  local dst
  dst="$(mktemp -d)"
  local log="$OUT/loopback-$label.json"

  "$BIN" receive --out "$dst" --yes --json --port "$PORT" > "$OUT/recv-$label.json" 2>/dev/null &
  local recv_pid=$!
  sleep 1

  local code
  code="$(sed -n 's/.*code=\([0-9]\{6\}\).*/\1/p' "$OUT/recv-$label.json" | head -1)"
  if [ -z "$code" ]; then
    echo "could not read pairing code for $label" >&2
    kill $recv_pid 2>/dev/null || true
    return
  fi

  local t0 t1 elapsed
  t0=$(date +%s.%N)
  /usr/bin/time -f "%U %S" -o "$OUT/time-$label.txt" \
    "$BIN" send "$file" --to "127.0.0.1:$PORT" --code "$code" --streams "$streams" --json \
    > "$log" 2>/dev/null || true
  t1=$(date +%s.%N)

  wait $recv_pid 2>/dev/null || true

  elapsed=$(awk "BEGIN{print $t1-$t0}")
  local bytes
  bytes=$(sed -n 's/.*"bytes_sent":\([0-9]*\).*/\1/p' "$log" | head -1)
  local mbps
  mbps=$(awk "BEGIN{ if ($elapsed>0) printf \"%.1f\", ($bytes/1048576)/$elapsed; else print \"0\" }")
  local cpu
  cpu=$(cat "$OUT/time-$label.txt" 2>/dev/null || echo "n/a")

  printf '%-8s %-8s %-14s %-12s %-10s %s\n' \
    "$label" "$streams" "$(numfmt --to=iec "$bytes" 2>/dev/null || echo "$bytes")" \
    "$elapsed" "$mbps" "$cpu"

  rm -rf "$dst"
}

run_case tcp1 1 "$DATA/random-10g.bin"
run_case tcp4 4 "$DATA/random-10g.bin"
run_case tcp8 8 "$DATA/random-10g.bin"
run_case zeros 4 "$DATA/zeros-2g.bin"

echo
echo "tree of 10,000 files:"
run_case tree 4 "$DATA/tree"

echo
echo "results written to $OUT"
echo "Remember: these are loopback numbers. Real Wi-Fi numbers need two devices:"
echo "  ./bench/run_wifi.sh"
