//! The oscilloscope screen: decoding of captured data and painting.

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, pos2, vec2,
};

use crate::device::Capture;
use crate::settings::{H_DIVS, UNITS_PER_DIV, V_DIVS};

/// Sample value at the vertical centre of the screen: a channel positioned
/// there (offset 100) reads 130 with no signal.
const ZERO_LEVEL: f32 = 130.0;

pub const CHANNEL_COLORS: [Color32; 2] = [
    Color32::from_rgb(0xf5, 0xd5, 0x47),
    Color32::from_rgb(0x4f, 0xc3, 0xf7),
];

const BACKGROUND: Color32 = Color32::from_rgb(0x0b, 0x0f, 0x12);
const GRID: Color32 = Color32::from_rgb(0x2a, 0x33, 0x3a);
const AXIS: Color32 = Color32::from_rgb(0x55, 0x63, 0x6e);
const TEXT: Color32 = Color32::from_rgb(0xc8, 0xd0, 0xd6);
pub const CURSOR_COLOR: Color32 = Color32::from_rgb(0xe8, 0x8a, 0xd8);
pub const MATH_COLOR: Color32 = Color32::from_rgb(0xff, 0x8a, 0x65);

/// The channel number of the trace that is computed from the channels.
pub const MATH_CHANNEL: usize = 3;

pub struct Trace {
    /// 1-based channel number.
    pub channel: usize,
    /// The samples on the screen, in divisions from its vertical centre.
    pub divs: Vec<f32>,
    /// Samples per horizontal division.
    pub per_div: f32,
    /// Where the first sample is, in divisions from the left edge of the
    /// screen. Not on it if the edge is between two samples: a little to the
    /// left then.
    pub start_div: f32,
    /// The curve through the samples, `curve_step` points from one sample
    /// to the next, the first one on the first sample. Empty if the samples
    /// are close enough to do without.
    pub curve: Vec<f32>,
    pub curve_step: usize,
    /// All the samples of the capture, those beyond the screen included.
    pub whole: Vec<f32>,
    /// Some of the samples on the screen are at the end of what the device
    /// captures, 0 or 255: the signal may go further, and its levels are
    /// more than they seem.
    pub clipped: bool,
}

/// Samples this many per division or more need no curve between them.
const DENSE_PER_DIV: f32 = 100.0;

/// How many samples on each side of a point of the curve take part in it.
const KERNEL_REACH: isize = 8;

/// sin(pi x) / (pi x)
fn sinc(x: f32) -> f32 {
    if x.abs() < 1e-6 {
        1.0
    } else {
        let x = x * std::f32::consts::PI;
        x.sin() / x
    }
}

/// The signal between the samples `first` to `first + count - 1`, with
/// `step` points from one sample to the next.
///
/// A signal that has nothing at half the sample rate and above is the sum of
/// a sin(x)/x around each of its samples. That reaches endlessly far, so it
/// is cut off, softly, after `KERNEL_REACH` samples: the Lanczos kernel. The
/// samples before `first` and after the last take part, as far as there are
/// any.
fn interpolate(samples: &[f32], first: usize, count: usize, step: usize) -> Vec<f32> {
    if count == 0 || step == 0 || first + count > samples.len() {
        return Vec::new();
    }
    let last = samples.len() as isize - 1;
    // The weights are the same for every point at the same place between
    // two samples: they are made once for each such place, not for each
    // point, which is two sines for every sample that takes part in it.
    const TAPS: usize = 2 * KERNEL_REACH as usize;
    let kernels: Vec<[f32; TAPS]> = (1..step)
        .map(|place| {
            let fraction = place as f32 / step as f32;
            let mut kernel = [0.0; TAPS];
            for (weight, tap) in kernel.iter_mut().zip((1 - KERNEL_REACH)..=KERNEL_REACH) {
                let distance = fraction - tap as f32;
                *weight = sinc(distance) * sinc(distance / KERNEL_REACH as f32);
            }
            // The cut off kernel does not quite add up to one.
            let sum: f32 = kernel.iter().sum();
            kernel.map(|weight| weight / sum)
        })
        .collect();
    let reach = KERNEL_REACH as usize;
    (0..(count - 1) * step + 1)
        .map(|point| {
            let base = first + point / step;
            if point % step == 0 {
                return samples[base];
            }
            let kernel = &kernels[point % step - 1];
            if base + 1 >= reach && base + reach < samples.len() {
                let taps = &samples[base + 1 - reach..=base + reach];
                return taps.iter().zip(kernel).map(|(s, w)| s * w).sum();
            }
            // Near an end of the samples: the one at the end stands for
            // those there are none of beyond it.
            kernel
                .iter()
                .zip((1 - KERNEL_REACH)..=KERNEL_REACH)
                .map(|(weight, tap)| {
                    samples[(base as isize + tap).clamp(0, last) as usize] * weight
                })
                .sum()
        })
        .collect()
}

