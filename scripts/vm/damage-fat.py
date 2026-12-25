#!/usr/bin/env python3
"""Damage that fsck.fat cannot repair, for a VM's /boot (docs/RESCUE.md, "A /boot that the file check cannot repair").

    damage-fat.py PARTITION PATH [middle]

PARTITION is a FAT32 that is NOT mounted, PATH a file or folder on it. The last cluster of its chain, or with "middle" the one at
half of it, is marked as bad in every FAT: fsck.fat 4.2 then gives up at each run ("Internal error: next_cluster on bad cluster")
and changes nothing. Marked at the end a file can still be read; in the middle the kernel gives an error, and a folder just looks
shorter. Never for a disk that anybody needs."""
import os
import struct
import sys

BAD = 0x0FFFFFF7


def main():
    if len(sys.argv) not in (3, 4) or sys.argv[3:] not in ([], ["middle"]):
        sys.exit(__doc__)
    disk = os.open(sys.argv[1], os.O_RDWR | os.O_EXCL)
    read = lambda at, length: os.pread(disk, length, at)
    first = read(0, 512)
    sector, per_cluster, reserved, tables = struct.unpack_from("<HBHB", first, 11)
    (short_table,), (table,), (root,) = (struct.unpack_from(f, first, at) for f, at in (("<H", 22), ("<I", 36), ("<I", 44)))
    if short_table or not sector:
        sys.exit("not FAT32")
    size, data = sector * per_cluster, (reserved + tables * table) * sector
    entry = lambda cluster: reserved * sector + 4 * cluster

    def chain(cluster):
        out = []
        while 2 <= cluster < BAD:
            out.append(cluster)
            cluster = struct.unpack("<I", read(entry(cluster), 4))[0] & 0x0FFFFFFF
        return out

    def names(folder):
        long = b""
        for cluster in chain(folder):
            content = read(data + (cluster - 2) * size, size)
            for e in (content[i:i + 32] for i in range(0, size, 32)):
                if e[0] == 0:
                    return
                if e[0] == 0xE5 or e[11] == 8:
                    long = b""
                elif e[11] == 15:
                    long = e[1:11] + e[14:26] + e[28:32] + (b"" if e[0] & 0x40 else long)
                else:
                    short = e[:8].decode("latin1").strip() + ("." + e[8:11].decode("latin1").strip()).rstrip(".")
                    name = long.decode("utf-16le").split("\0")[0] or short
                    yield name.lower(), struct.unpack_from("<H", e, 26)[0] | struct.unpack_from("<H", e, 20)[0] << 16
                    long = b""

    cluster = root
    for part in sys.argv[2].strip("/").split("/"):
        cluster = dict(names(cluster)).get(part.lower()) or sys.exit(f"{part}: not there, or empty")
    clusters = chain(cluster)
    at = (len(clusters) - 1) // 2 if sys.argv[3:] else len(clusters) - 1
    for n in range(tables):
        os.pwrite(disk, struct.pack("<I", BAD), entry(clusters[at]) + n * table * sector)
    os.fsync(disk)
    print(f"marked cluster {at + 1} of {len(clusters)}")


main()
