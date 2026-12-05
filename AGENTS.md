# Hanteker: notes for agents

Tools for the Hantek 2xx2 handheld oscilloscopes (2C42, 2C72, 2D42, 2D72):
a library that talks to the device over USB, a CLI and a GUI on top of it.
The C models are the D models without the generator; all of them answer as
USB device `0483:2d42` and speak the same protocol.

## Layout

A cargo workspace of three crates, edition 2024, all of the same version.

| Crate | What it is |
| --- | --- |
| `hanteker_lib` | The protocol and the device. No UI, no threads. |
| `hanteker_cli` | One command, one action: set, print, capture. clap 4. |
| `hanteker_gui` | The scope on the desktop. egui and eframe. |

### hanteker_lib

- `device/usb.rs`: `UsbDevice`, finding, claiming and releasing the device
  with rusb, bulk reads and writes. The only place rusb is used: the crate
  shows only its own `UsbError` and `DeviceInfo`, so that the USB library
  can be changed without changing the API.
- `device/cmd.rs`: `HantekCommandBuilder`, which puts a command together.
- `device/cfg.rs`: the enums of what can be set (`Scale`, `TimeScale`,
  `Coupling`, `TriggerMode`, `DmmMode`, ...). The library keeps no copy of
  what the device is set to: it reads it back. With the `cli` feature the
  enums are clap value enums.
- `models/hantek2xx2_codes.rs`: the numbers of the protocol, with what is
  known about each. Read its comments before sending anything new.
- `models/hantek2xx2.rs`: `Hantek2xx2`, `open` (which claims the device)
  and `close`, then one method for each thing the device can be told or
  asked: settings, `capture`/`try_capture`,
  `read_scope_settings`, `read_dmm`, `read_awg_settings`,
  `set_remote_control`, `auto_set`.

### hanteker_gui

- `main.rs`: starts eframe with the remembered window size and the icon.
  `assets/`: the icon, as SVG and made from it as PNG and ICO, and the
  desktop entry for Linux. `build.rs` puts the icon into the Windows binary.
- `device.rs`: the worker thread. It alone owns the USB device; the UI sends
  it `Command`s and gets `Event`s over channels, and never blocks on USB.
  Locks the device while it captures, drops captures that are of other
  channels than asked for, unlocks it on `Quit`.
- `settings.rs`: `Settings` and `AwgSettings`, what the controls show. `diff`
  against what was applied gives the `Action`s for the worker; what is read
  from the device is taken over here.
- `app.rs`: `HantekerApp`, the window: controls, keys, status bar, the views.
- `screen.rs`: drawing of the scope screen, traces, markers, cursors, and of
  the XY and spectrum graphs. sin(x)/x interpolation.
- `retain.rs`: the traces of past captures, kept as a picture of how often
  each place of the screen was passed.
- `measure.rs`: measurements from the samples. `analysis.rs`: math trace and
  spectrum. `export.rs`: CSV and PNG. `state.rs`: what is remembered between
  runs, in `hanteker/gui.conf` of the user's configuration folder.

`hanteker_gui/README.md` tells what the GUI does as its user sees it. Keep it
true when the behaviour changes.

### firmware

Not a crate: a patch for the device's own firmware, in C, and the Python
scripts that build it into Hantek's image. `firmware/README.md` has what is
known of the inside of the firmware, addresses and all, and what the patch
adds to the protocol. `FIRMWARE.md` tells how firmware is backed up and
written. Hantek's firmware and what is made of it stay out of the repository.

## The protocol

A command is 10 bytes: `[0, 0x0A, function low, function high, command,
four bytes of value, 0]`, written to endpoint 2. Replies are read from
endpoint 0x81 and begin with `0x55`. Function `0x0000` sets scope settings
and `0x0100` reads them; `0x0001`/`0x0101` are the multimeter,
`0x0002`/`0x0102` the generator, `0x0003`/`0x0103` the device itself.

What the device does that is not obvious:

- It never tells by itself what was changed with its keys: it has to be
  asked, and it ignores the first key pressed after each question.
- In remote control (`set_remote_control(true)`) its keys and screen are
  off and it sends captures far faster. It stays so until told otherwise,
  also when the program is gone: whatever locks it has to unlock it.
- A capture comes whole or not at all, and takes a quarter of a second plus
  3072 sample periods: seconds to minutes at the slow time bases. Most of
  the quarter of a second is the device pulsing the relays of its inputs
  when it starts again. A patched firmware can be told to do that faster,
  `set_restart_timing`, and keeps it so until told otherwise or turned off.
- A patched firmware says that it is one, `read_firmware_patch`, and sends
  a capture whole for one request. The stock one is not to be sent what
  only the patch knows, apart from that question.
- Reading a capture starts the scope again, in trigger mode Single too.
- It keeps its position in a capture that is not read to the end. Asked
  then for fewer bytes than that, or for none, the stock firmware writes
  samples over its settings and saves them: the menus of the trigger and
  the cursors go wrong until `Recall Default`. Only `reset_capture_state`
  gets it out of a half read capture. No more than 6144 bytes either.
- One capture in a hundred or two of a single channel has the samples in
  every second byte only, 0 between them. It is so in the memory of the
  device, read again it is the same. The GUI drops these.
- A capture does not say which channels it is of. After a channel is turned
  on or off, some of the next ones are still in the old layout.
- While the scope is stopped, turning a channel on or off only takes effect
  with the next run; the settings read back are those of the capture held.
- Levels and positions are in units of the screen, 25 to a division, not in
  volts: the trigger level moves along with its channel.
- It tells whether it has a generator: `read_has_generator`. The C models
  put a square out instead, and take the frequency and the square duty of
  the generator for it, in any function. They refuse to switch to the
  generator.
- All the models are `HT2xxLxx` over USB. Which one it is the device makes
  up itself from the generator and the end of its serial number, `-70` or
  `-40`: `read_model`. A device may have no serial number.
- Setting command `0x17` is the self-calibration. Never send it.

## Building and checking

    cargo build --workspace
    cargo test --workspace
    cargo clippy --workspace --all-targets
    cargo fmt --all
    cargo build --release --workspace

All of them are to pass, without warnings, before a change is done. The
library and the CLI deny warnings in release builds, so build those too.

The tests need no device. What talks to the device can only be checked with
one: say so when a change was not tried on hardware.

## Working with the device

- Tested with a Hantek 2C72, on Linux, macOS and Windows.
- Only one program can have the device. See that no `hanteker_gui` or
  `hanteker_cli` of the user is running before using it.
- Leave it as it was found: unlocked, its settings as they were. Read the
  settings first and put them back after trying something.
- Do not send commands whose meaning is not known to see what they do. The
  ones in `hantek2xx2_codes.rs` are known; anything else is to be understood
  first, from the firmware or from captures of the vendor's program.
- The GUI can be looked at without a device and without a display, under
  `xvfb-run`.

## Conventions

- Comments tell why, and what the device does: what the code does is in the
  code. Facts about the device go next to the code that relies on them.
- Protocol knowledge belongs in the library, not in the CLI or the GUI.
- Nothing in the GUI may block on USB: it goes through the worker.
- Commit subjects name the part first where there is one: `GUI: ...`,
  `CLI: ...`. One change, one commit, each building and passing its tests.
- New dependencies need a reason. Versions in the three `Cargo.toml` stay
  the same.
