//! The traces of past captures, kept on the screen under the last one: what
//! shows an eye, or how much an edge moves from one capture to the next.

use std::ops::Range;
use std::time::Instant;

use eframe::egui::{Color32, ColorImage};

use crate::screen::{self, Trace};
use crate::settings::{H_DIVS, V_DIVS};

/// How long the trace of a capture stays on the screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Retain {
    #[default]
    Off,
    Secs1,
    Secs5,
    Forever,
}

impl Retain {
    pub const ALL: [Self; 4] = [Self::Off, Self::Secs1, Self::Secs5, Self::Forever];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Secs1 => "1 s",
            Self::Secs5 => "5 s",
            Self::Forever => "∞",
        }
    }

    /// The name it is remembered by.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Secs1 => "1s",
            Self::Secs5 => "5s",
            Self::Forever => "forever",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|retain| retain.name() == name)
    }

    /// After how many seconds a trace is gone, if it ever is.
    fn secs(self) -> Option<f32> {
        match self {
            Self::Off | Self::Forever => None,
            Self::Secs1 => Some(1.0),
            Self::Secs5 => Some(5.0),
        }
    }
}

/// The screen is this many cells to the division: about what a window of
/// the size the program starts with has of pixels.
const CELLS_PER_DIV: usize = 80;
const WIDTH: usize = H_DIVS as usize * CELLS_PER_DIV;
const HEIGHT: usize = V_DIVS as usize * CELLS_PER_DIV;
/// The size of the picture, in cells, as egui has it: across, then down.
pub const SIZE: [usize; 2] = [WIDTH, HEIGHT];

/// One for each channel and one for the math trace, by channel number.
const LAYERS: usize = 3;

/// A trace fades like the glow of a tube does, by the same part of what is
/// left of it in the same time. After the time it is retained for, this
/// little is left of it: too little to be seen.
const LEFT_AT_END: f32 = 0.02;

/// How bright a place is that a trace passed once when another one is
/// passed all the time: it is still to be seen.
const DIMMEST: f32 = 0.25;

/// In the graded picture the colours go from the rarest to the most often
/// over at least this many passes: with fewer captures than that, none is
/// called often yet.
const GRADED_SPAN: f32 = 16.0;

/// The colours of the graded picture, from where a trace passed once to
/// where traces pass most: cool to warm, as on the scopes that have it.
const GRADES: [[u8; 3]; 7] = [
    [0x8a, 0x50, 0xf0],
    [0x38, 0x70, 0xf8],
    [0x20, 0xc0, 0xe0],
    [0x38, 0xd0, 0x58],
    [0xf0, 0xe0, 0x30],
    [0xf8, 0x98, 0x28],
    [0xf0, 0x40, 0x30],
];

/// The colour of a part of the way from the rarest to the most often, 0 to
/// 1.
pub fn grade(part: f32) -> Color32 {
    let at = part.clamp(0.0, 1.0) * (GRADES.len() - 1) as f32;
    let below = (at.floor() as usize).min(GRADES.len() - 2);
    let between = at - below as f32;
    let mix = |idx: usize| {
        let (from, to) = (GRADES[below][idx] as f32, GRADES[below + 1][idx] as f32);
        // Rounded: none is below zero.
        (from + (to - from) * between + 0.5) as u8
    };
    Color32::from_rgb(mix(0), mix(1), mix(2))
}

/// Where on the way from the rarest to the most often a place is that was
/// passed `weight` times, if the one passed most was passed `most` times.
///
/// By the logarithm: twice as often is the same step anywhere. Or what is
/// passed all the time has the warm colours to itself, and what is passed
/// once in ten times and once in a thousand is the same violet.
fn graded_part(weight: f32, most: f32) -> f32 {
    (weight.max(1.0).ln() / graded_most(most).ln()).clamp(0.0, 1.0)
}

/// How many passes the warmest colour stands for, if the place passed most
/// was passed `most` times.
pub fn graded_most(most: f32) -> f32 {
    most.max(GRADED_SPAN)
}