impl Trace {
    pub fn min_max_mean(&self) -> Option<(f32, f32, f32)> {
        if self.divs.is_empty() {
            return None;
        }
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        let mut sum = 0.0;
        for &v in &self.divs {
            min = min.min(v);
            max = max.max(v);
            sum += v;
        }
        Some((min, max, sum / self.divs.len() as f32))
    }

    /// Where `values` are on the screen if there are `per_div` of them to
    /// the division, the first one on the first sample: in divisions, from
    /// the left edge and from the vertical centre.
    fn placed<'a>(&self, values: &'a [f32], per_div: f32) -> impl Iterator<Item = [f32; 2]> + 'a {
        let start_div = self.start_div;
        values
            .iter()
            .enumerate()
            .map(move |(i, &div)| [start_div + i as f32 / per_div, div])
    }

    /// Where the samples are on the screen.
    pub fn samples(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        self.placed(&self.divs, self.per_div)
    }

    /// The line that is drawn for the trace: with `smooth` the curve
    /// through the samples if there is one, straight from sample to sample
    /// otherwise.
    pub fn line(&self, smooth: bool) -> impl Iterator<Item = [f32; 2]> + '_ {
        if smooth && !self.curve.is_empty() {
            self.placed(&self.curve, self.per_div * self.curve_step as f32)
        } else {
            self.placed(&self.divs, self.per_div)
        }
    }
}

/// Splits raw capture data into one trace per channel.
///
/// With both channels enabled the device sends the samples interleaved
/// (ch1, ch2, ch1, ch2, ...).
///
/// The middle of the data is the centre of the screen. At `per_div` samples
/// per division the data may reach beyond the screen: what does is left out,
/// but for its part in the curve through the samples that are on it.
pub fn decode(capture: &Capture, per_div: f32) -> Vec<Trace> {
    let step = capture.channels.len().max(1);
    capture
        .channels
        .iter()
        .enumerate()
        .map(|(idx, &channel)| {
            let divs: Vec<f32> = capture
                .data
                .iter()
                .skip(idx)
                .step_by(step)
                .map(|&raw| (raw as f32 - ZERO_LEVEL) / UNITS_PER_DIV)
                .collect();
            // In samples, the edges of the screen need not be on one.
            let centre = (divs.len() / 2) as f32;
            // Fewer samples than the screen holds still have their middle
            // in its middle.
            let edge = centre - H_DIVS / 2.0 * per_div;
            let left = edge.max(0.0);
            let right = centre + H_DIVS / 2.0 * per_div;
            let first = left.floor() as usize;
            let end = (right.ceil() as usize + 1).min(divs.len());
            let first = first.min(end);
            let clipped = capture
                .data
                .iter()
                .skip(idx)
                .step_by(step)
                .take(end)
                .skip(first)
                .any(|&raw| raw == u8::MIN || raw == u8::MAX);
            let curve_step = if per_div < DENSE_PER_DIV {
                (DENSE_PER_DIV / per_div).ceil() as usize
            } else {
                0
            };
            Trace {
                channel,
                curve: interpolate(&divs, first, end - first, curve_step),
                curve_step,
                divs: divs[first..end].to_vec(),
                per_div,
                start_div: (first as f32 - edge) / per_div,
                whole: divs,
                clipped,
            }
        })
        .collect()
}

pub struct Marker {
    /// 1-based channel number, selects the colour.
    pub channel: usize,
    /// Position in divisions from the vertical centre.
    pub div: f32,
}

