#!/usr/bin/env bash
# Real Wi-Fi benchmark — the one that actually matters.
#
# Run this with two PHYSICAL devices on the same Wi-Fi, then paste the printed
# table back into docs/BENCHMARKS.md.
#
#   # on the receiver machine
#   mwri-drop receive --out ./recv --yes --json
#
#   # on the sender machine
#   ./bench/run_wifi.sh <receiver-ip:port> <pairing-code> [data-dir]
#
# It prints throughput for 1, 4 and 8 streams and a recommendation for the
# default stream count on this platform pair.

set -euo pipefail

ADDR="${1:?usage: run_wifi.sh <ip:port> <code> [data-dir]}"
CODE="${2:?usage: run_wifi.sh <ip:port> <code> [data-dir]}"
DATA="${3:-./bench/data}"
BIN="${MWRI_DROP_BIN:-./target/release/mwri-drop}"

if [ ! -x "$BIN" ]; then
  echo "build first: cargo build --release -p mwri_drop_cli" >&2
  exit 1
fi
if [ ! -f "$DATA/random-10g.bin" ]; then
  echo "run ./bench/gen_data.sh first" >&2
  exit 1
fi

echo "sender platform: $(uname -srm)"
echo "receiver:        $ADDR"
echo

printf '%-10s %-10s %-12s %-10s %s\n' "streams" "transport" "seconds" "MB/s" "note"
printf '%.0s-' {1..64}; echo

best_streams=1
best_mbps=0

for streams in 1 4 8; do
  t0=$(date +%s.%N)
  json="$("$BIN" send "$DATA/random-10g.bin" \
            --to "$ADDR" --code "$CODE" --streams "$streams" --json 2>/dev/null || true)"
  t1=$(date +%s.%N)

  bytes=$(printf '%s' "$json" | sed -n 's/.*"bytes_sent":\([0-9]*\).*/\1/p' | head -1)
  elapsed=$(awk "BEGIN{print $t1-$t0}")
  mbps=$(awk "BEGIN{ if ($elapsed>0 && \"$bytes\" != \"\") printf \"%.1f\", ($bytes/1048576)/$elapsed; else print \"0\" }")

  printf '%-10s %-10s %-12s %-10s %s\n' "$streams" "tcp" "$elapsed" "$mbps" ""

  if awk "BEGIN{exit !($mbps > $best_mbps)}"; then
    best_mbps=$mbps
    best_streams=$streams
  fi
done

echo
echo "This run: best was $best_streams stream(s) at $best_mbps MB/s."
echo
echo "Record in docs/BENCHMARKS.md:"
echo "  platform pair : <sender> -> <receiver>"
echo "  streams       : 1 / 4 / 8 as printed above"
echo "  default chosen: $best_streams"
echo
echo "Repeat in the other direction, and with --transport quic to compare."
