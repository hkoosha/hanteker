# A patch for the firmware

A patch for the application of September 2021, `HantekHTX2021090901.dfu`,
that lets the device send several times as many captures in a second, keeps
it from sending captures that are all 255 and makes the read of the whole
sample memory work. What it is built on was read
out of the firmware, and is written down here.

Tried on one device, a 2C72, with `try.py` and a square wave on channel 1.
Captures in a second, read one after the other in remote control, with the
relay pulsed for the channel that is on only:

| Pulse and waiting | 1200 bytes | 6000 bytes |
| --- | --- | --- |
| 50 and 50 ms, the stock timing, both channels | 4.7 | 4.1 |
| 10 and 10 ms | 26 | 15 |
| 5 and 5 ms | 36 | 18 |

With the screen on it is 3.9, 12 and 14 of 1200 bytes. The stock firmware
read the stock way does about as many as the first line.

- The patched application starts, and answers that the patch is there.
- A capture of 6000 bytes comes in 35 ms in one go, in remote control, where
  the stock way of reading it took 4177 ms with the screen on.
- The memory read sent 3072 bytes, one channel on, in 55 ms, and the empty
  packet ended the read. The input was a flat line then, so that all packets
  are there is seen, and that they are in their order is not.
- With every timing in the table the signal is where it is with the stock
  one, and nothing clicks.
- Of 8000 captures of a square wave, one channel on, none was other than
  the rest, where one in two hundred was all 255 and as many were of a
  wrong place in the memory before: 40 times the device read the end
  address again and 38 times the samples.

Not tried: a memory of 6144 samples, a host that stops
reading, other scales and time bases than 50 mV and 200 us, the D models.

[FIRMWARE.md](../FIRMWARE.md) tells how to take the backup, how to write an
application and how to go back: do the first before anything else.

| File | What it is |
| --- | --- |
| `patch.c` | The patch: the reads of a capture and of the memory, the checks of the captures, the timing of the restart, the device reads it adds. |
| `hooks.S` | Where the stock code comes into the patch and goes back. |
| `patch.ld` | Where the patch is in the flash. |
| `patch.py` | Compiles the patch, puts it into the stock image, writes the `.dfu`. |
| `dfu.py` | Takes `.dfu` files apart and puts them together, CRC and all. |
| `flash.py` | Writes a `.dfu` file to the device with dfu-util, and checks it. |
| `try.py` | Tries the patch on a device. |

Hantek's firmware is not in the repository, and neither is anything made of
it: `patch.py` wants the stock file and writes to `build/`.

## What is in the device

An STM32F103 or a copy of one, of the kind with 512 KB of flash in pages of
2 KB and 64 KB of RAM, at 72 MHz. The application is built with IAR's
compiler on ST's standard peripheral and USB full speed libraries.

### The flash

| Address | What |
| --- | --- |
| `0x08000000` to `0x08005000` | The bootloader. |
| `0x08005000` to `0x080416f6` | The application. Vectors first, code, then the packed start values of its variables at the very end. |
| `0x080416f6` to `0x0804b000` | Blank. Nothing reads or writes it. |
| `0x0804b000` to `0x0805e000` | What the application saves: settings, reference waveforms and the like. Blank up to `0x08059000` on the two devices looked at. |
| `0x0806f000` | Data of the unit. |

That the blank part is nobody's was checked three ways:

- It is `0xff` from `0x080416f6` to `0x08059000` in the dumps of two devices,
  a 2C72 and a 2D72.
- The application has one place that erases and writes flash. The registers
  of the flash controller, `0x40022010` and its neighbours, are named once in
  it, in ST's `FLASH_ErasePage` (`0x080288bc`) and `FLASH_ProgramHalfWord`
  (`0x08028902`). Both are called from one function only, `0x0801f736`, which
  takes the first and the last address to write, a length of up to 64 KB and
  the data. It erases and writes upwards from the first address. Its twelve
  callers all take the addresses from constants, pairs like `0x0804b000` and
  `0x0804b7ff`.