pub struct ScreenInfo<'a> {
    pub traces: &'a [Trace],
    /// The trace computed from those, if there is one.
    pub math: Option<&'a Trace>,
    /// Horizontal divisions shown.
    pub h_divs: usize,
    /// Zero level of each enabled channel, shown on the left edge.
    pub offsets: &'a [Marker],
    /// Trigger level, shown on the right edge.
    pub trigger: Option<Marker>,
    /// Horizontal position of the trigger point, in divisions from the
    /// centre, shown on the top edge.
    pub time_div: f32,
    /// Time cursors, in divisions from the centre, if shown.
    pub cursors_time: Option<[f32; 2]>,
    /// Voltage cursors, in divisions from the centre, if shown.
    pub cursors_level: Option<[f32; 2]>,
    /// Draw the curve through the samples where a trace has one, not
    /// straight lines from sample to sample.
    pub smooth: bool,
    /// The traces of the captures before, as a picture of all the
    /// divisions of the screen: see [`crate::retain`].
    pub retained: Option<egui::TextureId>,
    /// The last capture is in that picture, in a colour for how often its
    /// places are passed: it is not drawn over it in the colour of its
    /// channel.
    pub retained_alone: bool,
    /// Text in the top left corner.
    pub caption: &'a str,
    /// Text in the top right corner.
    pub state: &'a str,
    pub state_color: Color32,
}

/// What the user moved on the screen, in divisions from the centre.
#[derive(Default)]
pub struct ScreenAction {
    /// 1-based channel number and its new position.
    pub channel_offset: Option<(usize, f32)>,
    pub trigger_level: Option<f32>,
    pub time_div: Option<f32>,
    /// Which of the time cursors and its new position.
    pub cursor_time: Option<(usize, f32)>,
    /// Which of the voltage cursors and its new position.
    pub cursor_level: Option<(usize, f32)>,
}

/// Samples at least this far apart, in points, are marked with a dot.
const DOT_SPACING: f32 = 6.0;

/// Half the width of the strip along a cursor that takes the mouse.
const CURSOR_REACH: f32 = 5.0;

/// Half the size of the area around a marker that takes the mouse.
const HANDLE_REACH: f32 = 9.0;

/// Makes the marker at `at` draggable along one axis. Returns the size to
/// draw it at and, if the user moved it, the pointer position: `None` in it
/// stands for a double click, the request to centre the marker.
fn handle(
    ui: &egui::Ui,
    name: impl egui::AsIdSalt,
    at: Rect,
    vertical: bool,
) -> (f32, Option<Option<Pos2>>) {
    let response = ui
        .interact(at, ui.scope_id().with(name), Sense::click_and_drag())
        .on_hover_and_drag_cursor(if vertical {
            egui::CursorIcon::ResizeVertical
        } else {
            egui::CursorIcon::ResizeHorizontal
        });
    let scale = if response.hovered() || response.dragged() {
        1.5
    } else {
        1.0
    };
    let moved = if response.double_clicked() {
        Some(None)
    } else if response.dragged() {
        response.interact_pointer_pos().map(Some)
    } else {
        None
    };
    (scale, moved)
}

/// Positions the device can take are multiples of a unit.
fn snap(div: f32, limit: f32) -> f32 {
    ((div * UNITS_PER_DIV).round() / UNITS_PER_DIV).clamp(-limit, limit)
}

pub fn color_of(channel: usize) -> Color32 {
    if channel == MATH_CHANNEL {
        MATH_COLOR
    } else {
        CHANNEL_COLORS[(channel - 1) % CHANNEL_COLORS.len()]
    }
}

