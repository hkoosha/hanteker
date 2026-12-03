### Hanteker
Tools for the Hantek 2xx2 handheld oscilloscopes (2C42, 2C72, 2D42, 2D72),
for Linux, Mac and Windows: scope, multimeter and generator, over USB.

- `hanteker_gui`: the scope on the desktop. See its
  [README](hanteker_gui/README.md) for what it does.
- `hanteker_cli`: a command line tool to set, read and capture.
- `hanteker_lib`: the library both are made with.

### Building

    cargo run --release -p hanteker_gui
    cargo run --release -p hanteker_cli -- --help

It needs Rust 1.88 or newer.

On Linux the device is for root only unless a udev rule says otherwise, for
one in `/etc/udev/rules.d/50-hantek.rules`:

    SUBSYSTEM=="usb", ATTR{idVendor}=="0483", ATTR{idProduct}=="2d42", TAG+="uaccess"

### Tested
With a Hantek 2C72, on Linux and Mac. The other models answer as the same
USB device and should work as well; the generator, which the 2C72 does not
have, is the least tried part. It has not been tried on Windows.

### Disclaimer
I take no responsibility if this app breaks your oscilloscope! use at your own risk.

### Original Work
This is port of the C application to Rust, available at: https://github.com/lucaoli/Hantek.
The older GUI, made with druid, is at https://github.com/hkoosha/hanteker_gui.

For those who work on the code, and their agents: [AGENTS.md](AGENTS.md).