- No constant in the application, at any even offset, is an address from
  `0x080416f6` to `0x0804b000`. The lowest above is `0x0804b000`.

The bootloader writes where the program on the computer tells it to. It does
not count here.

The patch takes the first blank page, `0x08041800` to `0x08042000`, and uses
1727 bytes of it.

### The RAM

| Address | What |
| --- | --- |
| `0x20000000` to `0x20002041` | Variables with start values. |
| `0x20002044` to `0x2000cd30` | Variables that start as zero, the sample buffers among them. |
| up to `0x2000ed30` | The stack, from the top down. |
| `0x2000ed30` to `0x2000f130` | The heap. |
| `0x2000f130` to `0x20010000` | Nothing: no instruction of the application loads an address from here. The patch keeps its settings and its counters at `0x2000ff00`. |

The start values are packed. The table at `0x0803f900` names what is to be
done at start: zero `0xacec` bytes from `0x20002044`, and unpack `0x0cd2`
bytes from `0x08040a24` to `0x20000000` with the function at `0x0800c65e`.
The packing is this, repeated to the end of the input:

- A byte `t`. Its two low bits are a count; if they are 0, the count is the
  next byte plus 3. One less than the count is the number of bytes that
  follow and are copied as they are.
- The high four bits of `t` are a length; if they are 15, the length is the
  next byte plus 15. If the length is not 0, a distance follows: one byte,
  and the bits 2 and 3 of `t` above it, or if those two are both set, a
  second byte above it. Length plus 2 bytes are copied from that distance
  back in the output.

Constants of the firmware that are tables in RAM, the USB callbacks and the
depths of the memory below, were read from the unpacked values.

The version is one of them: the string `2021090901` at `0x20001ce0`, with
zeros behind it. The code at `0x08015bf2` draws it on the screen, and device
read `0x0a` sends 20 bytes from there, by `0x08033d8e`. Nothing else takes
its address: the firmware compares it with nothing.

### The bootloader

ST's DFU example. When started it looks at a key, by `0x08001aa8`: F1, see
FIRMWARE.md. Without the key it looks at the first word of the application,
the start of its stack, and jumps to the application if that word masked with
`0x2ffe0000` is `0x20000000`. That is all it checks. **There is no checksum of
the application**: a changed application starts like any other.

A checksum there is in the `.dfu` file, and only there: the last four bytes
are a CRC-32 of everything before them, not inverted at the end. The lengths
in the file's prefix and in its target header go with the length of the
image. `dfu.py` makes all three, and `dfu.py info` checks a file:

    ./dfu.py unpack HantekHTX2021090901.dfu app.bin
    ./dfu.py pack --like HantekHTX2021090901.dfu app.bin new.dfu

dfu-util takes the plain image and does not need the file.

### USB

One interface, of the vendor's own class, with two bulk endpoints of 64
bytes: 2 out for commands and `0x81` in for replies. Full speed, which the
chip can do no more than: at most 19 packets of 64 bytes in a millisecond,
1.2 MB/s, and no patch gets it above that.

| Address | What |
| --- | --- |
| `0x0803e4d8` | The USB interrupt, low priority. `0x0803da44` is the library's `CTR_LP`. |
| `0x20001e78`, `0x20001e94` | The library's tables of callbacks for packets sent and received. |
| `0x08034308` | Endpoint 2 has a packet: copies it to the command buffer, sets `0x2000cd03` to `0xff`. |
| `0x08034300` | Endpoint 1 has sent its packet: sets `0x2000cd04` to `0xff`. Nothing in the stock firmware reads that. |
| `0x2000c8b4` | The command buffer. |
| `0x2000c8f4`, `0x2000cc8e` | The reply buffer and the length of the reply. |
| `0x080342e0` | Sends: copies the reply to the endpoint's memory and marks the endpoint as having data. Waits for nothing. |
| `0x08034184` | Looks for a command and runs it. Called from the main loop, `0x080364ec`, not from an interrupt. |

