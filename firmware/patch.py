#!/usr/bin/env python3
"""Builds the patch and puts it into Hantek's firmware.

    patch.py HantekHTX2021090901.dfu

Writes, to build/ next to this script or to where -o says:

    hanteker.bin    the patched application, for dfu-util
    hanteker.dfu    the same as a .dfu file like Hantek's

Without the stock image it only compiles the patch, into patch.bin.

Needs arm-none-eabi-gcc. See README.md for what the patch does.
"""

import argparse
import hashlib
import pathlib
import struct
import subprocess
import sys

import dfu

HERE = pathlib.Path(__file__).resolve().parent

# The application the addresses in the patch are of.
APP_BASE = 0x08005000
APP_SHA256 = "4a8860e89a79bc5ca595405961111171cf2784582a6405d17ff3c6c23aaa1915"
# Where the patch is linked to, as in patch.ld, and the first address that is
# not its own any more.
PATCH_BASE = 0x08041800
PATCH_END = 0x08042000

# The start values of the variables are the end of the application, packed:
# README.md has the packing. Twice their packed length is in the table of what
# is done at start.
PACKED_BASE = 0x08040A24
PACKED_LENGTH_AT = 0x0803F918
RAM_BASE = 0x20000000
# The version is a string among them. The device shows it and answers device
# read 0x0a with it; it compares it with nothing.
VERSION_AT = 0x20001CE0
STOCK_VERSION = b"2021090901"
VERSION = b"2026120301"

CFLAGS = [
    "-mcpu=cortex-m3",
    "-mthumb",
    "-Os",
    "-std=c11",
    "-ffreestanding",
    "-fno-builtin",
    # Or the loops that copy become calls of a memcpy that is not there.
    "-fno-tree-loop-distribute-patterns",
    "-Wall",
    "-Wextra",
    "-Werror",
]


def check(condition, message):
    """Ends with `message` unless `condition`: not an assert, which `python -O` leaves out."""
    if not condition:
        sys.exit(f"patch.py: {message}")


def branch(at, to, link):
    """The four bytes of a Thumb-2 "b.w" or "bl" at `at` to `to`."""
    offset = to - (at + 4)
    check(offset % 2 == 0 and -(1 << 24) <= offset < (1 << 24), "branch too far")
    s = (offset >> 24) & 1
    j1 = ~((offset >> 23) ^ s) & 1
    j2 = ~((offset >> 22) ^ s) & 1
    high = 0xF000 | s << 10 | (offset >> 12) & 0x3FF
    low = (0xD000 if link else 0x9000) | j1 << 13 | j2 << 11 | (offset >> 1) & 0x7FF
    return struct.pack("<HH", high, low)


def short_branch(at, to):
    """The two bytes of a Thumb "b.n"."""
    offset = to - (at + 4)
    check(offset % 2 == 0 and -(1 << 11) <= offset < (1 << 11), "branch too far")
    return struct.pack("<H", 0xE000 | (offset >> 1) & 0x7FF)


NOP = bytes.fromhex("00bf")


