# SPDX-License-Identifier: GPL-3.0-or-later
"""vendor/extract_ported.py DL BIN - the programs and DLLs of the packages
vendor/setup_ported.sh downloaded (ADR-0175 addendum, 2026-12-09).

From the ZIP files: the files under @unixroot/usr/bin and @unixroot/usr/lib
ending in .exe or .dll; from the RPM file: the same from its gzip'd cpio
payload (only the new ASCII format, 070701). Each is written to BIN under
its base name in lower case, never a path from the archive, so a name with
'..' or '/' cannot leave BIN. Standard library only (the CI image has no
unzip or cpio)."""

import gzip
import os
import struct
import sys
import zipfile

WANTED_DIRS = ("@unixroot/usr/bin/", "@unixroot/usr/lib/")


def wanted(name):
    """The base name to write `name` to, or None."""
    name = name.lstrip("./")
    if not name.startswith(WANTED_DIRS):
        return None
    base = name.rsplit("/", 1)[-1].lower()
    if not base.endswith((".exe", ".dll")) or base in ("", ".", ".."):
        return None
    return base


def write(bin_dir, base, data):
    with open(os.path.join(bin_dir, base), "wb") as f:
        f.write(data)


def from_zip(path, bin_dir):
    with zipfile.ZipFile(path) as z:
        for info in z.infolist():
            base = wanted(info.filename)
            if base and not info.is_dir():
                write(bin_dir, base, z.read(info))


def rpm_payload(data):
    """The RPM's payload: after the 96-byte lead, the signature header
    (padded to 8 bytes) and the main header."""
    if data[:4] != b"\xed\xab\xee\xdb":
        raise ValueError("not an RPM file")

    def header_end(off):
        if data[off:off + 3] != b"\x8e\xad\xe8":
            raise ValueError("bad RPM header")
        count, size = struct.unpack_from(">II", data, off + 8)
        return off + 16 + count * 16 + size

    sig_end = header_end(96)
    return data[header_end((sig_end + 7) // 8 * 8):]


def from_rpm(path, bin_dir):
    with open(path, "rb") as f:
        cpio = gzip.decompress(rpm_payload(f.read()))
    at = 0
    while at + 110 <= len(cpio):
        if cpio[at:at + 6] != b"070701":
            raise ValueError("not a new-format cpio archive")
        fields = [int(cpio[at + 6 + 8 * k: at + 14 + 8 * k], 16) for k in range(13)]
        size, name_size = fields[6], fields[11]
        name_at = at + 110
        name = cpio[name_at:name_at + name_size - 1].decode("utf-8", "replace")
        data_at = (name_at + name_size + 3) & ~3
        if name == "TRAILER!!!":
            break
        base = wanted(name)
        if base:
            write(bin_dir, base, cpio[data_at:data_at + size])
        at = (data_at + size + 3) & ~3


def main():
    dl, bin_dir = sys.argv[1], sys.argv[2]
    for name in sorted(os.listdir(dl)):
        path = os.path.join(dl, name)
        if name.endswith(".zip"):
            from_zip(path, bin_dir)
        elif name.endswith(".rpm"):
            from_rpm(path, bin_dir)


if __name__ == "__main__":
    main()
