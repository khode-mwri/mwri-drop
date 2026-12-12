#!/usr/bin/env bash
# Regenerate the Kotlin bindings that the Android app compiles against.
#
# Why a script and why committed output:
#
# The bindings are checked in (android/app/src/main/java/uniffi/) because the
# generator is a build-time convenience, not part of the product, and during
# development it failed in three different silent ways - most memorably exiting
# 0 while writing no files at all, which made every core symbol an
# "ERROR CLASS" in Kotlin with no obvious cause.
#
# Running this by hand when the FFI surface changes is cheap and obvious. CI
# re-runs it into a temporary directory and diffs, so the checked-in copy can
# never silently drift from the Rust core.
#
# Usage: ./tools/gen_android_bindings.sh

set -euo pipefail

cd "$(dirname "$0")/.."

OUT="android/app/src/main/java"

echo "==> building the host cdylib and the generator"
cargo build -p mwri_drop_ffi --lib
cargo build -p mwri_drop_ffi --bin uniffi-bindgen

# Library mode reads component metadata out of the compiled artifact, so it
# must be the HOST library: pointing it at an aarch64 Android .so produces no
# bindings and exits 0.
LIB="target/debug/libmwri_drop_ffi.so"
case "$(uname -s)" in
  Darwin) LIB="target/debug/libmwri_drop_ffi.dylib" ;;
  MINGW*|MSYS*|CYGWIN*) LIB="target/debug/mwri_drop_ffi.dll" ;;
esac

echo "==> generating Kotlin from $LIB"
mkdir -p "$OUT"
./target/debug/uniffi-bindgen generate \
  --library "$LIB" \
  --crate mwri_drop_ffi \
  --language kotlin \
  --no-format \
  --metadata-no-deps \
  --out-dir "$OUT"

echo "==> generated:"
find "$OUT/uniffi" -name '*.kt' | sort
