#!/usr/bin/env python3
"""Generate protocol test vectors for mwri-drop.

The outputs of this script are baked into:
  - crates/mwri_drop_core/src/vectors.rs   (Rust assertions)
  - docs/PROTOCOL.md                        (the spec table)
  - android/.../ProtocolVectorsTest.kt      (Android assertions)

Keeping one generator means the prose spec, the Rust implementation and the
Kotlin implementation cannot drift apart.

Usage:  python tools/gen_vectors.py           # print tables
        python tools/gen_vectors.py --write   # rewrite the generated blocks
"""

from __future__ import annotations

import json
import struct
import sys

MAGIC = b"MWRD"
PROTO_MAJOR = 1
HEADER_LEN = 16
MAX_PAYLOAD = 8 * 1024 * 1024
CHUNK_SIZE = 4 * 1024 * 1024

# ---------------------------------------------------------------- CRC-32C
_CRC_TABLE = []
for i in range(256):
    c = i
    for _ in range(8):
        c = (c >> 1) ^ 0x82F63B78 if c & 1 else c >> 1
    _CRC_TABLE.append(c)


def crc32c(data: bytes) -> int:
    crc = 0xFFFFFFFF
    for b in data:
        crc = (crc >> 8) ^ _CRC_TABLE[(crc ^ b) & 0xFF]
    return crc ^ 0xFFFFFFFF


assert crc32c(b"123456789") == 0xE3069283, "CRC-32C self-test failed"

# ----------------------------------------------------------------- frames
FRAME_TYPES = {
    "HELLO": 0x01, "HELLO_ACK": 0x02, "PAIR_BEGIN": 0x03, "PAIR_RESPONSE": 0x04,
    "PAIR_CONFIRM": 0x05, "MANIFEST": 0x06, "MANIFEST_ACK": 0x07,
    "CHUNK_REQUEST": 0x08, "CHUNK_DATA": 0x09, "CHUNK_ACK": 0x0A,
    "FILE_HASH": 0x0B, "FILE_DONE": 0x0C, "TRANSFER_COMPLETE": 0x0D,
    "RESUME_STATE": 0x0E, "PING": 0x0F, "PONG": 0x10, "CANCEL": 0x11,
    "ERROR": 0x12,
}


def encode_header(major: int, ftype: int, flags: int, payload_len: int) -> bytes:
    hdr = MAGIC + struct.pack(">HBB", major, ftype, flags) + struct.pack(">I", payload_len)
    assert len(hdr) == 12
    return hdr + struct.pack(">I", crc32c(hdr))


def decode_header(buf: bytes) -> dict:
    assert len(buf) == HEADER_LEN, f"header must be {HEADER_LEN} bytes"
    magic = buf[0:4]
    major, ftype, flags = struct.unpack(">HBB", buf[4:8])
    payload_len = struct.unpack(">I", buf[8:12])[0]
    stored = struct.unpack(">I", buf[12:16])[0]
    return {
        "magic": magic, "major": major, "type": ftype, "flags": flags,
        "payload_len": payload_len, "crc_stored": stored,
        "crc_computed": crc32c(buf[0:12]),
    }


def chunk_data_payload(index: int, data: bytes, digest: bytes) -> bytes:
    """CHUNK_DATA = u32 index | 32-byte BLAKE3 | chunk bytes"""
    assert len(digest) == 32
    return struct.pack(">I", index) + digest + data


def hexs(b: bytes) -> str:
    return " ".join(f"{x:02x}" for x in b)


# --------------------------------------------------------------- vectors
def build_vectors() -> list[dict]:
    v: list[dict] = []

    # 1. Minimal frame: PING with no payload.
    h = encode_header(PROTO_MAJOR, FRAME_TYPES["PING"], 0, 0)
    v.append({
        "name": "header_ping_empty",
        "frame_type": "PING",
        "note": "minimal legal frame: 16-byte header, zero-length payload",
        "bytes": h.hex(),
        "pretty": hexs(h),
        "expect": {"type": "PING", "payload_len": 0, "crc": None},
    })

    # 2. HELLO with a small JSON payload.
    payload = b'{"v":"0.1.0","os":"linux"}'
    h = encode_header(PROTO_MAJOR, FRAME_TYPES["HELLO"], 0, len(payload))
    frame = h + payload
    v.append({
        "name": "frame_hello_json",
        "frame_type": "HELLO",
        "note": "HELLO carrying a UTF-8 JSON payload",
        "bytes": frame.hex(),
        "pretty": hexs(frame),
        "expect": {"type": "HELLO", "payload_len": len(payload), "payload": payload.decode()},
    })

    # 3. A CHUNK_DATA frame with a 3-byte chunk body.
    chunk = b"\xde\xad\xbe"
    digest = bytes(range(32))  # stand-in digest; real ones come from BLAKE3
    cd = chunk_data_payload(7, chunk, digest)
    h = encode_header(PROTO_MAJOR, FRAME_TYPES["CHUNK_DATA"], 0, len(cd))
    frame = h + cd
    v.append({
        "name": "frame_chunk_data",
        "frame_type": "CHUNK_DATA",
        "note": "CHUNK_DATA: u32 index | 32-byte BLAKE3 | bytes",
        "bytes": frame.hex(),
        "pretty": hexs(frame),
        "expect": {"type": "CHUNK_DATA", "payload_len": len(cd), "chunk_index": 7},
    })

    # 4. Rejection vectors — these MUST fail to decode.
    bad_crc = bytearray(encode_header(PROTO_MAJOR, FRAME_TYPES["PING"], 0, 0))
    bad_crc[8] ^= 0xFF
    bad_magic = bytearray(encode_header(PROTO_MAJOR, FRAME_TYPES["PING"], 0, 0))
    bad_magic[0] = ord("X")
    bad_flags = bytearray(encode_header(PROTO_MAJOR, FRAME_TYPES["PING"], 0b1, 0))
    # recompute crc so flags is the rejecting factor, not the crc
    bad_flags[12:16] = struct.pack(">I", crc32c(bytes(bad_flags[0:12])))
    huge = bytearray(HEADER_LEN)
    huge[0:4] = MAGIC
    huge[4:8] = struct.pack(">HBB", PROTO_MAJOR, FRAME_TYPES["CHUNK_DATA"], 0)
    huge[8:12] = struct.pack(">I", 0xFFFFFFFF)
    huge[12:16] = struct.pack(">I", crc32c(bytes(huge[0:12])))
    future = encode_header(99, FRAME_TYPES["HELLO"], 0, 0)

    for name, buf, expect_err in [
        ("reject_bad_crc", bytes(bad_crc), "HeaderChecksum"),
        ("reject_bad_magic", bytes(bad_magic), "BadMagic"),
        ("reject_flags", bytes(bad_flags), "InvalidFlags"),
        ("reject_oversized", bytes(huge), "FrameTooLarge"),
        ("reject_future_major", future, "UnsupportedVersion"),
    ]:
        v.append({
            "name": name,
            "frame_type": "INVALID",
            "note": f"must be rejected with {expect_err}",
            "bytes": buf.hex(),
            "pretty": hexs(buf),
            "expect": {"error": expect_err},
        })

    return v


