# Hanteker GUI

GUI for Hantek 2xx2 handheld oscilloscopes (2C42, 2C72, 2D42, 2D72), for
Linux, Mac and Windows. Built with [egui](https://github.com/emilk/egui).

    cargo run --release -p hanteker_gui

On connect the controls take over the settings of the device.

`Multimeter` in the toolbar switches the device to its multimeter and shows
the reading, with minimum, maximum and average.

The device sends captured data slowly, under 1000 samples per second, and
pauses its acquisition meanwhile. The `Window` setting chooses how much to
capture around the centre of the screen: 12 divisions is the whole screen of
the device, a narrower window updates faster.

The markers on the edges of the screen can be dragged: channel positions on
the left, the trigger level on the right, the trigger point on top. A double
click centres them.

Below the screen are measurements taken from the captured samples: voltages,
and frequency, period and duty cycle if the window holds a whole period.
