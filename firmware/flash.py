#!/usr/bin/env python3
"""Writes a .dfu file to the device with dfu-util, and checks what was written.

    flash.py FIRMWARE.dfu
    flash.py --backup backup.bin FIRMWARE.dfu

The device has to be in DFU mode: off, then on with F1 held, then USB. See
../FIRMWARE.md. Take a backup before the first write, with --backup: it is
the only copy of the data of the unit.

Needs dfu-util. It does not take Hantek's files itself, since they name
another product than the bootloader is: this takes the image out, after
checking the CRC of the file, and gives it that.
"""

import argparse
import pathlib
import shutil
import struct
import subprocess
import sys
import tempfile

import dfu

DEVICE = "0483:df11"
FLASH_BASE = 0x08000000
FLASH_SIZE = 0x80000
# Below is the bootloader, which writes over itself if told to.
APP_BASE = 0x08005000
# Where the application saves its settings and waveforms, and the data of
# the unit, of which no file has a copy. Nothing above the blank pages may
# be written over by an image: see ../firmware/README.md.
APP_END = 0x0804B000


class FlashError(Exception):
    pass


def check_image(address, image):
    """Refuses what would not start, or would write where no application is."""
    if address != APP_BASE:
        raise FlashError(f"the image is for 0x{address:08x}, not for 0x{APP_BASE:08x}")
    if len(image) < 8:
        raise FlashError("the image is too short to be an application")
    if address + len(image) > APP_END:
        raise FlashError(
            f"the image ends at 0x{address + len(image):08x}, where the application saves its data from 0x{APP_END:08x}"
        )
    stack, reset = struct.unpack_from("<II", image, 0)
    # What the bootloader looks at before it starts an application.
    if stack & 0x2FFE0000 != 0x20000000:
        raise FlashError(f"the first word, 0x{stack:08x}, is not a stack in RAM: the bootloader would not start it")
    if not (address <= reset < address + len(image) and reset & 1):
        raise FlashError(f"the reset vector, 0x{reset:08x}, does not point into the image")


def dfu_util(program, *arguments):
    command = [program, "-d", DEVICE, "-a", "0", *arguments]
    print("$ " + " ".join(command), flush=True)
    return subprocess.run(command).returncode


def upload(program, address, length, path):
    """Reads flash into a file that is not there yet: dfu-util writes over none."""
    if dfu_util(program, "-s", f"0x{address:08x}:0x{length:x}", "-U", str(path)) != 0:
        raise FlashError("dfu-util could not read the flash. Is the device in DFU mode?")
    data = path.read_bytes()
    if len(data) != length:
        raise FlashError(f"read {len(data)} bytes of 0x{length:x}")
    return data


def main():
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    parser.add_argument("dfu", help="the firmware, as a .dfu file")
    parser.add_argument("--backup", type=pathlib.Path, metavar="FILE", help="read all of the flash into FILE first")
    parser.add_argument("--stay", action="store_true", help="stay in DFU mode after writing")
    parser.add_argument("--dfu-util", default="dfu-util", metavar="PATH", help="the dfu-util to use")
    args = parser.parse_args()

    try:
        # Reading the file checks its CRC.
        address, image = dfu.single_image(dfu.read(args.dfu))
        check_image(address, image)
        print(f"{args.dfu}: CRC good, {len(image)} bytes for 0x{address:08x}")

        program = shutil.which(args.dfu_util)
        if program is None:
            raise FlashError(f"{args.dfu_util} not found")
        if args.backup is not None and args.backup.exists():
            raise FlashError(f"{args.backup} is there already")

        with tempfile.TemporaryDirectory() as scratch:
            scratch = pathlib.Path(scratch)

            if args.backup is not None:
                # Twice, since the bootloader has no checksum of what it sends.
                first = upload(program, FLASH_BASE, FLASH_SIZE, scratch / "backup1.bin")
                second = upload(program, FLASH_BASE, FLASH_SIZE, scratch / "backup2.bin")
                if first != second:
                    raise FlashError("two reads of the flash differ: nothing was written")
                args.backup.write_bytes(first)
                print(f"{args.backup}: {len(first)} bytes, read twice and the same")

            (scratch / "app.bin").write_bytes(image)
            if dfu_util(program, "-s", f"0x{address:08x}", "-D", str(scratch / "app.bin")) != 0:
                raise FlashError(
                    "dfu-util could not write. If it began to, the device may not start: "
                    "it still gets into DFU mode with F1, write again"
                )

            if upload(program, address, len(image), scratch / "after.bin") != image:
                raise FlashError(
                    "what is in the flash is not what was written. "
                    "Do not leave DFU mode: write again"
                )
            print("read back and the same as the file")

        if args.stay:
            print("the device is still in DFU mode")
        # dfu-util may call it an error that the device is gone after it left.
        elif dfu_util(program, "-s", f"0x{address:08x}:leave") != 0:
            print("dfu-util did not tell that the device left DFU mode: if it did not, turn it off and on")
    except (dfu.DfuError, FlashError, OSError) as error:
        sys.exit(f"flash.py: {error}")


if __name__ == "__main__":
    main()