/// The traces of the captures so far as a picture of the screen: how often,
/// lately, a trace passed each place of it. That costs the same however many
/// captures there are, and where they pass often shows brighter than where
/// they pass once.
pub struct Retained {
    /// A weight for each cell, row after row from the top: one for each
    /// trace that passed it, less of it the longer ago that was. Empty until
    /// there is a trace of that layer.
    ///
    /// The weights are what is here times `left`: fading is the same for
    /// all of them, and that way it is one number made smaller, not a pass
    /// over six hundred thousand cells of each trace with each capture.
    layers: [Vec<f32>; LAYERS],
    left: f32,
    /// The rows any trace passed: the others hold nothing. A trace keeps to
    /// a part of the screen, and the rest of it is not to be gone through
    /// with each capture.
    rows: Range<usize>,
    /// When the last capture was added.
    last: Option<Instant>,
    captures: u64,
}

impl Default for Retained {
    fn default() -> Self {
        Self {
            layers: Default::default(),
            left: 1.0,
            rows: 0..0,
            last: None,
            captures: 0,
        }
    }
}

/// With less than this left of what the cells hold they are made to hold
/// their weights again: far from where the numbers get too large to add
/// one more pass to.
const LEFT_LEAST: f32 = 1e-3;

/// A weight below this is not seen: it makes less than half a step of the
/// brightest colour.
const SEEN_LEAST: f32 = 0.5 / 255.0;

/// The picture of the retained traces, see [`Retained::image`].
pub struct Picture {
    /// The rows of the screen it is of. The rest of it is clear, and stays
    /// so until the picture is cleared: the rows only become more.
    pub rows: Range<usize>,
    /// Of those rows only.
    pub image: ColorImage,
    /// How often the place passed most was passed, by the traces of all
    /// channels together: what the warmest colour of a graded picture
    /// stands for, see [`graded_most`]. Not looked for if not graded.
    pub most: Option<f32>,
}

impl Retained {
    /// How many captures are in the picture, those that faded since
    /// included.
    pub fn captures(&self) -> u64 {
        self.captures
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Adds the traces of a capture, as they are drawn on the screen, with
    /// `smooth` or without. What was there before fades by as much as
    /// `retain` has it fade in the time since: not while there are no
    /// captures, so what is on the screen stays when the scope is stopped.
    pub fn add<'a>(
        &mut self,
        traces: impl IntoIterator<Item = &'a Trace>,
        smooth: bool,
        retain: Retain,
        now: Instant,
    ) {
        if let (Some(secs), Some(last)) = (retain.secs(), self.last) {
            let elapsed = now.saturating_duration_since(last).as_secs_f32();
            self.left *= LEFT_AT_END.powf(elapsed / secs);
            if self.left < LEFT_LEAST {
                let cells = self.rows.start * WIDTH..self.rows.end * WIDTH;
                for layer in self.layers.iter_mut().filter(|layer| !layer.is_empty()) {
                    for weight in &mut layer[cells.clone()] {
                        *weight *= self.left;
                    }
                }
                self.left = 1.0;
            }
        }
        self.last = Some(now);
        self.captures += 1;

        for trace in traces {
            let Some(layer) = trace
                .channel
                .checked_sub(1)
                .and_then(|idx| self.layers.get_mut(idx))
            else {
                continue;
            };
            if layer.is_empty() {
                layer.resize(WIDTH * HEIGHT, 0.0);
            }
            if let Some(rows) = draw(layer, trace.line(smooth), 1.0 / self.left) {
                self.rows = if self.rows.is_empty() {
                    rows
                } else {
                    self.rows.start.min(rows.start)..self.rows.end.max(rows.end)
                };
            }
        }
    }

    /// The cells of the rows any trace passed, in each layer that has them.
    fn held(&self) -> impl Iterator<Item = (usize, &[f32])> {
        let cells = self.rows.start * WIDTH..self.rows.end * WIDTH;
        self.layers
            .iter()
            .enumerate()
            .filter(|(_, layer)| !layer.is_empty())
            .map(move |(idx, layer)| (idx, &layer[cells.clone()]))
    }

    /// How often each cell of the rows any trace passed was passed by the
    /// traces of all channels together.
    fn passes(&self) -> Vec<f32> {
        let mut passes = vec![0.0; self.rows.len() * WIDTH];
        for (_, layer) in self.held() {
            for (sum, weight) in passes.iter_mut().zip(layer) {
                *sum += weight * self.left;
            }
        }
        passes
    }