The handlers of the commands, by function:

| Function | Handler |
| --- | --- |
| `0x0000`, `0x0100` scope | `0x08031a9e`, `0x08032140` |
| `0x0001`, `0x0101` multimeter | `0x0803170c`, `0x0803190a` |
| `0x0002`, `0x0102` generator | `0x080326b8`, `0x08032d14` |
| `0x0003`, `0x0103` device | `0x08032ec4`, `0x08033c60` |

The endpoint is told to take the next command only when the handler is back.
So a handler can take its time, and that is what the patch does.

A device read command the firmware does not know gets its last reply sent
once more. An unknown scope read command gets no reply at all.

### The capture, scope read 0x16

The two 16-bit values of the command are added up to the number of bytes
wanted. The firmware keeps the position it is at in `0x2000cc94`. At
position 0 it has the samples fetched to the buffer at `0x20005044`
(`0x0801115e`), or answers with twelve bytes, `00 00 ff ff` three times, if
there is no capture. Then it sends one packet of up to 64 bytes from the
position and moves the position on. After the last packet it starts the scope
again (`0x08013210` with 1).

The buffer holds `0x1800` bytes, 6144: the next variable is that far behind
it. The firmware fetches as many as are asked for and does not look.

Nor does it look whether the position is below what is asked for. It takes
what is asked for less the position for the number of bytes that are left,
sends that many if they are less than 64, and uses the low byte of it for
how many to copy to the reply buffer, `0x080324f0` on. A read that is left
in the middle leaves a position, a multiple of 64. A request for fewer bytes
than that, or for none, which looks like the way to put the position back,
makes the number negative: 192 bytes are copied if the position is 64 above
a multiple of 256, 128 if it is 128 above. The reply buffer is 64 bytes, and
behind it, from `0x2000c934` on, are the settings of the generator (48
bytes), of the cursors (`0x2000c964`, 42) and of the trigger (`0x2000c990`,
36): value, largest and smallest of each item of the menus, in 16 bits each.
They are samples then. A program that sets a value puts that one right; the
limits stay, and the keys of the device step a value by them, to anything.

The firmware saves these settings to `0x08059000` and reads them when it is
turned on, so it stays that way, and a backup of the flash has it too.
`Recall Default` in the menu of the device, and device setting `0x0a`, set
them anew, `0x080146a4`. This happened to the device the patch was tried
on, with the stock firmware, by a request for no bytes.

So the host has to ask for every packet, and each asking waits for the main
loop of the firmware to come by. That is what makes the read slow.

### The memory, scope read 0x17

The firmware waits until the capture is done (`0x08011270`: it does not
answer before, however long that takes), has all of the memory fetched to
`0x20002044`, the second channel `0x1800` bytes after the first, and sends the
channels that are on, one after the other. A channel is 3072 or 6144 samples:
the table at `0x20001b70`, by the index at `0x2000ca58`, which the reply with
all of the scope settings does not hold.

It does not arrive because the loop at `0x08032616` fills the reply buffer
with the next 64 bytes and calls send right away, up to 192 times in a row.
Send overwrites what the endpoint has not sent yet. What the host gets is
whatever happened to be there when it asked.

### The restart after a capture

After the last packet of a capture the firmware starts the scope again, with
the same function as its Run key, `0x08013210`. That function sets the
hardware anew, which is a dozen writes over SPI to registers of the FPGA,
`a8`, the register and a value each, with pin 4 of port A low meanwhile.

Two of them are the control bytes of the input stages, register 0 for
channel 1 and 1 for channel 2:

| Bits | What |
| --- | --- |
| 0, 3 | The coils of the relay of the attenuator: bit 0 for the scales up to 200 mV, bit 3 for those from 500 mV. |
| 1 | Set while the channel is off. |
| 2 | The bandwidth limit. |
| 4 | DC coupling. |
| 5 to 7 | The gain, by the scale. All three for GND. |

