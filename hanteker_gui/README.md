# Hanteker GUI

GUI for Hantek 2xx2 handheld oscilloscopes (2C42, 2C72, 2D42, 2D72), for
Linux, Mac and Windows. Built with [egui](https://github.com/emilk/egui).

    cargo run --release -p hanteker_gui

![The scope: a PDM stream with the traces of past captures retained, measurements and cursors](screenshots/time.png)

On connect the controls take over the settings of the device. What is
changed on the device itself afterwards they take over when the window gets
the focus or the pointer. The device does not tell, it has to be asked, and
it ignores the first key pressed on it after every question: asking all the
time would make its keys useless.

`Run` captures with the scope, or reads the multimeter if the device is
switched to that: its reading is shown with minimum, maximum and average.
While it runs the device is locked, its keys and its screen are off. It then
has nothing to do but to answer, and sends captures about a hundred times as
fast. `Stop` unlocks it, and leaves the scope running or stopped as it was
before; so does an error that stops it. `Single` takes one capture and
leaves the scope stopped with it, and so does `Run` if the trigger mode is
`Single`. While a single capture is waited for, `Stop` ends that.

The device has four or five captures in a second, whatever is done here: so
long it takes to start again after each. With the firmware patch of
[`firmware`](../firmware/README.md) it can be told to be quicker about it,
and there is a `Capture rate` among the horizontal controls then: `Stock`
as without the patch, `Fast` for about 25 captures in a second and `Fastest`
for about 35. The shorter timings were tried on one device, a 2C72. If the
traces are not where they are with `Stock`, or the device clicks while it
captures, go back to `Stock`. The device is told so only while `Run` is on.

![The multimeter: a reading with minimum, maximum and average](screenshots/multimeter.png)

The device is unlocked when the program ends, also if it is ended with a
signal, by Ctrl-C or by its terminal being closed. If it gets killed in a way
it can do nothing about, the device stays locked: connecting once more
unlocks it.

There are keys for what is used most, as long as nothing is being typed in:

| Key | |
| --- | --- |
| `Space` | Run or Stop |
| `S` | Single |
| `A` | Auto |
| `←` `→` | Slower or faster time base |
| `1` `2` | Channel on or off |
| `Ctrl+S` | Save as CSV |
| `Ctrl+P` | Save as PNG |

The size of the window, the cursors, the capture rate, `Retain` with
`Graded` and the folder of the last file saved are remembered for the next start, in
`hanteker/gui.conf` where the settings of programs are kept: `~/.config` on
Linux.

At the slow time bases a capture takes long: the device fills all of its
memory first, two and a half screens of it, and gives nothing before it is
done. That is 15 seconds at 500 ms per division and half a minute at one
second. The screen tells how far the capture is.

`Auto` lets the device find settings that show the signal, as its own Auto
key does. It takes the device about a quarter of a minute, in which it
answers nothing. It is there while `Run` is not.

The markers on the edges of the screen can be dragged: channel positions on
the left, the trigger level on the right, the trigger point on top. A double
click centres them.

Below 500 ns per division the device samples no faster, every 4 ns: there
are fewer samples on the screen the faster the time base, down to fifteen at
5 ns. Each is marked with a dot once they are far enough apart. With `Smooth`
on the curve between them is the one sin(x)/x interpolation gives, which is
what the signal was if it had nothing at 125 MHz and above; with it off they
are joined by straight lines. The measurements are taken from the samples
either way.

`Retain` keeps the traces of the captures before on the screen, under the
one of the last: for a second, for five, or with `∞` until `Clear` is
pressed. They fade as they get old, and where they pass often they are
brighter than where they pass once. That shows an eye, how much an edge moves
from one capture to the next, and what happens once in many captures. They
are of one set of settings: a change of a scale, a position, the time base
or the trigger starts anew, as do `Smooth` and `Math`. While the scope is
stopped they stay as they are. It is for the `Time` view; the measurements
and what `CSV` saves are of the last capture alone.

With `Graded` the retained traces are in colours for how often they pass a
place of the screen, not in those of their channels: violet where one did,
over blue, green and yellow to red where most do. The last capture is one
of them and is not drawn apart. Brightness alone can not tell what is rare
from what is merely not the most frequent; the colours do, and the screen
shows how the signal is spread. In a stream of bits the widths of pulse
that are the usual ones stand out from the rare long ones, and an edge that
moves shows where it mostly is. The scale is logarithmic, each step of
colour as many times more, so that what happened once is still seen next
to what happens every time. The legend in the header of the screen tells
how many traces the red end stands for: 16 at least, so that a few captures
are not called often. Traces that fade count for less as they do.

![The PDM stream of the first picture with Graded: the edges of the short pulses warm, the rare low level in the middle violet](screenshots/graded.png)

The device does not filter before it samples, and for a slow time base it
takes every so-manieth sample and leaves the others out. What a signal has
above half of the sample rate is in the capture all the same, as something
slower: a stream of bits far faster than the samples is a band from its low
level to its high one, and its spectrum is flat and looks like a signal.

The header of the screen tells the sample rate. Wherever half of it is
below what the input lets through, 70 MHz, 40 MHz on a 2x42, or 20 MHz with
`Bandwidth Limit`, a signal can be aliased: with 70 MHz that is so from
1 µs per division on, with the limit from 5 µs. That alone is not worth a
warning. The header says `Aliasing likely` instead of the rate if the
samples of the capture have little to do with each other, which a signal at
or above half of the sample rate makes them. Pointing at either tells the
numbers.
A faster time base helps, or a low-pass filter before the probe.

Where it goes can be worked out. Sampled at a rate Fs, a frequency shows as
its distance to the nearest multiple of Fs: just above Fs/2 it comes back
down from the right edge of the spectrum, mirrored, and from Fs on it comes
up from the left again.

The PDM stream of the pictures is of 4 Mbit/s. It is no square wave: its
bits are of any pattern, and the fastest they can change, 1010, is 2 MHz.
That is where the noise of such a stream is shaped to, away from the signal
it carries, far below. Bits with edges repeat all of that around every
multiple of the 4 MHz of the clock, weaker each time.

At 2 µs per division, the picture of the spectrum further down, the device
samples at 50 MSa/s and half of that is above the 20 MHz of the bandwidth
limit, which is on: nothing can be aliased, and all is where it belongs. The noise
has its peak at 2 MHz and comes again around 6 MHz and beyond, and there
are lines of the clock at 4, 8, 12, 16, 20 and 24 MHz.

At 5 µs it samples at 20 MSa/s, and the spectrum ends at 10 MHz. The line
at 12 MHz is 8 MHz from 20 MHz, those at 16 and 24 MHz are 4 MHz from it:
they land on the lines at 8 and 4 MHz, which are there anyway, and the one
at 20 MHz lands on 0. The noise does the same: what is around 18 and
22 MHz lands around 2 MHz, what is around 14 MHz around 6 MHz. What is between 10 and 20 MHz lies mirrored over
what is below 10 MHz. Nothing of it stands out, and that is why no
warning is given.

![The spectrum at 5 µs per division: aliased, but without a warning](screenshots/spectrum-5us.png)

At 10 µs it samples at 10 MSa/s, and the spectrum ends at 5 MHz. The lines
at 8 and 12 MHz are both 2 MHz from 10 MHz and show at 2 MHz, in the
middle of the peak of the noise, where the stream has no line. Those at 16
and 24 MHz show on the one at 4 MHz. All of the
noise from 5 to 20 MHz is laid over the 5 MHz that are shown, mirrored,
straight and mirrored again: what is shown is the sum of four bands, and
which of it is of the first can not be told.

![The spectrum at 10 µs per division: Aliasing likely](screenshots/spectrum-10us.png)

Below the screen are measurements taken from the captured samples: voltages,
and frequency, period and duty cycle if the screen holds a whole period.
They change three times a second, to be read: each is the mean of the
captures shown since the last change. A change of the settings shows the
new values at once; after one of the time base, a scale or a probe there are
none until a capture comes that was taken with it, and the capture shown
can not be saved before. `Clipped` at the end of the row of a channel tells
that its signal goes beyond what the device captures at its scale and
position: its voltages are off then.

`Time cursors` and `Voltage cursors` put two cursors each on the screen, to
drag where needed. Times are read from the trigger point, voltages in the
scale of each channel.

`View` chooses what the screen shows of a capture. `Time` is volts over
time. `XY` is channel 2 over channel 1. `Spectrum` is the levels of the
frequencies in the capture of one trace, up to half the sample rate, in dB
of one volt RMS: it is made of all 1200 samples of the capture with a Hann
window, and the highest peak is marked and told below, the latter as the
measurements are: three times a second, as a mean. `Average` shows the
mean of the spectra of the last 4, 16 or 64 captures in place of that of
the last one: noise evens out, and so do the harmonics that are in one
capture and not in the next, as those a square wave gets when its edges
fall between two samples. The mean starts anew when it is of something
else. The markers and the cursors are those of `Time` alone.

![The spectrum of the PDM stream at 2 µs per division, the mean of 16 captures, its peak marked](screenshots/spectrum.png)

`Math` adds a trace computed from both channels, in volts: their sum, their
difference or their product. It is drawn around the centre of the screen, at
the larger of the two scales, or at the product of the scales if it is one.

`CSV` saves the samples on the screen: the time from the trigger point in
seconds, then the volts of each channel, then the math trace if it is on.
`PNG` saves a picture of the
screen as it is when the button is pressed.

The models without a generator, the 2C42 and 2C72, put a square out
instead, 1 kHz when they are switched on. For them the controls of the scope
have a `Test signal` section that sets its frequency and how much of the
period it is high, and the `Generator` tab is off.

The `Generator` tab is for the models that have one, the 2D42 and 2D72. Its
controls take over what the generator is set to, changes go to the device as
they are made, within what the device lets choose with its own keys. The
picture shows what the settings make, drawn the way the device computes it:
it is not a measurement. Whether the output is on the device does not tell,
so that is only known once it is turned on or off here.

![The Generator tab, without a device](screenshots/generator.png)

## Icon

The window has the icon of the program on Windows, on macOS and under X11.
A window on Wayland has none of its own: it gets the one of the desktop
entry of the program. To have that, and the program in the menu, with
`hanteker_gui` somewhere in the `PATH`:

    install -Dm644 hanteker_gui/assets/hanteker.desktop ~/.local/share/applications/hanteker.desktop
    install -Dm644 hanteker_gui/assets/icon.svg ~/.local/share/icons/hicolor/scalable/apps/hanteker.svg

`assets/icon.svg` is the drawing; `icon.png` and `icon.ico` are made from it.