    /// The picture, to be laid over the graticule: clear where no trace
    /// passed. Each trace in the colour of its channel, brighter where
    /// traces pass often, or `graded`: all of them together, in a colour for
    /// how often they pass, see [`grade`].
    pub fn image(&self, graded: bool) -> Picture {
        let size = [WIDTH, self.rows.len()];
        let mut pixels = vec![Color32::TRANSPARENT; size[0] * size[1]];
        if graded {
            let passes = self.passes();
            let most = most_of(&passes);
            let colours = Steps::new(SEEN_LEAST, most, |weight| {
                // A trace that is fading goes clear, in the colour of what
                // was passed once.
                let [r, g, b, _] = grade(graded_part(weight, most)).to_array();
                let alpha = weight.min(1.0);
                // Rounded: none is below zero.
                let part = |value: u8| (value as f32 * alpha + 0.5) as u8;
                Color32::from_rgba_premultiplied(part(r), part(g), part(b), part(255))
            });
            for (pixels, passes) in pixels.chunks_mut(WIDTH).zip(passes.chunks(WIDTH)) {
                // Most rows no trace passed, or none that is still seen.
                if most_of(passes) < SEEN_LEAST {
                    continue;
                }
                for (pixel, &weight) in pixels.iter_mut().zip(passes) {
                    if weight >= SEEN_LEAST {
                        *pixel = colours.of(weight);
                    }
                }
            }
            return Picture {
                rows: self.rows.clone(),
                image: ColorImage::new(size, pixels),
                most: Some(most),
            };
        }
        let seen = SEEN_LEAST / self.left;
        for (idx, layer) in self.held() {
            // In what the cells hold, not yet made weights by `left`.
            let held_most = most_of(layer);
            let most = held_most * self.left;
            if most <= 0.0 {
                continue;
            }
            let colour = screen::color_of(idx + 1).to_array();
            let colours = Steps::new(seen, held_most, |held| {
                let weight = held * self.left;
                // The more often the brighter, but not by as much: what is
                // rare is not to be lost next to what is not. A trace that
                // is fading gets dimmer than any that is whole.
                let brightness =
                    weight.min(1.0) * (DIMMEST + (1.0 - DIMMEST) * (weight / most).sqrt());
                // Rounded: none is below zero. The alpha is the brightness.
                let part = |value: u8| (value as f32 * brightness + 0.5) as u8;
                [part(colour[0]), part(colour[1]), part(colour[2]), part(255)]
            });
            for (pixels, layer) in pixels.chunks_mut(WIDTH).zip(layer.chunks(WIDTH)) {
                // Most rows no trace passed, or none that is still seen.
                if most_of(layer) < seen {
                    continue;
                }
                for (pixel, &held) in pixels.iter_mut().zip(layer) {
                    if held < seen {
                        continue;
                    }
                    let [red, green, blue, alpha] = colours.of(held);
                    let [r, g, b, a] = pixel.to_array();
                    *pixel = Color32::from_rgba_premultiplied(
                        r.saturating_add(red),
                        g.saturating_add(green),
                        b.saturating_add(blue),
                        a.saturating_add(alpha),
                    );
                }
            }
        }
        Picture {
            rows: self.rows.clone(),
            image: ColorImage::new(size, pixels),
            most: None,
        }
    }
}

/// What the colour of a cell is, by its weight: worked out for steps of the
/// weight, not for each cell. A trace that fills the screen, a stream of
/// bits, has six hundred thousand of them to it, with each capture; the
/// steps are several hundred, and are worked out anew with each capture
/// too.
///
/// They are the steps a float has in its bits, 64 to each doubling: a
/// weight is about one percent off the one at the start of its step, and
/// that is what it gets the colour of. That is a step or two of the 255
/// of a colour, which is not seen.
struct Steps<T> {
    /// The step of the first value, as the bits of a float have it.
    first: u32,
    values: Vec<T>,
}

/// Of the 23 bits of the fraction of a float, the 6 at the top.
const STEP_SHIFT: u32 = 23 - 6;