Such a byte is always set the same way, by `0x0801e20e` and `0x0801e274`: it
is written with its coil bit, 50 ms pass, it is written without, 50 ms pass.
The restart does that for both channels, with the bytes they had: 200 ms,
far more than all else between two captures, and the reason the device has
four or five captures in a second at best, however they are read.

The pulse can not be left out. Without it the relay clicks and the channel
is as if AC coupled: a square wave ends up around the zero line, in three
restarts and not sooner if more time is left between them. With the pulse
nothing clicks, at 50 ms and at 1 ms. While the scope runs on its own, no
restart and no pulse happens, and the coupling stays. What it is in the
reading of a capture that the pulse has to make up for was not found: no
other write of the restart goes to these registers.

How long the pulse and the waiting have to be was tried: 1 and 1 ms did, at
46 captures in a second. A pulse with no waiting after it did not: wrong
levels, wrong amplitude and a device that hardly had a capture.

### The screen, and remote control

The screen is 320 by 240. The main loop, `0x080364ec`, draws it anew on
every pass. With the scope on it that is all of the area of the traces,
column by column, `0x0800ad80`, running or stopped; the multimeter draws
only its reading over, `0x080270d8`.

A message, like `This model has no AWG` when a device without a generator
is switched to it, is three calls, and time to read it:

| Function | What |
| --- | --- |
| `0x08005d64` | A frame: left, top, right, bottom, colour. |
| `0x08005ddc` | A filled rectangle: the same, with how round its corners are before the colour. |
| `0x08005914` | A text in the middle of a rectangle, in the font of 8 by 11: the text, the rectangle, colour, background, 0. |

Colours are of 5, 6 and 5 bits; the grey of the messages is `0x528a`. The
frame goes from 29, 62 to 291, 87 with the scope on the screen, the text
one pixel inside. Nothing takes it away there: the next pass of the loop
draws over it. For the key of the generator the stock code puts it to 29,
32 on the multimeter, above the reading, and blacks it out afterwards.

Remote control, device setting 5, sets the byte at `0x2000cd12`. While it
is 1 the main loop goes round at its top, `0x080368a6` to `0x080368f4`:
the keys are queued, commands from USB are run, and what draws the screen
is never reached. What was on the screen stays, and so does anything drawn
then.

The command is run in the middle of a pass of the loop, and the rest of
that pass draws the screen once more before the loop gets to its top. What
the handler of the command draws is gone at once: it was tried, and the
banner blinked. Drawn from the loop at the top it stays.

### The FPGA does not always answer

The processor asks the FPGA over SPI: `a0` and a register to read one,
`a4 01` and an address for the samples of a capture, `a8`, a register and a
value to write one. Once in two hundred times the FPGA takes no notice: all
that is read is `0xff`. It is so for every kind of read, for one byte as
for a thousand, and no waiting before or after the FPGA is selected changes
it, up to a millisecond of it. Asked once more, the FPGA answers, and the
same samples can be read as often as wanted.

The code that fetches a capture for USB, `0x0801115e`, asks three times,
and what comes of it depends on which time it is not heard:

- Register 0, the status. Bit 1 says that there is a capture. The stock
  code takes `0xff` for none, and the program asks again.
- Register 3, two bytes: the address at which the capture ends in the
  memory, 0 to 3072. The code that draws the screen looks whether it is in
  that range, and prints `bad end address` and draws nothing if not. The
  code for USB does not look, and takes the samples from where `0xffff`
  leads it: a part of the memory that holds something old, the same
  picture every time, one capture in two hundred.
- The samples. Every one is what `0xff` comes to on the screen then, 255
  mostly: the capture that is all 255, one in two hundred.

