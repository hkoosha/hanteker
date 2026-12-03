# Hanteker GUI

GUI for Hantek 2xx2 handheld oscilloscopes (2C42, 2C72, 2D42, 2D72), for
Linux, Mac and Windows. Built with [egui](https://github.com/emilk/egui).

    cargo run --release -p hanteker_gui

On connect the controls take over the settings of the device. What is
changed on the device itself afterwards they take over when the window gets
the focus or the pointer. The device does not tell, it has to be asked, and
it ignores the first key pressed on it after every question: asking all the
time would make its keys useless.

`Run` captures with the scope, or reads the multimeter if the device is
switched to that: its reading is shown with minimum, maximum and average.
While it runs the device is locked, its keys and its screen are off. It then
has nothing to do but to answer, and sends captures about a hundred times as
fast. `Stop` unlocks it. If the program gets killed while running, connect
and disconnect once more to unlock the device.

At the slow time bases a capture takes long: the device fills all of its
memory first, two and a half screens of it, and gives nothing before it is
done. That is 15 seconds at 500 ms per division and half a minute at one
second. The screen tells how far the capture is.

`Auto` lets the device find settings that show the signal, as its own Auto
key does. It takes the device about a quarter of a minute, in which it
answers nothing.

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

Below the screen are measurements taken from the captured samples: voltages,
and frequency, period and duty cycle if the screen holds a whole period.

`Time cursors` and `Voltage cursors` put two cursors each on the screen, to
drag where needed. Times are read from the trigger point, voltages in the
scale of each channel.

`CSV` saves the samples on the screen: the time from the trigger point in
seconds, then the volts of each channel. `PNG` saves a picture of the
screen as it is when the button is pressed.

The `Generator` tab is for the models that have one, the 2D42 and 2D72. Its
controls take over what the generator is set to, changes go to the device as
they are made, within what the device lets choose with its own keys. The
picture shows what the settings make, drawn the way the device computes it:
it is not a measurement. Whether the output is on the device does not tell,
so that is only known once it is turned on or off here.