impl<T: Copy> Steps<T> {
    /// The values of `value` for weights from `least` to `most`, both above
    /// zero.
    fn new(least: f32, most: f32, value: impl Fn(f32) -> T) -> Self {
        let first = least.to_bits() >> STEP_SHIFT;
        let last = most.max(least).to_bits() >> STEP_SHIFT;
        // The last step is that of `most` itself: what is passed most is
        // as bright as it gets.
        let values = (first..=last)
            .map(|step| {
                if step == last {
                    value(most.max(least))
                } else {
                    value(f32::from_bits(step << STEP_SHIFT))
                }
            })
            .collect();
        Self { first, values }
    }

    /// The value for `weight`, above zero: that of `least` below it, that
    /// of `most` above it.
    fn of(&self, weight: f32) -> T {
        let step = (weight.to_bits() >> STEP_SHIFT).saturating_sub(self.first) as usize;
        self.values[step.min(self.values.len() - 1)]
    }
}

/// The most of weights, none of which is below zero, and zero of none.
///
/// Eight at a time: a plain fold has each step wait for the one before,
/// and of six hundred thousand cells that was most of the making of a
/// picture.
fn most_of(weights: &[f32]) -> f32 {
    let mut most = [0.0f32; 8];
    let (chunks, rest) = weights.as_chunks::<8>();
    for chunk in chunks {
        for (most, &weight) in most.iter_mut().zip(chunk) {
            if weight > *most {
                *most = weight;
            }
        }
    }
    most.into_iter()
        .chain(rest.iter().copied())
        .fold(0.0, f32::max)
}

