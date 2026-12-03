//! The oscilloscope screen: decoding of captured data and painting.

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind,
};

use crate::device::Capture;
use crate::settings::{UNITS_PER_DIV, V_DIVS};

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

pub struct Trace {
    /// 1-based channel number.
    pub channel: usize,
    /// Samples, in divisions from the vertical centre of the screen.
    pub divs: Vec<f32>,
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
}

/// Splits raw capture data into one trace per channel.
///
/// With both channels enabled the device sends the samples interleaved
/// (ch1, ch2, ch1, ch2, ...).
pub fn decode(capture: &Capture) -> Vec<Trace> {
    let step = capture.channels.len().max(1);
    capture
        .channels
        .iter()
        .enumerate()
        .map(|(idx, &channel)| Trace {
            channel,
            divs: capture
                .data
                .iter()
                .skip(idx)
                .step_by(step)
                .map(|&raw| (raw as f32 - ZERO_LEVEL) / UNITS_PER_DIV)
                .collect(),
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
    /// Horizontal divisions shown. The traces are stretched over all of them.
    pub h_divs: usize,
    /// Zero level of each enabled channel, shown on the left edge.
    pub offsets: &'a [Marker],
    /// Trigger level, shown on the right edge.
    pub trigger: Option<Marker>,
    /// Text in the top left corner.
    pub caption: &'a str,
    /// Text in the top right corner.
    pub state: &'a str,
    pub state_color: Color32,
}

fn color_of(channel: usize) -> Color32 {
    CHANNEL_COLORS[(channel - 1) % CHANNEL_COLORS.len()]
}

pub fn show(ui: &mut egui::Ui, size: egui::Vec2, info: &ScreenInfo) {
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let outer = response.rect;
    painter.rect_filled(outer, 4.0, BACKGROUND);

    // Leave room for the markers on both sides and the captions on top.
    let rect = Rect::from_min_max(outer.min + vec2(18.0, 22.0), outer.max - vec2(18.0, 10.0));
    if rect.width() < 50.0 || rect.height() < 50.0 {
        return;
    }
    let h_divs = info.h_divs.max(1);
    let div_w = rect.width() / h_divs as f32;
    let div_h = rect.height() / V_DIVS;
    let centre = rect.center();
    let y_of = |div: f32| centre.y - div * div_h;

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
        painter.extend(Shape::dashed_line(
            &[pos2(rect.left(), y), pos2(rect.right(), y)],
            Stroke::new(1.0, color.gamma_multiply(0.45)),
            4.0,
            6.0,
        ));
        let x = rect.right() + 3.0;
        painter.add(Shape::convex_polygon(
            vec![pos2(x, y), pos2(x + 8.0, y - 5.0), pos2(x + 8.0, y + 5.0)],
            color,
            Stroke::NONE,
        ));
        painter.text(
            pos2(x + 9.0, y),
            Align2::LEFT_CENTER,
            "T",
            FontId::proportional(10.0),
            color,
        );
    }

    // The captured samples are centred on the trigger point.
    painter.add(Shape::convex_polygon(
        vec![
            pos2(centre.x, rect.top() - 2.0),
            pos2(centre.x - 5.0, rect.top() - 10.0),
            pos2(centre.x + 5.0, rect.top() - 10.0),
        ],
        info.trigger.as_ref().map_or(TEXT, |t| color_of(t.channel)),
        Stroke::NONE,
    ));

    // Channel zero levels.
    for marker in info.offsets {
        let color = color_of(marker.channel);
        let y = y_of(marker.div).clamp(rect.top(), rect.bottom());
        let x = rect.left() - 3.0;
        painter.add(Shape::convex_polygon(
            vec![pos2(x, y), pos2(x - 8.0, y - 5.0), pos2(x - 8.0, y + 5.0)],
            color,
            Stroke::NONE,
        ));
        painter.text(
            pos2(x - 9.0, y),
            Align2::RIGHT_CENTER,
            marker.channel.to_string(),
            FontId::proportional(10.0),
            color,
        );
    }

    // Traces, clipped to the graticule.
    let trace_painter = painter.with_clip_rect(rect);
    for trace in info.traces {
        if trace.divs.len() < 2 {
            continue;
        }
        let x_step = rect.width() / (trace.divs.len() - 1) as f32;
        let points: Vec<Pos2> = trace
            .divs
            .iter()
            .enumerate()
            .map(|(i, &div)| pos2(rect.left() + i as f32 * x_step, y_of(div)))
            .collect();
        trace_painter.add(Shape::line(
            points,
            Stroke::new(1.5, color_of(trace.channel)),
        ));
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
