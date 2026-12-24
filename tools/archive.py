#!/usr/bin/env python3
"""Reads files out of the game's archives.

  archive.py get PATH [OUT]        one file, unpacked: /shader/gxposteffect.shaderbnd.dcx
  archive.py list PATH             what is in a binder (…bnd.dcx)
  archive.py unpack PATH FOLDER    every file of a binder
  archive.py has PATH...           which archive has it

The archives have no list of names, only hashes of them, so a path has to be known. The keys come from the game's own
exe. ELDEN_RING is the game's folder, else the test copy in .rig/game.
"""
import base64
import os
import re
import struct
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
GAME = os.environ.get("ELDEN_RING", os.path.join(HERE, "..", ".rig", "game"))
CACHE = os.path.join(HERE, "..", "work", "archives")
ARCHIVES = ["Data0", "Data1", "Data2", "Data3", "DLC", "sd/sd", "sd/sd_dlc02"]


def _integer(data, at):
    size = data[at + 1]
    at += 2
    if size & 0x80:
        count = size & 0x7F
        size = int.from_bytes(data[at:at + count], "big")
        at += count
    return at, size


def _keys():
    exe = open(os.path.join(GAME, "eldenring.exe"), "rb").read()
    keys = []
    for m in re.finditer(rb"-----BEGIN RSA PUBLIC KEY-----[\s\S]{200,900}?-----END RSA PUBLIC KEY-----", exe):
        raw = base64.b64decode(b"".join(m.group(0).split(b"\n")[1:-1]))
        at, _ = _integer(raw, 0)
        n_at, n_size = _integer(raw, at)
        e_at, e_size = _integer(raw, n_at + n_size)
        keys.append((int.from_bytes(raw[n_at:n_at + n_size], "big"), int.from_bytes(raw[e_at:e_at + e_size], "big")))
    return keys


def path_hash(path):
    value = 0
    for c in "/" + path.lower().replace("\\", "/").lstrip("/"):
        value = (value * 0x85 + ord(c)) & 0xFFFFFFFFFFFFFFFF
    return value


def _head(name, keys):
    """The archive's list of files. Unlocking it takes seconds, so the result is kept."""
    source = os.path.join(GAME, name + ".bhd")
    kept = os.path.join(CACHE, name.replace("/", "_") + ".bhd5")
    if os.path.exists(kept) and os.path.getmtime(kept) >= os.path.getmtime(source):
        return open(kept, "rb").read()
    raw = open(source, "rb").read()
    for n, e in keys():
        block = lambda i: pow(int.from_bytes(raw[i:i + 256], "big"), e, n).to_bytes(256, "big")[1:]
        if block(0)[:4] == b"BHD5":
            head = b"".join(block(i) for i in range(0, len(raw), 256))
            os.makedirs(CACHE, exist_ok=True)
            open(kept, "wb").write(head)
            return head
    raise ValueError(f"no key fits {name}")


class Archive:
    def __init__(self, name, keys):
        self.name = name
        self.data = open(os.path.join(GAME, name + ".bdt"), "rb")
        self.head = _head(name, keys)
        self.files = {}
        buckets, at = struct.unpack_from("<ii", self.head, 16)
        for i in range(buckets):
            count, first = struct.unpack_from("<ii", self.head, at + 8 * i)
            for j in range(count):
                h, padded, size, offset, _sha, aes = struct.unpack_from("<QiiQQQ", self.head, first + 40 * j)
                self.files[h] = (padded, size, offset, aes)

    def read(self, h):
        padded, _size, offset, aes = self.files[h]
        self.data.seek(offset)
        out = bytearray(self.data.read(padded))
        if aes:
            from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
            key = self.head[aes:aes + 16]
            for r in range(struct.unpack_from("<i", self.head, aes + 16)[0]):
                start, end = struct.unpack_from("<qq", self.head, aes + 20 + 16 * r)
                if 0 <= start < end:
                    cipher = Cipher(algorithms.AES(key), modes.ECB()).decryptor()
                    out[start:end] = cipher.update(bytes(out[start:end])) + cipher.finalize()
        return bytes(out)


_archives = None


def archives():
    global _archives
    if _archives is None:
        _archives = [Archive(a, _keys) for a in ARCHIVES if os.path.exists(os.path.join(GAME, a + ".bhd"))]
    return _archives


def decompress(data):
    if data[:4] != b"DCX\0":
        return data
    size, packed = struct.unpack_from(">II", data, 0x1C)
    kind = data[0x28:0x2C]
    body = data[data.index(b"DCA\0") + 8:][:packed]
    if kind == b"DFLT":
        return zlib.decompress(body)
    if kind == b"ZSTD":
        try:
            from compression import zstd
        except ImportError:
            import zstandard as zstd
        return zstd.decompress(body)
    if kind == b"KRAK":
        import oodle
        return oodle.decompress(body, size)
    raise ValueError(f"unknown compression {kind}")


def get(path):
    h = path_hash(path)
    for a in archives():
        if h in a.files:
            return decompress(a.read(h))
    raise KeyError(path)


def binder(data):
    """(name, bytes) of every file in a BND4."""
    if data[:4] != b"BND4":
        raise ValueError("not a binder")
    count = struct.unpack_from("<i", data, 0xC)[0]
    unicode, kind = data[0x30], data[0x31]
    entry = struct.unpack_from("<q", data, 0x20)[0]
    for i in range(count):
        at = 0x40 + entry * i
        packed = struct.unpack_from("<q", data, at + 8)[0]
        at += 16
        if entry in (0x24, 0x28):
            at += 8
        offset = struct.unpack_from("<I", data, at)[0]
        name_at = struct.unpack_from("<I", data, at + 8)[0]
        if unicode:
            end = name_at
            while data[end:end + 2] != b"\0\0":
                end += 2
            name = data[name_at:end].decode("utf-16le")
        else:
            name = data[name_at:data.index(b"\0", name_at)].decode("shift-jis")
        yield name, data[offset:offset + packed]


def main(words):
    if len(words) >= 2 and words[0] == "get":
        data = get(words[1])
        open(words[2] if len(words) > 2 else os.path.basename(words[1]).removesuffix(".dcx"), "wb").write(data)
        print(len(data), "bytes")
    elif len(words) == 2 and words[0] == "list":
        for name, data in binder(get(words[1])):
            print(len(data), name)
    elif len(words) == 3 and words[0] == "unpack":
        os.makedirs(words[2], exist_ok=True)
        count = 0
        for name, data in binder(get(words[1])):
            open(os.path.join(words[2], re.sub(r"[^\w.\[\]-]", "_", re.split(r"[\\/]", name)[-1])), "wb").write(data)
            count += 1
        print(count, "files")
    elif len(words) >= 2 and words[0] == "has":
        for path in words[1:]:
            h = path_hash(path)
            print(path, next((a.name for a in archives() if h in a.files), "-"))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