/// Paints the screen. The markers on its edges can be dragged, and double
/// clicked to centre them. The cursors can be dragged, too.
pub fn show(ui: &mut egui::Ui, size: egui::Vec2, info: &ScreenInfo) -> ScreenAction {
    let mut action = ScreenAction::default();
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let outer = response.rect;
    painter.rect_filled(outer, 4.0, BACKGROUND);

    // Leave room for the markers on both sides and the captions on top.
    let rect = Rect::from_min_max(outer.min + vec2(18.0, 22.0), outer.max - vec2(18.0, 10.0));
    if rect.width() < 50.0 || rect.height() < 50.0 {
        return action;
    }
    let h_divs = info.h_divs.max(1);
    let div_w = rect.width() / h_divs as f32;
    let div_h = rect.height() / V_DIVS;
    let centre = rect.center();
    let y_of = |div: f32| centre.y - div * div_h;
    let v_limit = V_DIVS / 2.0;
    let div_of_y = |y: f32| snap((centre.y - y) / div_h, v_limit);

    // Graticule.
    let grid = Stroke::new(1.0, GRID);
    let axis = Stroke::new(1.0, AXIS);
    for i in 1..h_divs {
        let x = rect.left() + i as f32 * div_w;
        painter.vline(x, rect.y_range(), grid);
    }
    for i in 1..V_DIVS as usize {
        let y = rect.top() + i as f32 * div_h;
        painter.hline(rect.x_range(), y, grid);
    }
    painter.vline(centre.x, rect.y_range(), axis);
    painter.hline(rect.x_range(), centre.y, axis);
    // Five ticks per division on the centre axes.
    for i in 0..=(h_divs * 5) {
        let x = rect.left() + i as f32 * div_w / 5.0;
        painter.vline(x, (centre.y - 3.0)..=(centre.y + 3.0), axis);
    }
    for i in 0..=(V_DIVS as usize * 5) {
        let y = rect.top() + i as f32 * div_h / 5.0;
        painter.hline((centre.x - 3.0)..=(centre.x + 3.0), y, axis);
    }
    painter.rect_stroke(rect, 0.0, axis, StrokeKind::Outside);

    // Trigger level.
    if let Some(trigger) = &info.trigger {
        let color = color_of(trigger.channel);
        let y = y_of(trigger.div).clamp(rect.top(), rect.bottom());
        let x = rect.right() + 3.0;
        let (scale, moved) = handle(
            ui,
            "trigger level",
            Rect::from_min_max(
                pos2(rect.right(), y - HANDLE_REACH),
                pos2(outer.right(), y + HANDLE_REACH),
            ),
            true,
        );
        if let Some(pos) = moved {
            action.trigger_level = Some(pos.map_or(0.0, |pos| div_of_y(pos.y)));
        }

        painter.extend(Shape::dashed_line(
            &[pos2(rect.left(), y), pos2(rect.right(), y)],
            Stroke::new(
                1.0,
                color.gamma_multiply(if moved.is_some() { 0.9 } else { 0.45 }),
            ),
            4.0,
            6.0,
        ));
        painter.add(Shape::convex_polygon(
            vec![
                pos2(x, y),
                pos2(x + 8.0 * scale, y - 5.0 * scale),
                pos2(x + 8.0 * scale, y + 5.0 * scale),
            ],
            color,
            Stroke::NONE,
        ));
        painter.text(
            pos2(x + 9.0, y),
            Align2::LEFT_CENTER,
            "T",
            FontId::proportional(10.0),
            if scale > 1.0 { BACKGROUND } else { color },
        );
    }

    // Trigger point.
    {
        let color = info.trigger.as_ref().map_or(TEXT, |t| color_of(t.channel));
        let x = (centre.x + info.time_div * div_w).clamp(rect.left(), rect.right());
        let (scale, moved) = handle(
            ui,
            "trigger point",
            Rect::from_min_max(
                pos2(x - HANDLE_REACH, rect.top() - 14.0),
                pos2(x + HANDLE_REACH, rect.top()),
            ),
            false,
        );
        if let Some(pos) = moved {
            action.time_div = Some(pos.map_or(0.0, |pos| {
                snap((pos.x - centre.x) / div_w, h_divs as f32 / 2.0)
            }));
        }
        if moved.is_some() {
            painter.vline(
                x,
                rect.y_range(),
                Stroke::new(1.0, color.gamma_multiply(0.6)),
            );
        }
        painter.add(Shape::convex_polygon(
            vec![
                pos2(x, rect.top() - 2.0),
                pos2(x - 5.0 * scale, rect.top() - 2.0 - 8.0 * scale),
                pos2(x + 5.0 * scale, rect.top() - 2.0 - 8.0 * scale),
            ],
            color,
            Stroke::NONE,
        ));
    }

    // Channel zero levels.
    for marker in info.offsets {
        let color = color_of(marker.channel);
        let y = y_of(marker.div).clamp(rect.top(), rect.bottom());
        let x = rect.left() - 3.0;
        let (scale, moved) = handle(
            ui,
            ("channel", marker.channel),
            Rect::from_min_max(
                pos2(outer.left(), y - HANDLE_REACH),
                pos2(rect.left(), y + HANDLE_REACH),
            ),
            true,
        );
        if let Some(pos) = moved {
            action.channel_offset = Some((marker.channel, pos.map_or(0.0, |pos| div_of_y(pos.y))));
            painter.extend(Shape::dashed_line(
                &[pos2(rect.left(), y), pos2(rect.right(), y)],
                Stroke::new(1.0, color.gamma_multiply(0.6)),
                2.0,
                6.0,
            ));
        }
        painter.add(Shape::convex_polygon(
            vec![
                pos2(x, y),
                pos2(x - 8.0 * scale, y - 5.0 * scale),
                pos2(x - 8.0 * scale, y + 5.0 * scale),
            ],
            color,
            Stroke::NONE,
        ));
        painter.text(
            pos2(x - 9.0, y),
            Align2::RIGHT_CENTER,
            marker.channel.to_string(),
            FontId::proportional(10.0),
            if scale > 1.0 { BACKGROUND } else { color },
        );
    }

    // Traces, clipped to the graticule: those of the captures before under
    // the one of the last.
    let trace_painter = painter.with_clip_rect(rect);
    if let Some(retained) = info.retained {
        trace_painter.image(
            retained,
            rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }
    let last = info.retained.is_none() || !info.retained_alone;
    for trace in info.traces.iter().chain(info.math).filter(|_| last) {
        if trace.divs.len() < 2 {
            continue;
        }
        let color = color_of(trace.channel);
        let on_screen = |[x, y]: [f32; 2]| pos2(rect.left() + x * div_w, y_of(y));
        if div_w / trace.per_div >= DOT_SPACING {
            for sample in trace.samples() {
                trace_painter.circle_filled(on_screen(sample), 2.5, color);
            }
        }
        let points = trace.line(info.smooth).map(on_screen).collect();
        trace_painter.add(Shape::line(points, Stroke::new(1.5, color)));
    }

    // Cursors: over the traces, and they can be taken anywhere along them.
    let cursor_stroke = |active: bool| {
        Stroke::new(
            1.0,
            CURSOR_COLOR.gamma_multiply(if active { 1.0 } else { 0.7 }),
        )
    };
    if let Some(cursors) = info.cursors_time {
        let limit = h_divs as f32 / 2.0;
        for (idx, div) in cursors.into_iter().enumerate() {
            let x = (centre.x + div * div_w).clamp(rect.left(), rect.right());
            let (scale, moved) = handle(
                ui,
                ("time cursor", idx),
                Rect::from_min_max(
                    pos2(x - CURSOR_REACH, rect.top()),
                    pos2(x + CURSOR_REACH, rect.bottom()),
                ),
                false,
            );
            if let Some(Some(pos)) = moved {
                action.cursor_time = Some((idx, ((pos.x - centre.x) / div_w).clamp(-limit, limit)));
            }
            painter.extend(Shape::dashed_line(
                &[pos2(x, rect.top()), pos2(x, rect.bottom())],
                cursor_stroke(scale > 1.0),
                6.0,
                3.0,
            ));
            painter.text(
                pos2(x + 3.0, rect.bottom() - 2.0),
                Align2::LEFT_BOTTOM,
                format!("X{}", idx + 1),
                FontId::proportional(10.0),
                CURSOR_COLOR,
            );
        }
    }
    if let Some(cursors) = info.cursors_level {
        for (idx, div) in cursors.into_iter().enumerate() {
            let y = y_of(div).clamp(rect.top(), rect.bottom());
            let (scale, moved) = handle(
                ui,
                ("level cursor", idx),
                Rect::from_min_max(
                    pos2(rect.left(), y - CURSOR_REACH),
                    pos2(rect.right(), y + CURSOR_REACH),
                ),
                true,
            );
            if let Some(Some(pos)) = moved {
                action.cursor_level =
                    Some((idx, ((centre.y - pos.y) / div_h).clamp(-v_limit, v_limit)));
            }
            painter.extend(Shape::dashed_line(
                &[pos2(rect.left(), y), pos2(rect.right(), y)],
                cursor_stroke(scale > 1.0),
                6.0,
                3.0,
            ));
            painter.text(
                pos2(rect.right() - 3.0, y - 1.0),
                Align2::RIGHT_BOTTOM,
                format!("Y{}", idx + 1),
                FontId::proportional(10.0),
                CURSOR_COLOR,
            );
        }
    }

    painter.text(
        pos2(rect.left(), outer.top() + 5.0),
        Align2::LEFT_TOP,
        info.caption,
        FontId::proportional(12.0),
        TEXT,
    );
    painter.text(
        pos2(rect.right(), outer.top() + 5.0),
        Align2::RIGHT_TOP,
        info.state,
        FontId::proportional(12.0),
        info.state_color,
    );

    action
}

/// What the generator is set to put out, for [`show_waveform`].
pub struct Waveform<'a> {
    /// The level, -1 to 1, at a phase, 0 to 1 of a period. `None` if the
    /// shape is not known.
    pub shape: &'a dyn Fn(f32) -> Option<f32>,
    /// In volts.
    pub amplitude: f32,
    /// In volts.
    pub offset: f32,
    /// Volts at the top edge; as many below zero at the bottom edge.
    pub limit: f32,
    /// Labels of the start and of the end of each period shown.
    pub times: &'a [String],
    /// Text in place of the waveform if its shape is not known.
    pub unknown: &'a str,
    /// Text in the top left corner.
    pub caption: &'a str,
    /// Text in the top right corner.
    pub state: &'a str,
    pub state_color: Color32,
}