def changes(symbols):
    """What is changed in the stock code: (address, stock bytes, new bytes, why)."""
    return [
        (
            0x080324CA,
            # movs r0, #0; ldr r0, =0x2000cb8c
            bytes.fromhex("00207048"),
            branch(0x080324CA, symbols["hook_read_capture"], link=False),
            "scope read 0x16: to the patch first",
        ),
        (
            0x080325BE,
            # bl 0x08011270; movs r5, #0
            bytes.fromhex("def757fe0025"),
            branch(0x080325BE, symbols["patch_read_memory"], link=True)
            + short_branch(0x080325C2, 0x08032686),
            "scope read 0x17: the patch in place of the stock code",
        ),
        (
            0x08033C96,
            # beq.w 0x08034126; b.n 0x08034166
            bytes.fromhex("00f0468264e2"),
            branch(0x08033C96, symbols["hook_device_read"], link=False) + NOP,
            "device read: commands the stock code does not know go to the patch",
        ),
        (
            0x0800ED80,
            # bl 0x0801e20e
            bytes.fromhex("0ff045fa"),
            branch(0x0800ED80, symbols["patch_input_set_1"], link=True),
            "channel 1 on or off: the pulse of the relay as long as was set",
        ),
        (
            0x0800ED98,
            # bl 0x0801e274
            bytes.fromhex("0ff06cfa"),
            branch(0x0800ED98, symbols["patch_input_set_2"], link=True),
            "channel 2 on or off: the same",
        ),
        (
            0x0801116C,
            # bl 0x0801e6a4
            bytes.fromhex("0df09afa"),
            branch(0x0801116C, symbols["patch_capture_status"], link=True),
            "fetching a capture: an end address the FPGA did not answer is read again",
        ),
        (
            0x0801118E,
            # bl 0x0801e748
            bytes.fromhex("0df0dbfa"),
            NOP + NOP,
            "fetching a capture: the end address is not read once more, unlooked at",
        ),
        (
            0x08011240,
            # bl 0x0801cdc4
            bytes.fromhex("0bf0c0fd"),
            branch(0x08011240, symbols["patch_capture_samples"], link=True),
            "fetching a capture: samples the FPGA did not answer are read again",
        ),
        (
            0x08033274,
            # ldrb r0, [r6, #5]; cmp r0, #1; bne.n 0x0803328e; movs r0, #1
            bytes.fromhex("7079012809d10120"),
            branch(0x08033274, symbols["patch_remote"], link=True)
            + branch(0x08033278, 0x08033BD0, link=False),
            "remote control: the patch sets it",
        ),
        (
            0x080368B8,
            # bl 0x08034184
            bytes.fromhex("fdf764fc"),
            branch(0x080368B8, symbols["patch_remote_poll"], link=True),
            "remote control: the screen says so, once nothing draws over it",
        ),
    ]


def unpack(packed):
    """The start values, and where each piece of the packing begins: in
    `packed` and in the values. The end of both is the last of these."""
    values = bytearray()
    pieces = []
    at = 0
    while at < len(packed):
        pieces.append((at, len(values)))
        t = packed[at]
        at += 1
        count = t & 3
        if count == 0:
            count = packed[at] + 3
            at += 1
        length = t >> 4
        if length == 15:
            length = packed[at] + 15
            at += 1
        values += packed[at : at + count - 1]
        at += count - 1
        if length:
            distance = packed[at]
            at += 1
            high = t >> 2 & 3
            if high == 3:
                high = packed[at]
                at += 1
            distance += high << 8
            for _ in range(length + 2):
                values.append(values[-distance])
    pieces.append((at, len(values)))
    return bytes(values), pieces


def set_version(image):
    """Gives the image with VERSION in place of the version of the stock one."""
    start = PACKED_BASE - APP_BASE
    length_at = PACKED_LENGTH_AT - APP_BASE
    packed = bytes(image[start:])
    check(struct.unpack_from("<I", image, length_at)[0] == 2 * len(packed), "the length of the start values is not where it was")
    values, pieces = unpack(packed)
    at = VERSION_AT - RAM_BASE
    end = at + len(STOCK_VERSION)
    check(len(VERSION) == len(STOCK_VERSION), "the version is not as long as the stock one")
    if values[at:end] != STOCK_VERSION:
        sys.exit(f"patch.py: not the stock version at 0x{VERSION_AT:08x}")
    new_values = values[:at] + VERSION + values[end:]

    # The pieces that give the version go in again as bytes to copy as they
    # are, which is longer. What comes after them is not touched by that: a
    # piece copies from a distance back in the values, not in what is packed.
    packed_from, values_from = max(piece for piece in pieces if piece[1] <= at)
    packed_to, values_to = min(piece for piece in pieces if piece[1] >= end)
    plain = new_values[values_from:values_to]
    check(2 <= len(plain) <= 257, "the start values around the version do not fit one piece")
    new_packed = packed[:packed_from] + bytes([0, len(plain) - 2]) + plain + packed[packed_to:]
    check(unpack(new_packed)[0] == new_values, "the start values do not unpack to what was meant")

    image = bytearray(image[:start]) + new_packed
    # The unpacking ends where this says and nowhere else.
    struct.pack_into("<I", image, length_at, 2 * len(new_packed))
    print(
        f"0x{VERSION_AT:08x}: {STOCK_VERSION.decode()} -> {VERSION.decode()}  "
        f"the version, {len(new_packed) - len(packed)} bytes more of start values"
    )
    return image


def run(*command):
    command = [str(part) for part in command]
    result = subprocess.run(command, capture_output=True, text=True)
    if result.returncode != 0:
        sys.exit(f"patch.py: {' '.join(command)} failed:\n{result.stderr}")
    return result.stdout