Whether a write that is not heard is what makes the rarer useless captures
is not known: those that count up from sample to sample, over all values
and round again. They come for a while, one in three hundred, and then not
at all for thousands of captures.

## What the patch does

It changes 47 bytes of the stock code, in ten places, adds its own code
behind the application, and gives the firmware a version of its own.

| Address | Stock | Now |
| --- | --- | --- |
| `0x080324ca` | The start of scope read 0x16. | Goes to the patch first, which hands back to the stock code if the request is a stock one, with the position at the start if it was not below what is asked for. |
| `0x080325be` | The start of scope read 0x17: the fetch and the loop. | Calls the patch and returns. |
| `0x08033c96` | The end of the choice among the device read commands. | Goes to the patch, which knows three more: 0x50, 0x51 and 0x52. |
| `0x0800ed80`, `0x0800ed98` | Where the code that runs at a restart, `0x0800ec52`, sets the control bytes of the two input stages. | Calls the patch, which sets a byte that has not changed with the timing that was asked for. |
| `0x0801116c` | Where the code that fetches a capture reads the status of the FPGA. | Calls the patch, which reads the status and, if there is a capture, its end address, up to three times until it is in its range. If it never is, the scope is started again and the status made to say that there is no capture. |
| `0x0801118e` | Where the same code reads the end address, and takes whatever comes. | Nothing: the address the patch has looked at stays the one that is used. |
| `0x08011240` | Where the same code reads the samples. | Calls the patch, which reads them again if they are flat: the same all over, or the same two in turn with both channels on. If they come out as before they are a flat line; if not, what is not flat is what the FPGA answered. Two flat reads that differ are settled by a third. |
| `0x08033274` | The device setting 5, remote control: sets two variables. | Calls the patch, which sets them and notes that the banner is due, and goes to the end of the handler. |
| `0x080368b8` | Where the main loop, going round for remote control, looks for a command from USB. | Calls the patch, which draws `Remote control` on the screen if it is due, and then looks for the command. |

The version is `2026120301` in place of `2021090901`, so that the device
shows which firmware it has. `patch.py` puts it into the packed start values:
the pieces of the packing that give the version go in again as bytes copied
as they are, 10 bytes more than before, and the length at `0x0803f918`,
twice that of what is packed, is raised by as much. The application then
ends at `0x08041700`.

What a program sees:

- **Device read `0x0a`**, the version, is answered with `2026120301`.
- **Device read `0x50`** is answered with `55 06 03 50 02 1f`: the version of
  the patch, 2, and what it can do, bit 0 the capture in one go, bit 1 the
  memory read, bit 2 the timing of the restart, bit 3 that what the FPGA
  did not answer is read again and bit 4 that the screen tells of remote
  control. A stock firmware sends its
  last reply again, which is never this one. Ask this before using the others.
- **Device read `0x51`** is answered with `55 07 03 51`, the length of the
  relay pulse of a restart in ms, the waiting after it in ms, and flags. With
  `5a` in the fourth value byte of the command the first three are taken
  over: pulse, waiting, flags. Bit 0 of the flags leaves the pulse out for a
  channel that is off. A pulse or a waiting of 0 puts the stock timing back,
  50 and 50 for both channels, which is also what is in force after the
  device was turned on. The timing is for the restart only: a byte that
  changes, with a scale or with a channel turned on, is set the stock way.
- **Device read `0x52`** is answered with `55 0c 03 52` and four counts of 16
  bits, since the device was turned on: end addresses read that were out of
  range, captures dropped because theirs stayed so, the last such address,
  and captures whose samples were not answered at first.
- **Remote control**, device setting 5, is as it was, and the screen of the
  device says `Remote control` for as long as it is on, where it only stood
  still before. Not with the generator on the screen: there nothing is
  drawn.
- **Captures**, however they are read, are fetched with the end address and
  the samples read again where the FPGA did not answer. A capture that is a
  flat line takes one read more for it.
