#!/usr/bin/env python3
"""Tries what the patch adds on a device that has it. Needs pyusb.

    try.py info                 is the patch there?
    try.py capture [BYTES]      one capture, read in one go and the stock way
    try.py memory [FILE]        all of the sample memory, written to FILE
    try.py restart              the timing of the restart that is in force
    try.py restart PULSE WAIT   set it, in ms; 0 0 for the stock 50 50
    try.py rate [BYTES]         captures in a second, one after the other
    try.py drops                how often the FPGA did not answer since the device was turned on

`restart` with --all pulses the relay of a channel that is off too, as the
stock firmware does. What is set stays until the device is turned off.

It only reads, but for `restart PULSE WAIT`. Reading a capture or the memory starts the scope again, as it
always does. No hanteker_gui or hanteker_cli may have the device meanwhile.
"""

import argparse
import sys
import time

import usb.core
import usb.util

WRITE_ENDPOINT = 0x02
READ_ENDPOINT = 0x81
PACKET = 64
# The device holds no more of a capture. A stock request for more has the
# stock firmware write behind its buffer.
CAPTURE_MAX = 6144

FUNC_SCOPE_READ = 0x0100
FUNC_DEVICE_READ = 0x0103
SCOPE_CAPTURE = 0x16
SCOPE_MEMORY = 0x17
PATCH_INFO = 0x50
PATCH_RESTART = 0x51
PATCH_DROPS = 0x52
RESTART_SET = 0x5A
RESTART_SKIP_OFF = 0x01
NOT_READY = bytes([0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF])
# Two channels of 6144 samples: no more than that is in the memory.
MEMORY_MOST = 2 * 6144


def command(function, cmd, low=0, high=0, last=0):
    return bytes(
        [0, 0x0A, function & 0xFF, function >> 8, cmd, low & 0xFF, low >> 8, high & 0xFF, high >> 8, last]
    )


