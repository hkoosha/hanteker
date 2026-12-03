#!/usr/bin/env python3
"""Takes apart and puts together the .dfu files of ST's DfuSe, as Hantek
ships its firmware in.

    dfu.py info FIRMWARE.dfu
    dfu.py unpack FIRMWARE.dfu APP.bin
    dfu.py pack --like FIRMWARE.dfu APP.bin NEW.dfu

A file is a prefix of 11 bytes, then targets, each with a header of 274 bytes
and its elements, each an address, a length and the data, and at the end a
suffix of 16 bytes. The suffix ends with a CRC of all that is before it. The
lengths in the prefix and in the target header and the CRC are what has to be
made anew when the data changes: `pack` does that, and takes everything else,
the name of the target and the ids of the device, from the file given with
--like.
"""

import argparse
import struct
import sys
import zlib
from dataclasses import dataclass, field

PREFIX = struct.Struct("<5sBIB")
TARGET = struct.Struct("<6sBI255sII")
ELEMENT = struct.Struct("<II")
SUFFIX = struct.Struct("<HHHH3sBI")


class DfuError(Exception):
    pass


@dataclass
class Target:
    alt: int
    named: int
    name: bytes  # all 255 bytes: what is after the name's end is not zeroes
    elements: list = field(default_factory=list)  # of (address, data)


@dataclass
class Dfu:
    targets: list
    device: int
    product: int
    vendor: int
    dfu_version: int = 0x011A


def crc(data):
    """The CRC of the suffix: a CRC-32 as everywhere, but not inverted at the end."""
    return zlib.crc32(data) ^ 0xFFFFFFFF


def parse(data):
    if len(data) < PREFIX.size + SUFFIX.size:
        raise DfuError("too short for a DfuSe file")
    device, product, vendor, dfu_version, signature, suffix_len, stored = SUFFIX.unpack(
        data[-SUFFIX.size :]
    )
    if signature != b"UFD" or suffix_len != SUFFIX.size:
        raise DfuError("no DFU suffix")
    if crc(data[:-4]) != stored:
        raise DfuError(f"CRC is {crc(data[:-4]):08x}, the file says {stored:08x}")

    magic, version, image_size, num_targets = PREFIX.unpack_from(data, 0)
    if magic != b"DfuSe" or version != 1:
        raise DfuError("not a DfuSe file of version 1")
    if image_size != len(data) - SUFFIX.size:
        raise DfuError("the length in the prefix does not fit the file")

    dfu = Dfu([], device, product, vendor, dfu_version)
    at = PREFIX.size
    for _ in range(num_targets):
        magic, alt, named, name, size, num_elements = TARGET.unpack_from(data, at)
        if magic != b"Target":
            raise DfuError(f"no target at {at}")
        at += TARGET.size
        end = at + size
        target = Target(alt, named, name)
        for _ in range(num_elements):
            address, length = ELEMENT.unpack_from(data, at)
            at += ELEMENT.size
            target.elements.append((address, data[at : at + length]))
            at += length
        if at != end:
            raise DfuError("the length of a target does not fit its elements")
        dfu.targets.append(target)
    if at != len(data) - SUFFIX.size:
        raise DfuError("something between the last target and the suffix")
    return dfu


def build(dfu):
    body = b""
    for target in dfu.targets:
        elements = b"".join(
            ELEMENT.pack(address, len(data)) + data for address, data in target.elements
        )
        body += TARGET.pack(
            b"Target", target.alt, target.named, target.name, len(elements), len(target.elements)
        )
        body += elements
    out = PREFIX.pack(b"DfuSe", 1, PREFIX.size + len(body), len(dfu.targets)) + body
    out += SUFFIX.pack(dfu.device, dfu.product, dfu.vendor, dfu.dfu_version, b"UFD", SUFFIX.size, 0)[:-4]
    return out + struct.pack("<I", crc(out))


def single_image(dfu):
    """The address and the data of a file that holds one image, as Hantek's do."""
    if len(dfu.targets) != 1 or len(dfu.targets[0].elements) != 1:
        raise DfuError("not a file with a single image")
    return dfu.targets[0].elements[0]


def read(path):
    with open(path, "rb") as file:
        return parse(file.read())


def main():
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    commands = parser.add_subparsers(dest="command", required=True)
    info = commands.add_parser("info", help="tell what is in a file, and check its CRC")
    info.add_argument("dfu")
    unpack = commands.add_parser("unpack", help="write the image of a file out")
    unpack.add_argument("dfu")
    unpack.add_argument("image")
    pack = commands.add_parser("pack", help="make a file from an image")
    pack.add_argument("--like", required=True, metavar="DFU", help="the file to be alike")
    pack.add_argument("--address", type=lambda x: int(x, 0), help="where the image goes, if not where that of --like does")
    pack.add_argument("image")
    pack.add_argument("dfu")
    args = parser.parse_args()

    try:
        if args.command == "info":
            dfu = read(args.dfu)
            print(f"device {dfu.vendor:04x}:{dfu.product:04x}, version {dfu.device:04x}, CRC good")
            for target in dfu.targets:
                name = target.name.split(b"\0")[0].decode("ascii", "replace")
                print(f"target {target.alt} \"{name}\"")
                for address, data in target.elements:
                    print(f"  0x{address:08x} to 0x{address + len(data):08x}, {len(data)} bytes")
        elif args.command == "unpack":
            address, data = single_image(read(args.dfu))
            with open(args.image, "wb") as file:
                file.write(data)
            print(f"{len(data)} bytes for 0x{address:08x}")
        elif args.command == "pack":
            dfu = read(args.like)
            address, _ = single_image(dfu)
            with open(args.image, "rb") as file:
                data = file.read()
            if args.address is not None:
                address = args.address
            dfu.targets[0].elements[0] = (address, data)
            with open(args.dfu, "wb") as file:
                file.write(build(dfu))
            print(f"{len(data)} bytes for 0x{address:08x}")
    except struct.error:
        sys.exit("dfu.py: the file ends in the middle of what it describes")
    except (DfuError, OSError) as error:
        sys.exit(f"dfu.py: {error}")


if __name__ == "__main__":
    main()