- **Scope read `0x16` with 1 in the last byte of the command**, which is 0
  otherwise: the whole capture is sent for the one request, in packets of 64
  bytes one after the other, the last one shorter if the count asks for it.
  The twelve bytes come if there is no capture. Asking for 0 bytes gets an
  empty packet. Each such request starts at the beginning of the capture and
  puts the stock position there too, so it also ends a stock read that was
  left in the middle. No more than the 6144 bytes the buffer holds are
  sent. With 0 in the last byte everything is as it was, but for a request
  for no more bytes than the position is at: that one starts at the
  beginning of a capture, where the stock code wrote over its settings.
  From version 2 on.
- **Scope read `0x17`** sends the same bytes the stock code means to send,
  each packet after the host has taken the one before, and an empty packet
  at the end. The data is always whole packets, so the empty one is what
  tells the host that it has all of it: read with room for 12288 bytes and
  64 more.

If the host does not take a packet for about half a second, the patch gives
up on the rest and tells the endpoint to hold back what it has. The main loop
of the firmware stands still for that half second. With the stock memory
read it never waited; with the stock capture read there was nothing to wait
for.

The patch keeps the timing in RAM that the firmware does not use, with a
mark and a check, since nothing clears that RAM when the device starts.

## Building

Needs `arm-none-eabi-gcc` and Python 3.

    ./patch.py ../HantekHTX2021090901.dfu

It checks that the file is good and the image the one the patch is made for,
compiles, checks that the stock instructions are where it is about to write,
and writes `build/hanteker.bin` and `build/hanteker.dfu`. It tells what it
changed. With the same compiler the image comes out the same every time.

To look at the result:

    arm-none-eabi-objdump -d build/patch.elf
    arm-none-eabi-objdump -D -b binary -marm -Mforce-thumb \
        --adjust-vma=0x08005000 --start-address=0x080324c0 \
        --stop-address=0x080325d0 build/hanteker.bin

The second is also how the stock firmware was read, from the image that
`dfu.py unpack` gives.

## Writing it to the device

As FIRMWARE.md says for any application, with the device in DFU mode:

    ./flash.py --backup backup.bin build/hanteker.dfu

which checks the file, takes the backup, writes, reads back what it wrote
and starts the application. Or by hand, after the backup:

    dfu-util -d 0483:df11 -a 0 -s 0x08005000 -D build/hanteker.bin

Either writes the pages from `0x08005000` to `0x08042000` and no others. The
stock application goes back the same way, from the stock file or from the
backup. Should the patched one not start, F1 still gets the bootloader: it
looks at the key first.

On Windows `build/hanteker.dfu` goes in with ST's DfuSe Demo instead, as an
update of Hantek does: see FIRMWARE.md.

## Trying it

With pyusb, and no other program on the device:

    ./try.py info
    ./try.py capture 1200
    ./try.py memory memory.bin

    ./try.py restart 5 5
    ./try.py rate

`capture` reads one capture in one go and one the stock way and tells how
long each took. `memory` writes what the memory read sent to a file: 3072 or
6144 bytes for each channel that is on. `restart` sets the timing of the
restart, `restart 0 0` the stock one again, and `rate` tells how many
captures come in a second. `drops` tells how often the FPGA did not answer
since the device was turned on.

## What is not known

- Why the reading of a capture needs the relay pulsed, and so whether the
  pulse could go altogether. And how short it may be on other devices, at
  other scales and with a relay that has aged: the timings tried are those
  of one device on one day.
- Why the FPGA does not answer, and where the captures that count up come
  from.
- What makes the index of the memory depth 0 or 1.
- What the calls around the capture, `0x080131e6` with 2 and `0x08013210`
  with 0, do exactly. The patch makes them where the stock code does.
- A stock request for more than the capture buffer holds is not kept from
  the stock code, which then writes behind the buffer.
- `hanteker_lib` asks for the patch, reads captures in one go and sets the
  timing of the restart. It does not read the sample memory.
