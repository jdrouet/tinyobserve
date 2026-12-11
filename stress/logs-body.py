#!/usr/bin/env python3
"""Writes one OTLP logs request of RECORDS records, shaped like the k6 logs template, for LOGS_BODY.

Usage: stress/logs-body.py RECORDS OUT. Timestamps hold the sentinel that k6 patches per request.
"""
import struct
import sys

SENTINEL = 0x5A5A5A5A5A5A5A5A
SEVERITIES = [(9, "INFO"), (13, "WARN"), (17, "ERROR"), (5, "DEBUG")]


def varint(n):
    out = bytearray()
    while n > 127:
        out.append((n & 127) | 128)
        n >>= 7
    out.append(n)
    return bytes(out)


def key(field, wire):
    return varint(field * 8 + wire)


def ld(field, body):
    return key(field, 2) + varint(len(body)) + body


def s(field, text):
    return ld(field, text.encode())


def kv(k, v):
    return s(1, k) + ld(2, s(1, v))


def record(i):
    severity, text = SEVERITIES[i % len(SEVERITIES)]
    body = f"stress log 0-{i}: request handled for user {i % 97} in {i % 250} ms"
    return b"".join([
        key(1, 1) + struct.pack("<Q", SENTINEL),
        key(2, 0) + varint(severity),
        s(3, text),
        ld(5, s(1, body)),
        ld(6, kv("http.route", f"/route/{i % 20}")),
        key(8, 5) + struct.pack("<I", 1),
        key(11, 1) + struct.pack("<Q", SENTINEL),
    ])


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    records = b"".join(ld(2, record(i)) for i in range(int(sys.argv[1])))
    resource = ld(1, ld(1, kv("service.name", "stress-svc-0")))
    with open(sys.argv[2], "wb") as f:
        f.write(ld(1, resource + ld(2, records)))


if __name__ == "__main__":
    main()