/// Draws a line into a layer. Its points are in divisions, from the left
/// edge of the screen and from its vertical centre.
///
/// Each cell the line passes gets `pass` more, and no more than that however
/// many points of the line are in it: or a trace would weigh more where its
/// samples are close together. A trace goes from left to right, so what it
/// passes of a column of cells is one stretch of it, from the highest point
/// it has there to the lowest, and that is what is kept of it.
///
/// Returns the rows it passed, if it passed any.
fn draw(
    layer: &mut [f32],
    line: impl Iterator<Item = [f32; 2]>,
    pass: f32,
) -> Option<Range<usize>> {
    let mut top = vec![f32::INFINITY; WIDTH];
    let mut bottom = vec![f32::NEG_INFINITY; WIDTH];
    let cell = |[x, y]: [f32; 2]| {
        [
            x * CELLS_PER_DIV as f32,
            (V_DIVS / 2.0 - y) * CELLS_PER_DIV as f32,
        ]
    };

    let mut before: Option<[f32; 2]> = None;
    for point in line {
        // The math trace can be of anything: what is no number is a gap.
        if !point[0].is_finite() || !point[1].is_finite() {
            before = None;
            continue;
        }
        let point = cell(point);
        if let Some(before) = before {
            let (from, to) = if before[0] <= point[0] {
                (before, point)
            } else {
                (point, before)
            };
            let first = (from[0].floor() as isize).max(0);
            let last = (to[0].floor() as isize).min(WIDTH as isize - 1);
            let width = to[0] - from[0];
            let y_at =
                |x: f32| from[1] + (to[1] - from[1]) * ((x - from[0]) / width).clamp(0.0, 1.0);
            for column in first..=last {
                let column = column as usize;
                // The part of the line that is in this column: all of it if
                // it goes straight up.
                let (a, b) = if width > 0.0 {
                    (y_at(column as f32), y_at(column as f32 + 1.0))
                } else {
                    (from[1], to[1])
                };
                top[column] = top[column].min(a.min(b));
                bottom[column] = bottom[column].max(a.max(b));
            }
        }
        before = Some(point);
    }

    let mut rows: Option<Range<usize>> = None;
    for (column, (top, bottom)) in top.into_iter().zip(bottom).enumerate() {
        if bottom < 0.0 || top >= HEIGHT as f32 {
            continue;
        }
        let first = top.floor().max(0.0) as usize;
        let last = (bottom.floor() as usize).min(HEIGHT - 1);
        for row in first..=last {
            layer[row * WIDTH + column] += pass;
        }
        rows = Some(match rows {
            Some(rows) => rows.start.min(first)..rows.end.max(last + 1),
            None => first..last + 1,
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// A trace with a sample at every division, at these levels.
    fn trace(channel: usize, divs: &[f32]) -> Trace {
        Trace {
            channel,
            divs: divs.to_vec(),
            per_div: 1.0,
            start_div: 0.0,
            curve: Vec::new(),
            curve_step: 0,
            whole: divs.to_vec(),
            clipped: false,
        }
    }

    fn weight(retained: &Retained, layer: usize, x_div: f32, y_div: f32) -> f32 {
        let column = (x_div * CELLS_PER_DIV as f32) as usize;
        let row = ((V_DIVS / 2.0 - y_div) * CELLS_PER_DIV as f32) as usize;
        retained.layers[layer][row * WIDTH + column] * retained.left
    }

    /// The picture of the whole screen, clear outside its rows.
    fn whole(picture: Picture) -> ColorImage {
        let mut pixels = vec![Color32::TRANSPARENT; WIDTH * HEIGHT];
        pixels[picture.rows.start * WIDTH..picture.rows.end * WIDTH]
            .copy_from_slice(picture.image.pixels());
        ColorImage::new(SIZE, pixels)
    }

    fn alpha(image: &ColorImage, x_div: f32, y_div: f32) -> u8 {
        let column = (x_div * CELLS_PER_DIV as f32) as usize;
        let row = ((V_DIVS / 2.0 - y_div) * CELLS_PER_DIV as f32) as usize;
        image.pixels()[row * WIDTH + column].a()
    }

    #[test]
    fn names() {
        for retain in Retain::ALL {
            assert_eq!(Retain::from_name(retain.name()), Some(retain));
        }
        assert_eq!(Retain::from_name("a while"), None);
    }

    #[test]
    fn flat_line() {
        let mut retained = Retained::default();
        let flat = trace(1, &[1.5; 13]);
        retained.add([&flat], false, Retain::Forever, Instant::now());
        assert_eq!(retained.captures(), 1);
        // Once in each cell, though the points of the line meet in some.
        for x in [0.0, 0.5, 1.0, 6.0, 11.99] {
            assert_eq!(weight(&retained, 0, x, 1.495), 1.0, "at {}", x);
            assert_eq!(weight(&retained, 0, x, 1.52), 0.0);
            assert_eq!(weight(&retained, 0, x, 1.48), 0.0);
        }
        // Nothing of it in the layers of the other traces.
        assert!(retained.layers[1].is_empty());
    }

    #[test]
    fn steep_edge() {
        let mut retained = Retained::default();
        // Four divisions up in two.
        let mut edge = trace(2, &[-2.0, -2.0, 2.0, 2.0]);
        edge.per_div = 0.5;
        edge.start_div = 2.0;
        let points: Vec<[f32; 2]> = edge.line(false).collect();
        assert_eq!(points[1], [4.0, -2.0]);
        assert_eq!(points[2], [6.0, 2.0]);
        retained.add([&edge], false, Retain::Forever, Instant::now());
        // No gap along the edge: every row from the bottom to the top of it
        // has it somewhere.
        let rows = |y_div: f32| ((V_DIVS / 2.0 - y_div) * CELLS_PER_DIV as f32) as usize;
        for row in rows(2.0)..rows(-2.0) {
            let hits: f32 = retained.layers[1][row * WIDTH..(row + 1) * WIDTH]
                .iter()
                .sum();
            assert!(hits >= 1.0, "row {}", row);
        }
        // No wider than it is: what a column has of it and no more.
        assert_eq!(weight(&retained, 1, 5.0, 0.005), 1.0);
        assert_eq!(weight(&retained, 1, 5.0, 0.1), 0.0);
    }

    #[test]
    fn upright() {
        let mut layer = vec![0.0; WIDTH * HEIGHT];
        draw(&mut layer, [[3.0, -1.0], [3.0, 1.0]].into_iter(), 1.0);
        let column = 3 * CELLS_PER_DIV;
        let hits: f32 = (0..HEIGHT).map(|row| layer[row * WIDTH + column]).sum();
        // From one division below the centre to one above, both ends in.
        assert_eq!(hits, 2.0 * CELLS_PER_DIV as f32 + 1.0);
        assert_eq!(layer.iter().sum::<f32>(), hits);
    }

    #[test]
    fn off_screen() {
        let mut retained = Retained::default();
        let wild = trace(
            1,
            &[
                100.0,
                -100.0,
                f32::NAN,
                0.0,
                0.0,
                f32::INFINITY,
                1e30,
                -1e30,
            ],
        );
        let mut far = trace(2, &[0.0, 0.0]);
        far.start_div = -50.0;
        let mut beyond = trace(3, &[0.0, 0.0]);
        beyond.start_div = 40.0;
        let unknown = trace(7, &[0.0, 0.0]);
        let nobody = trace(0, &[0.0, 0.0]);
        retained.add(
            [&wild, &far, &beyond, &unknown, &nobody],
            false,
            Retain::Forever,
            Instant::now(),
        );
        // The part between the two samples on the screen is there.
        assert_eq!(weight(&retained, 0, 3.5, -0.005), 1.0);
        assert_eq!(retained.layers[1].iter().sum::<f32>(), 0.0);
        assert_eq!(retained.layers[2].iter().sum::<f32>(), 0.0);
        retained.image(false);
        retained.image(true);
    }

    #[test]
    fn graded() {
        let mut retained = Retained::default();
        let often = trace(1, &[1.0; 13]);
        let seldom = trace(1, &[0.0; 13]);
        let once = trace(2, &[-1.0; 13]);
        let now = Instant::now();
        retained.add([&once], false, Retain::Forever, now);
        for _ in 0..10 {
            retained.add([&seldom], false, Retain::Forever, now);
        }
        for _ in 0..1000 {
            retained.add([&often], false, Retain::Forever, now);
        }
        let picture = retained.image(true);
        assert_eq!(picture.most, Some(1000.0));
        let image = whole(picture);
        let at = |y_div: f32| {
            let row = ((V_DIVS / 2.0 - y_div) * CELLS_PER_DIV as f32) as usize;
            image.pixels()[row * WIDTH + 6 * CELLS_PER_DIV]
        };
        // The ends of the scale, whatever the channel, and a third of the
        // way for a hundredth of the passes: not lost at its cool end.
        assert_eq!(at(0.995), grade(1.0));
        assert_eq!(at(-1.005), grade(0.0));
        assert_eq!(at(-0.005), grade(1.0 / 3.0));
        assert_eq!(at(2.0), Color32::TRANSPARENT);
        // Cool to warm.
        assert!(grade(0.0).b() > grade(0.0).r() && grade(1.0).r() > grade(1.0).b());

        // A few captures are not often yet.
        assert!(graded_part(2.0, 2.0) < 0.3);
        assert_eq!(graded_part(0.3, 100.0), 0.0);
    }

    #[test]
    fn brightness() {
        let mut retained = Retained::default();
        let often = trace(1, &[1.0; 13]);
        let once = trace(1, &[-1.0; 13]);
        let now = Instant::now();
        retained.add([&once], false, Retain::Forever, now);
        for _ in 0..100 {
            retained.add([&often], false, Retain::Forever, now);
        }
        let image = whole(retained.image(false));
        assert_eq!(image.resolution(), [WIDTH, HEIGHT]);
        assert_eq!(alpha(&image, 6.0, 0.995), 255);
        // What was there once is dimmer, and still there.
        let dim = alpha(&image, 6.0, -1.005);
        assert!((60..130).contains(&dim), "{}", dim);
        assert_eq!(alpha(&image, 6.0, 0.0), 0);
        // In the colour of its channel.
        let pixel = image.pixels()[(3 * CELLS_PER_DIV) * WIDTH + 6 * CELLS_PER_DIV];
        assert_eq!(pixel, screen::color_of(1));
    }

    #[test]
    fn layers_add_up() {
        let mut retained = Retained::default();
        let one = trace(1, &[0.0; 13]);
        let two = trace(2, &[0.0; 13]);
        retained.add([&one, &two], false, Retain::Forever, Instant::now());
        let pixel = whole(retained.image(false)).pixels()[(4 * CELLS_PER_DIV) * WIDTH + 100];
        let [r1, g1, b1, _] = screen::color_of(1).to_array();
        let [r2, g2, b2, _] = screen::color_of(2).to_array();
        assert_eq!(
            pixel.to_array(),
            [
                r1.saturating_add(r2),
                g1.saturating_add(g2),
                b1.saturating_add(b2),
                255
            ]
        );
    }

    #[test]
    fn fades() {
        let old = trace(1, &[1.0; 13]);
        let new = trace(1, &[-1.0; 13]);
        let start = Instant::now();
        let later = |secs: f32| start + Duration::from_secs_f32(secs);

        let mut retained = Retained::default();
        retained.add([&old], false, Retain::Secs1, start);
        retained.add([&new], false, Retain::Secs1, later(0.5));
        let half = weight(&retained, 0, 6.0, 0.995);
        assert!((half - LEFT_AT_END.sqrt()).abs() < 1e-4, "{}", half);
        assert_eq!(weight(&retained, 0, 6.0, -1.005), 1.0);
        let image = whole(retained.image(false));
        assert!(alpha(&image, 6.0, 0.995) < alpha(&image, 6.0, -1.005));

        // Gone after its time: nothing to be seen of it.
        retained.add([&new], false, Retain::Secs1, later(1.5));
        assert!(weight(&retained, 0, 6.0, 0.995) < LEFT_AT_END);
        assert!(alpha(&whole(retained.image(false)), 6.0, 0.995) <= 1);
        assert!(alpha(&whole(retained.image(true)), 6.0, 0.995) <= 5);

        // Many captures later, through more than one making anew of what
        // the cells hold: the last is whole, the first long gone.
        for step in 0..2000 {
            retained.add(
                [&new],
                false,
                Retain::Secs1,
                later(1.5 + step as f32 * 0.004),
            );
        }
        assert!(weight(&retained, 0, 6.0, 0.995) < 1e-6);
        let last = weight(&retained, 0, 6.0, -1.005);
        // What a trace every 4 ms adds up to, each fading: 1 / (1 - left).
        let sum = 1.0 / (1.0 - LEFT_AT_END.powf(0.004));
        assert!((last / sum - 1.0).abs() < 0.01, "{} of {}", last, sum);
        assert_eq!(alpha(&whole(retained.image(false)), 6.0, -1.005), 255);

        // Five seconds are five times as long.
        let mut retained = Retained::default();
        retained.add([&old], false, Retain::Secs5, start);
        retained.add([&new], false, Retain::Secs5, later(2.5));
        assert!((weight(&retained, 0, 6.0, 0.995) - half).abs() < 1e-4);

        // And forever is.
        let mut retained = Retained::default();
        retained.add([&old], false, Retain::Forever, start);
        retained.add([&new], false, Retain::Forever, later(3600.0));
        assert_eq!(weight(&retained, 0, 6.0, 0.995), 1.0);
    }

    #[test]
    fn clear() {
        let mut retained = Retained::default();
        retained.add(
            [&trace(1, &[0.0; 13])],
            false,
            Retain::Forever,
            Instant::now(),
        );
        retained.clear();
        assert_eq!(retained.captures(), 0);
        let picture = retained.image(false);
        assert!(picture.rows.is_empty());
        assert!(whole(picture).pixels().iter().all(|pixel| pixel.a() == 0));
    }

    #[test]
    fn rows_passed() {
        // From a division above the centre to one below, and only those.
        let mut retained = Retained::default();
        let up = trace(1, &[1.0; 13]);
        let down = trace(2, &[-1.0; 13]);
        let row = |y_div: f32| ((V_DIVS / 2.0 - y_div) * CELLS_PER_DIV as f32) as usize;
        retained.add([&up], false, Retain::Forever, Instant::now());
        assert_eq!(retained.image(false).rows, row(1.0)..row(1.0) + 1);
        retained.add([&down], false, Retain::Forever, Instant::now());
        let picture = retained.image(true);
        assert_eq!(picture.rows, row(1.0)..row(-1.0) + 1);
        assert_eq!(
            picture.image.resolution(),
            [WIDTH, row(-1.0) + 1 - row(1.0)]
        );
        assert_eq!(picture.image.pixels()[0], grade(0.0));

        // A trace off the screen passes none.
        let mut retained = Retained::default();
        retained.add(
            [&trace(1, &[9.0; 13])],
            false,
            Retain::Secs1,
            Instant::now(),
        );
        assert!(retained.image(false).rows.is_empty());
    }
}