/// Paints what the generator is set to: a drawing made here, not a
/// measurement.
pub fn show_waveform(ui: &mut egui::Ui, size: egui::Vec2, info: &Waveform) {
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let outer = response.rect;
    painter.rect_filled(outer, 4.0, BACKGROUND);

    // Room for the captions on top, the volts on the left, the times below.
    let rect = Rect::from_min_max(outer.min + vec2(46.0, 22.0), outer.max - vec2(18.0, 22.0));
    let periods = info.times.len().saturating_sub(1);
    if rect.width() < 50.0 || rect.height() < 50.0 || periods == 0 || info.limit <= 0.0 {
        return;
    }
    let font = FontId::proportional(13.0);
    let small = FontId::proportional(11.0);
    let y_of = |volts: f32| rect.center().y - volts / info.limit * rect.height() / 2.0;

    // A line every half volt, a label every volt.
    let grid = Stroke::new(1.0, GRID);
    let axis = Stroke::new(1.0, AXIS);
    let steps = (info.limit * 2.0).floor() as i32;
    for step in -steps..=steps {
        let volts = step as f32 / 2.0;
        let y = y_of(volts);
        painter.hline(rect.x_range(), y, if step == 0 { axis } else { grid });
        if step % 2 == 0 {
            painter.text(
                pos2(rect.left() - 6.0, y),
                Align2::RIGHT_CENTER,
                format!("{} V", volts),
                small.clone(),
                TEXT,
            );
        }
    }
    // A line every quarter of a period.
    let period_w = rect.width() / periods as f32;
    for quarter in 0..=periods * 4 {
        let x = rect.left() + quarter as f32 * period_w / 4.0;
        painter.vline(
            x,
            rect.y_range(),
            if quarter % 4 == 0 { axis } else { grid },
        );
    }
    for (idx, time) in info.times.iter().enumerate() {
        let (x, align) = if idx == 0 {
            (rect.left(), Align2::LEFT_TOP)
        } else if idx == periods {
            (rect.right(), Align2::RIGHT_TOP)
        } else {
            (rect.left() + idx as f32 * period_w, Align2::CENTER_TOP)
        };
        painter.text(
            pos2(x, rect.bottom() + 4.0),
            align,
            time,
            small.clone(),
            TEXT,
        );
    }
    painter.rect_stroke(rect, 0.0, axis, StrokeKind::Inside);

    let color = CHANNEL_COLORS[0];
    let dashed = |volts: f32, alpha: f32| {
        let y = y_of(volts);
        Shape::dashed_line(
            &[pos2(rect.left(), y), pos2(rect.right(), y)],
            Stroke::new(1.0, color.gamma_multiply(alpha)),
            4.0,
            6.0,
        )
    };
    painter.extend(dashed(info.offset, 0.45));

    if (info.shape)(0.0).is_some() {
        // Several points per pixel keep the edges of a square wave upright.
        let points = (rect.width() * 4.0) as usize;
        let line: Vec<Pos2> = (0..=points)
            .filter_map(|idx| {
                let at = idx as f32 / points as f32;
                let phase = (at * periods as f32).fract();
                let level = (info.shape)(phase)?;
                Some(pos2(
                    rect.left() + at * rect.width(),
                    y_of(info.offset + info.amplitude * level),
                ))
            })
            .collect();
        painter
            .with_clip_rect(rect)
            .add(Shape::line(line, Stroke::new(1.5, color)));
    } else {
        // Only where it stays within is known.
        painter.extend(dashed(info.offset + info.amplitude, 0.8));
        painter.extend(dashed(info.offset - info.amplitude, 0.8));
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            info.unknown,
            font.clone(),
            TEXT,
        );
    }

    painter.text(
        outer.min + vec2(46.0, 4.0),
        Align2::LEFT_TOP,
        info.caption,
        font.clone(),
        TEXT,
    );
    painter.text(
        pos2(outer.right() - 18.0, outer.top() + 4.0),
        Align2::RIGHT_TOP,
        info.state,
        font,
        info.state_color,
    );
}