def render_rust(vectors: list[dict]) -> str:
    lines = [
        "// @generated by tools/gen_vectors.py — do not edit by hand.",
        "// Regenerate with: python tools/gen_vectors.py --write",
        "",
        "/// One protocol test vector: exact input bytes and the exact outcome",
        "/// the decoder must produce for them.",
        "#[derive(Debug)]",
        "pub struct Vector {",
        "    pub name: &'static str,",
        "    pub hex: &'static str,",
        "    /// `None` means the vector must be rejected.",
        "    pub expect: Expect,",
        "}",
        "",
        "#[derive(Debug)]",
        "pub enum Expect {",
        "    Frame { frame_type: &'static str, payload_len: u32 },",
        "    Error(&'static str),",
        "}",
        "",
        "pub const VECTORS: &[Vector] = &[",
    ]
    for v in vectors:
        exp = v["expect"]
        if "error" in exp:
            e = f'Expect::Error("{exp["error"]}")'
        else:
            e = (f'Expect::Frame {{ frame_type: "{exp["type"]}", '
                 f'payload_len: {exp["payload_len"]} }}')
        lines.append("    Vector {")
        lines.append(f'        name: "{v["name"]}",')
        lines.append(f'        hex: "{v["bytes"]}",')
        lines.append(f"        expect: {e},")
        lines.append("    },")
    lines.append("];")
    return "\n".join(lines)


def render_markdown(vectors: list[dict]) -> str:
    out = []
    for v in vectors:
        exp = v["expect"]
        outcome = exp.get("error") or (
            f'valid {exp["type"]}, payload_len={exp["payload_len"]}'
        )
        out.append(f'### `{v["name"]}`\n')
        out.append(f'{v["note"]}\n')
        out.append(f'Outcome: **{outcome}**\n')
        out.append("```text")
        pretty = v["pretty"]
        # 16 bytes per line, header line separated for readability
        b = v["bytes"]
        chunks = [b[i:i + 32] for i in range(0, len(b), 32)]
        for idx, c in enumerate(chunks):
            hx = " ".join(c[i:i + 2] for i in range(0, len(c), 2))
            out.append(f"{idx * 16:04x}  {hx}")
        out.append("```")
        out.append("")
    return "\n".join(out)


def render_kotlin(vectors: list[dict]) -> str:
    lines = [
        "// @generated by tools/gen_vectors.py — do not edit by hand.",
        "package dev.mwri.mwridrop.protocol",
        "",
        "internal object ProtocolVectors {",
        "    data class Vector(val name: String, val hex: String, val expectError: String?)",
        "",
        "    val ALL: List<Vector> = listOf(",
    ]
    for v in vectors:
        err = v["expect"].get("error")
        err_expr = f'"{err}"' if err else "null"
        lines.append(f'        Vector("{v["name"]}", "{v["bytes"]}", {err_expr}),')
    lines.append("    )")
    lines.append("}")
    return "\n".join(lines)


def main() -> int:
    vectors = build_vectors()
    write = "--write" in sys.argv

    if not write:
        print(render_markdown(vectors))
        return 0

    from pathlib import Path

    root = Path(__file__).resolve().parent.parent
    targets = {
        root / "crates/mwri_drop_core/src/vectors.rs": render_rust(vectors),
        root / "android/app/src/test/java/dev/mwri/mwridrop/protocol/ProtocolVectors.kt": render_kotlin(vectors),
    }
    for path, content in targets.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content + "\n", encoding="utf-8")
        print(f"wrote {path}")

    md = root / "docs" / "PROTOCOL_VECTORS.generated.md"
    md.parent.mkdir(parents=True, exist_ok=True)
    md.write_text(render_markdown(vectors) + "\n", encoding="utf-8")
    print(f"wrote {md}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