def compile_patch(out):
    """Compiles and links the patch. Gives its bytes and where its symbols are."""
    elf = out / "patch.elf"
    blob = out / "patch.bin"
    run(
        "arm-none-eabi-gcc",
        *CFLAGS,
        "-nostdlib",
        "-Wl,--build-id=none",
        "-T",
        HERE / "patch.ld",
        "-Wl,-Map," + str(out / "patch.map"),
        "-o",
        elf,
        HERE / "hooks.S",
        HERE / "patch.c",
    )
    run("arm-none-eabi-objcopy", "-O", "binary", elf, blob)
    symbols = {}
    for line in run("arm-none-eabi-nm", elf).splitlines():
        address, _, name = line.split()
        # Without the bit that says Thumb: these are places to branch to.
        symbols[name] = int(address, 16) & ~1
    return blob.read_bytes(), symbols


def patch(app, blob, symbols):
    if hashlib.sha256(app).hexdigest() != APP_SHA256:
        sys.exit("patch.py: this is not the application of September 2021 the patch is made for")
    if len(blob) > PATCH_END - PATCH_BASE:
        sys.exit(f"patch.py: the patch is {len(blob)} bytes and does not fit its page")
    for name in (
        "hook_read_capture",
        "hook_device_read",
        "patch_read_memory",
        "patch_input_set_1",
        "patch_input_set_2",
        "patch_capture_status",
        "patch_capture_samples",
        "patch_remote",
        "patch_remote_poll",
    ):
        if not PATCH_BASE <= symbols[name] < PATCH_BASE + len(blob):
            sys.exit(f"patch.py: {name} is not in the patch")

    image = bytearray(app)
    for address, stock, new, why in changes(symbols):
        check(len(stock) == len(new), f"the change at 0x{address:08x} is not as long as what it changes")
        at = address - APP_BASE
        if image[at : at + len(stock)] != stock:
            sys.exit(f"patch.py: not the stock code at 0x{address:08x}")
        image[at : at + len(new)] = new
        print(f"0x{address:08x}: {stock.hex()} -> {new.hex()}  {why}")

    image = set_version(image)

    gap = PATCH_BASE - APP_BASE - len(image)
    check(gap >= 0, "the application reaches into the patch")
    # Blank flash, as it is there now.
    image += b"\xff" * gap + blob
    print(f"0x{PATCH_BASE:08x}: {len(blob)} bytes of patch")
    return bytes(image)


def main():
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    parser.add_argument(
        "stock", nargs="?", help="HantekHTX2021090901.dfu; without it the patch is only compiled, as CI does"
    )
    parser.add_argument("-o", "--out", type=pathlib.Path, default=HERE / "build", help="where to write to")
    args = parser.parse_args()

    # A "bl" of the stock code, to see that the instructions made here are right.
    check(branch(0x080325BE, 0x08011270, link=True) == bytes.fromhex("def757fe"), "a branch is not made right")

    if args.stock is None:
        args.out.mkdir(parents=True, exist_ok=True)
        blob, symbols = compile_patch(args.out)
        print(f"{args.out / 'patch.bin'}: {len(blob)} bytes, {len(symbols)} symbols")
        return

    try:
        stock = dfu.read(args.stock)
        address, app = dfu.single_image(stock)
    except (dfu.DfuError, OSError) as error:
        sys.exit(f"patch.py: {args.stock}: {error}")
    if address != APP_BASE:
        sys.exit(f"patch.py: the image is for 0x{address:08x}, not for 0x{APP_BASE:08x}")

    args.out.mkdir(parents=True, exist_ok=True)
    blob, symbols = compile_patch(args.out)
    image = patch(app, blob, symbols)

    stock.targets[0].elements[0] = (APP_BASE, image)
    (args.out / "hanteker.bin").write_bytes(image)
    (args.out / "hanteker.dfu").write_bytes(dfu.build(stock))
    # What was written has to read back as what was meant.
    check(dfu.single_image(dfu.read(args.out / "hanteker.dfu")) == (APP_BASE, image), "the .dfu written does not read back")
    print(f"{args.out / 'hanteker.bin'}: {len(image)} bytes for 0x{APP_BASE:08x}")
    print(f"{args.out / 'hanteker.dfu'}: sha256 of the image {hashlib.sha256(image).hexdigest()}")


if __name__ == "__main__":
    main()