/// A line of a [`Graph`]: its points are in divisions from the left and
/// from the bottom edge.
pub struct GraphLine {
    pub color: Color32,
    pub points: Vec<[f32; 2]>,
}

/// What [`show_graph`] paints: something that is not volts over time.
pub struct Graph<'a> {
    pub h_divs: usize,
    pub v_divs: usize,
    /// Make the divisions as wide as high, as the scales of both axes are
    /// of a kind.
    pub square: bool,
    /// Draw the axes through the centre.
    pub axes: bool,
    pub lines: &'a [GraphLine],
    /// A point to mark, as those of the lines.
    pub mark: Option<[f32; 2]>,
    /// Labels below the bottom edge, at divisions from the left.
    pub x_labels: &'a [(f32, String)],
    /// Labels left of the left edge, at divisions from the bottom.
    pub y_labels: &'a [(f32, String)],
    /// Text in the middle, if there is nothing to draw.
    pub message: Option<&'a str>,
    /// Text in the top left corner.
    pub caption: &'a str,
    /// Text in the top right corner.
    pub state: &'a str,
    pub state_color: Color32,
}

pub fn show_graph(ui: &mut egui::Ui, size: egui::Vec2, info: &Graph) {
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let outer = response.rect;
    painter.rect_filled(outer, 4.0, BACKGROUND);

    // Room for the captions on top and for the labels left and below.
    let room = Rect::from_min_max(outer.min + vec2(52.0, 22.0), outer.max - vec2(18.0, 22.0));
    let (h_divs, v_divs) = (info.h_divs.max(1) as f32, info.v_divs.max(1) as f32);
    if room.width() < 50.0 || room.height() < 50.0 {
        return;
    }
    let mut div = vec2(room.width() / h_divs, room.height() / v_divs);
    if info.square {
        div = egui::Vec2::splat(div.x.min(div.y));
    }
    let rect = Rect::from_center_size(room.center(), vec2(div.x * h_divs, div.y * v_divs));
    let at = |[x, y]: [f32; 2]| pos2(rect.left() + x * div.x, rect.bottom() - y * div.y);

    let grid = Stroke::new(1.0, GRID);
    let axis = Stroke::new(1.0, AXIS);
    for i in 1..info.h_divs {
        painter.vline(rect.left() + i as f32 * div.x, rect.y_range(), grid);
    }
    for i in 1..info.v_divs {
        painter.hline(rect.x_range(), rect.top() + i as f32 * div.y, grid);
    }
    if info.axes {
        painter.vline(rect.center().x, rect.y_range(), axis);
        painter.hline(rect.x_range(), rect.center().y, axis);
    }
    painter.rect_stroke(rect, 0.0, axis, StrokeKind::Outside);

    let small = FontId::proportional(11.0);
    for (x, label) in info.x_labels {
        let align = if *x <= 0.0 {
            Align2::LEFT_TOP
        } else if *x >= h_divs {
            Align2::RIGHT_TOP
        } else {
            Align2::CENTER_TOP
        };
        let pos = at([*x, 0.0]) + vec2(0.0, 4.0);
        painter.text(pos, align, label, small.clone(), TEXT);
    }
    for (y, label) in info.y_labels {
        let pos = at([0.0, *y]) - vec2(6.0, 0.0);
        painter.text(pos, Align2::RIGHT_CENTER, label, small.clone(), TEXT);
    }

    let clipped = painter.with_clip_rect(rect);
    for line in info.lines {
        if line.points.len() < 2 {
            continue;
        }
        let points: Vec<Pos2> = line.points.iter().map(|&point| at(point)).collect();
        clipped.add(Shape::line(points, Stroke::new(1.5, line.color)));
    }
    if let Some(mark) = info.mark {
        clipped.circle_stroke(at(mark), 5.0, Stroke::new(1.5, CURSOR_COLOR));
    }
    if let Some(message) = info.message {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            message,
            FontId::proportional(13.0),
            TEXT,
        );
    }

    painter.text(
        pos2(rect.left(), outer.top() + 5.0),
        Align2::LEFT_TOP,
        info.caption,
        FontId::proportional(12.0),
        TEXT,
    );
    painter.text(
        pos2(rect.right(), outer.top() + 5.0),
        Align2::RIGHT_TOP,
        info.state,
        FontId::proportional(12.0),
        info.state_color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_short() {
        // Half a screen of samples, in the middle of it.
        let capture = Capture {
            channels: vec![1],
            data: vec![128; 600],
            applied: 0,
        };
        let trace = &decode(&capture, 100.0)[0];
        assert_eq!(trace.divs.len(), 600);
        assert_eq!(trace.start_div, 3.0);
    }

    #[test]
    fn clipped() {
        let at = |raw: u8, place: usize| {
            let mut data = vec![128u8; 1200];
            data[place] = raw;
            let capture = Capture {
                channels: vec![1],
                data,
                applied: 0,
            };
            decode(&capture, 50.0)[0].clipped
        };
        // 50 samples a division: 600 on the screen, from 300 on.
        assert!(!at(128, 600));
        assert!(at(255, 600));
        assert!(at(0, 300));
        assert!(at(0, 900));
        // Beyond the screen it does not count.
        assert!(!at(255, 100));
        assert!(!at(0, 1100));
    }

    fn capture(channels: Vec<usize>) -> Capture {
        let samples = 1200 * channels.len();
        Capture {
            channels,
            data: (0..samples).map(|i| (i % 251) as u8).collect(),
            applied: 0,
        }
    }

    #[test]
    fn decode_whole() {
        let traces = decode(&capture(vec![1, 2]), 100.0);
        assert_eq!(traces.len(), 2);
        assert_eq!(traces[1].divs.len(), 1200);
        assert_eq!(traces[1].whole, traces[1].divs);
        assert_eq!(traces[1].start_div, 0.0);
    }

    #[test]
    fn decode_fast() {
        // 50 ns per division: samples 525 to 675 are on the screen.
        let trace = &decode(&capture(vec![1]), 12.5)[0];
        assert_eq!(trace.divs.len(), 151);
        assert_eq!(trace.start_div, 0.0);
        assert_eq!(
            trace.divs[0],
            ((525 % 251) as f32 - ZERO_LEVEL) / UNITS_PER_DIV
        );

        // 5 ns per division: the edges are between samples 592 and 593, and
        // between 607 and 608.
        let trace = &decode(&capture(vec![1]), 1.25)[0];
        assert_eq!(trace.divs.len(), 17);
        assert_eq!(trace.whole.len(), 1200);
        assert!((trace.start_div + 0.4).abs() < 1e-6);
        let last = trace.start_div + 16.0 / trace.per_div;
        assert!((last - 12.4).abs() < 1e-5);
    }

    #[test]
    fn decode_curve() {
        // Close enough samples get none.
        assert!(decode(&capture(vec![1]), 100.0)[0].curve.is_empty());

        // 5 ns per division: 80 points from one sample to the next make the
        // 100 per division, and every 80th is a sample.
        let trace = &decode(&capture(vec![1]), 1.25)[0];
        assert_eq!(trace.curve_step, 80);
        assert_eq!(trace.curve.len(), 16 * 80 + 1);
        for (idx, &sample) in trace.divs.iter().enumerate() {
            assert_eq!(trace.curve[idx * 80], sample);
        }
    }

    #[test]
    fn interpolate_sine() {
        // 50 MHz sampled every 4 ns: five samples a period.
        let sine = |at: f32| (at * std::f32::consts::TAU / 5.0).sin();
        let samples: Vec<f32> = (0..200).map(|i| sine(i as f32)).collect();
        let curve = interpolate(&samples, 90, 20, 10);
        assert_eq!(curve.len(), 191);
        for (idx, &value) in curve.iter().enumerate() {
            let expected = sine(90.0 + idx as f32 / 10.0);
            assert!((value - expected).abs() < 0.01, "{idx}: {value} {expected}");
        }
    }

    #[test]
    fn interpolate_flat() {
        // Up to the ends of the data, where samples are missing.
        let curve = interpolate(&[1.5; 12], 0, 12, 4);
        assert_eq!(curve.len(), 45);
        assert!(curve.iter().all(|value| (value - 1.5).abs() < 1e-5));
        assert!(interpolate(&[1.5; 12], 6, 7, 4).is_empty());
    }
}
