### `header_ping_empty`

minimal legal frame: 16-byte header, zero-length payload

Outcome: **valid PING, payload_len=0**

```text
0000  4d 57 52 44 00 01 0f 00 00 00 00 00 53 f7 35 09
```

### `frame_hello_json`

HELLO carrying a UTF-8 JSON payload

Outcome: **valid HELLO, payload_len=26**

```text
0000  4d 57 52 44 00 01 01 00 00 00 00 1a 21 34 55 f5
0010  7b 22 76 22 3a 22 30 2e 31 2e 30 22 2c 22 6f 73
0020  22 3a 22 6c 69 6e 75 78 22 7d
```

### `frame_chunk_data`

CHUNK_DATA: u32 index | 32-byte BLAKE3 | bytes

Outcome: **valid CHUNK_DATA, payload_len=39**

```text
0000  4d 57 52 44 00 01 09 00 00 00 00 27 ce f9 48 88
0010  00 00 00 07 00 01 02 03 04 05 06 07 08 09 0a 0b
0020  0c 0d 0e 0f 10 11 12 13 14 15 16 17 18 19 1a 1b
0030  1c 1d 1e 1f de ad be
```

### `reject_bad_crc`

must be rejected with HeaderChecksum

Outcome: **HeaderChecksum**

```text
0000  4d 57 52 44 00 01 0f 00 ff 00 00 00 53 f7 35 09
```

### `reject_bad_magic`

must be rejected with BadMagic

Outcome: **BadMagic**

```text
0000  58 57 52 44 00 01 0f 00 00 00 00 00 53 f7 35 09
```

### `reject_flags`

must be rejected with InvalidFlags

Outcome: **InvalidFlags**

```text
0000  4d 57 52 44 00 01 0f 01 00 00 00 00 6b e6 5a a5
```

### `reject_oversized`

must be rejected with FrameTooLarge

Outcome: **FrameTooLarge**

```text
0000  4d 57 52 44 00 01 09 00 ff ff ff ff 8d 16 16 85
```

### `reject_future_major`

must be rejected with UnsupportedVersion

Outcome: **UnsupportedVersion**

```text
0000  4d 57 52 44 00 63 01 00 00 00 00 00 cd 62 67 f5
```

