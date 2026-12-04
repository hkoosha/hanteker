### Hanteker CLI
A command line tool for the Hantek 2xx2 handheld oscilloscopes (2C42, 2C72,
2D42, 2D72), for Linux, Mac and Windows. Each call sets what it is told and
ends.

    hanteker_cli print
    hanteker_cli device --mode scope
    hanteker_cli channel -c 1 --enable --scale v1 --coupling dc
    hanteker_cli scope --time-scale ms1 --trigger-source 1 --trigger-mode auto
    hanteker_cli capture -c 1 -n 1 > capture.bin
    hanteker_cli awg --type sin --frequency 1000 --amplitude 1 --start

`channel --offset` is in volts, from the middle of the screen up to the
zero of the channel; `scope --time-offset` in seconds, from the middle of the
screen right to the trigger point. Both are worked out at the scale the
device has after the call's other settings, and refused if they are not on
the screen.

`capture` writes the samples to its output as they come from the device, a
byte each. `awg` is for the models with a generator, the 2D42 and 2D72.
`shell` writes a completion script for a shell. `--help` tells the rest, for
each of the commands too.

There is a GUI as well: `hanteker_gui`, in the
[same repository](https://github.com/hkoosha/hanteker).

Tested with a Hantek 2C72, on Linux, macOS and Windows.

### Disclaimer
I take no responsibility if this app breaks your oscilloscope! use at your own risk.