def capture_command(total, stream):
    # The device adds the two values up.
    return command(FUNC_SCOPE_READ, SCOPE_CAPTURE, total // 2, total - total // 2, 1 if stream else 0)


def whole_packets(size):
    return (size + PACKET - 1) // PACKET * PACKET


def patch_info(device):
    """The version and the features of the patch, or None on a stock firmware."""
    device.write(WRITE_ENDPOINT, command(FUNC_DEVICE_READ, PATCH_INFO))
    # A stock firmware sends its last reply again, which is never this one.
    reply = bytes(device.read(READ_ENDPOINT, PACKET, 1000))
    if len(reply) == 6 and reply[:4] == bytes([0x55, 6, 0x03, PATCH_INFO]):
        return reply[4], reply[5]
    return None


def restart(device, timing=None):
    """Sets the timing of the restart, (pulse, wait, flags), if one is given. What is in force."""
    request = bytearray(command(FUNC_DEVICE_READ, PATCH_RESTART))
    if timing is not None:
        request[5:9] = bytes([*timing, RESTART_SET])
    device.write(WRITE_ENDPOINT, bytes(request))
    reply = bytes(device.read(READ_ENDPOINT, PACKET, 1000))
    if len(reply) != 7 or reply[:4] != bytes([0x55, 7, 0x03, PATCH_RESTART]):
        sys.exit("try.py: this patch can not set the timing of the restart")
    return reply[4], reply[5], reply[6]


def capture_stream(device, total):
    device.write(WRITE_ENDPOINT, capture_command(total, stream=True))
    data = bytes(device.read(READ_ENDPOINT, whole_packets(total), 1000))
    return None if data == NOT_READY else data


def capture_stock(device, total):
    request = capture_command(total, stream=False)
    data = b""
    while len(data) < total:
        device.write(WRITE_ENDPOINT, request)
        packet = bytes(device.read(READ_ENDPOINT, PACKET, 1000))
        if not data and packet == NOT_READY:
            return None
        data += packet
    return data


def timed(read, device, total):
    """Reads a capture, waiting for one to be there. The data and how long the read of it took."""
    for _ in range(2500):
        started = time.monotonic()
        data = read(device, total)
        if data is not None:
            return data, time.monotonic() - started
        time.sleep(0.002)
    sys.exit("try.py: no capture: is a channel on, and does the scope trigger?")


def main():
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("info")
    capture = commands.add_parser("capture")
    capture.add_argument("bytes", nargs="?", type=int, default=1200, help="samples times channels that are on")
    memory = commands.add_parser("memory")
    memory.add_argument("file", nargs="?", default="memory.bin")
    timing = commands.add_parser("restart")
    timing.add_argument("pulse", nargs="?", type=int)
    timing.add_argument("wait", nargs="?", type=int)
    timing.add_argument("--all", action="store_true", help="pulse for channels that are off too")
    commands.add_parser("drops")
    rate = commands.add_parser("rate")
    rate.add_argument("bytes", nargs="?", type=int, default=1200)
    args = parser.parse_args()
    if getattr(args, "bytes", None) is not None and not 1 <= args.bytes <= CAPTURE_MAX:
        sys.exit(f"try.py: 1 to {CAPTURE_MAX} bytes, not {args.bytes}")

    device: usb.core.Device = usb.core.find(idVendor=0x0483, idProduct=0x2D42)  # type: ignore[assignment]
    if device is None:
        sys.exit("try.py: no device")
    usb.util.claim_interface(device, 0)
    try:
        info = patch_info(device)
        if info is None:
            sys.exit("try.py: the device has the stock firmware")
        if args.command == "info":
            print(f"patch version {info[0]}, features {info[1]:#04x}")

        if args.command == "capture":
            data, took = timed(capture_stream, device, args.bytes)
            print(f"in one go:  {len(data)} bytes in {took * 1000:.1f} ms")
            data, took = timed(capture_stock, device, args.bytes)
            print(f"stock way:  {len(data)} bytes in {took * 1000:.1f} ms")
        elif args.command == "restart":
            timing = None
            if args.pulse is not None and args.wait is not None:
                timing = (args.pulse, args.wait, 0 if args.all else RESTART_SKIP_OFF)
            pulse, wait, flags = restart(device, timing)
            which = "channels that are on" if flags & RESTART_SKIP_OFF else "both channels"
            print(f"pulse {pulse} ms, then {wait} ms of waiting, for {which}")
        elif args.command == "drops":
            device.write(WRITE_ENDPOINT, command(FUNC_DEVICE_READ, PATCH_DROPS))
            reply = bytes(device.read(READ_ENDPOINT, PACKET, 1000))
            if len(reply) != 12 or reply[:4] != bytes([0x55, 12, 0x03, PATCH_DROPS]):
                sys.exit("try.py: this patch does not tell")
            bad, dropped, last, reread = (reply[i] | reply[i + 1] << 8 for i in (4, 6, 8, 10))
            print(f"end address: {bad} read out of range, the last {last:#06x}; {dropped} captures dropped for it")
            print(f"samples: {reread} captures were not answered at first and read again")
        elif args.command == "rate":
            timed(capture_stream, device, args.bytes)
            started = time.monotonic()
            for _ in range(50):
                timed(capture_stream, device, args.bytes)
            print(f"{50 / (time.monotonic() - started):.1f} captures of {args.bytes} bytes in a second")
        elif args.command == "memory":
            device.write(WRITE_ENDPOINT, command(FUNC_SCOPE_READ, SCOPE_MEMORY))
            # The device does not answer before the capture is done; the
            # empty packet at the end is what ends this read.
            started = time.monotonic()
            data = bytes(device.read(READ_ENDPOINT, MEMORY_MOST + PACKET, 30000))
            print(f"{len(data)} bytes in {(time.monotonic() - started) * 1000:.1f} ms")
            with open(args.file, "wb") as file:
                file.write(data)
    finally:
        usb.util.release_interface(device, 0)


if __name__ == "__main__":
    main()
