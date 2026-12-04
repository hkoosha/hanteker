//! Measurements taken from captured samples. The device does not hand out
//! the ones it shows on its own screen.

use std::time::{Duration, Instant};

use crate::analysis::{Math, Volts};
use crate::screen::{MATH_CHANNEL, Trace};

/// A signal has to span this much, in divisions, to be measured: less is
/// noise as likely as not.
const MIN_SPAN: f32 = 0.3;
/// How far beyond the middle the signal has to go for a crossing to count,
/// as a fraction of its span.
const HYSTERESIS: f32 = 0.15;

/// Whole periods found in a trace.
#[derive(Debug, Clone, PartialEq)]
pub struct Cycles {
    /// Length of a period, in samples.
    pub period: f32,
    /// Part of the period the signal is above its middle, 0 to 1.
    pub duty: f32,
    /// Sample positions where the first and the last whole period start
    /// and end.
    pub first: f32,
    pub last: f32,
}

/// Finds the periods of a signal: by its crossings of the middle between
/// its minimum and maximum. Returns `None` unless there is at least one
/// whole period.
pub fn cycles(samples: &[f32]) -> Option<Cycles> {
    let min = samples.iter().copied().fold(f32::INFINITY, f32::min);
    let max = samples.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if samples.len() < 3 || max - min < MIN_SPAN {
        return None;
    }
    let mid = (min + max) / 2.0;
    let margin = (max - min) * HYSTERESIS;

    // Where the signal crossed the middle, between two samples.
    let crossing = |i: usize| {
        let (a, b) = (samples[i - 1], samples[i]);
        (i - 1) as f32 + (mid - a) / (b - a)
    };

    let mut rising = Vec::new();
    let mut falling = Vec::new();
    // Which side the signal was last seen on for sure, and the last crossing
    // towards the other side, which counts once the signal gets there.
    let mut high: Option<bool> = None;
    let mut candidate: Option<f32> = None;
    for i in 0..samples.len() {
        let v = samples[i];
        if i > 0 {
            let before = samples[i - 1];
            let upwards = before < mid && v >= mid;
            let downwards = before >= mid && v < mid;
            match high {
                Some(false) if upwards => candidate = Some(crossing(i)),
                Some(true) if downwards => candidate = Some(crossing(i)),
                _ => {}
            }
        }
        if v > mid + margin {
            if high == Some(false) {
                rising.extend(candidate.take());
            }
            high = Some(true);
        } else if v < mid - margin {
            if high == Some(true) {
                falling.extend(candidate.take());
            }
            high = Some(false);
        }
    }

    let (&first, &last) = (rising.first()?, rising.last()?);
    if rising.len() < 2 {
        return None;
    }
    let span = last - first;
    // Both are in the order they came in: the fall of a period is looked
    // for from where that of the one before was found, not from the start,
    // which of the hundreds of periods of noise is their number squared.
    let mut falls = falling.iter().copied().peekable();
    let above: f32 = rising
        .windows(2)
        .filter_map(|pair| {
            while falls.next_if(|&fall| fall <= pair[0]).is_some() {}
            let fall = *falls.peek()?;
            (fall < pair[1]).then(|| fall - pair[0])
        })
        .sum();
    Some(Cycles {
        period: span / (rising.len() - 1) as f32,
        duty: above / span,
        first,
        last,
    })
}

/// Root mean square of the samples, after `convert` (to volts, say). Over
/// the whole periods if there are any, else over all of the samples.
pub fn rms(samples: &[f32], cycles: Option<&Cycles>, convert: impl Fn(f32) -> f32) -> Option<f32> {
    let range = match cycles {
        // The samples from the first crossing up to the last, that one not
        // with them when it is on a sample: it starts the next period.
        Some(cycles) => cycles.first.ceil() as usize..cycles.last.ceil() as usize,
        None => 0..samples.len(),
    };
    let part = samples.get(range)?;
    if part.is_empty() {
        return None;
    }
    let sum: f32 = part.iter().map(|&v| convert(v).powi(2)).sum();
    Some((sum / part.len() as f32).sqrt())
}

/// Where each measurement is in a [`Row`] of [`rows`]. The math trace has
/// the first four.
pub const PP: usize = 0;
pub const MEAN: usize = 1;
pub const MIN: usize = 2;
pub const MAX: usize = 3;
pub const RMS: usize = 4;
pub const PERIOD: usize = 5;
pub const DUTY: usize = 6;

/// Simple measurements of what is on the screen: a row for each trace, in
/// volts and seconds, of the channels with `volts` for each and
/// `secs_per_div`.
pub fn rows(
    traces: &[Trace],
    volts: impl Fn(usize) -> Volts,
    secs_per_div: f64,
    math: Option<&Math>,
) -> Vec<Row> {
    // Of a trace with zero at `zero` divisions and `per_div` to the
    // division.
    let min_max_mean = |trace: &Trace, zero: f32, per_div: f32| {
        let (min, max, mean) = trace.min_max_mean()?;
        let level = |div: f32| Some(((div - zero) * per_div) as f64);
        Some(vec![
            Some(((max - min) * per_div) as f64),
            level(mean),
            level(min),
            level(max),
        ])
    };
    let mut rows = Vec::new();
    if let Some(math) = math
        && let Some(values) = min_max_mean(&math.trace, 0.0, math.per_div)
    {
        rows.push((MATH_CHANNEL, values));
    }
    for trace in traces {
        let secs_per_sample = secs_per_div / trace.per_div as f64;
        let channel = volts(trace.channel);
        let to_volts = |div: f32| (div - channel.offset_div) * channel.per_div;
        let Some(mut values) = min_max_mean(trace, channel.offset_div, channel.per_div) else {
            continue;
        };
        let cycles = cycles(&trace.divs);
        let rms = rms(&trace.divs, cycles.as_ref(), to_volts);
        values.extend([
            rms.map(f64::from),
            cycles
                .as_ref()
                .map(|cycles| cycles.period as f64 * secs_per_sample),
            cycles.as_ref().map(|cycles| cycles.duty as f64),
        ]);
        rows.push((trace.channel, values));
    }
    rows
}

/// How often the measurements change: more often than this they can not be
/// read.
pub const READOUT_INTERVAL: Duration = Duration::from_millis(333);

/// The values of one row of measurements, of the trace with this channel
/// number.
pub type Row = (usize, Vec<Option<f64>>);

/// The measurements as they are shown: the mean of those of the captures
/// since they were shown last, as a scope or a multimeter does it.
#[derive(Default)]
pub struct Readout {
    /// The sum of each value of each row and of how many captures had it.
    sums: Vec<(usize, Vec<(f64, u32)>)>,
    shown: Vec<Row>,
    shown_at: Option<Instant>,
}

impl Readout {
    /// Forgets what was added and shown: the next values are shown at once.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Adds the values of a capture.
    pub fn add(&mut self, rows: Vec<Row>) {
        let same_rows = self.sums.len() == rows.len()
            && self
                .sums
                .iter()
                .zip(&rows)
                .all(|((a, sums), (b, values))| a == b && sums.len() == values.len());
        if !same_rows {
            self.sums = rows
                .iter()
                .map(|(row, values)| (*row, vec![(0.0, 0); values.len()]))
                .collect();
        }
        for ((_, sums), (_, values)) in self.sums.iter_mut().zip(rows) {
            for (sum, value) in sums.iter_mut().zip(values) {
                if let Some(value) = value {
                    sum.0 += value;
                    sum.1 += 1;
                }
            }
        }
    }

    /// Shows the mean of what was added if it is time to. Returns how long
    /// it is until then if something waits to be shown.
    pub fn update(&mut self, now: Instant) -> Option<Duration> {
        if self.sums.is_empty() {
            return None;
        }
        if let Some(since) = self.shown_at.map(|at| now.saturating_duration_since(at))
            && since < READOUT_INTERVAL
        {
            return Some(READOUT_INTERVAL - since);
        }
        self.shown = self
            .sums
            .drain(..)
            .map(|(row, sums)| {
                let means = sums
                    .into_iter()
                    .map(|(sum, count)| (count > 0).then(|| sum / count as f64))
                    .collect();
                (row, means)
            })
            .collect();
        self.shown_at = Some(now);
        None
    }

    /// The values of a row as they are shown, if there is one.
    pub fn row(&self, row: usize) -> Option<&[Option<f64>]> {
        self.shown
            .iter()
            .find(|(of, _)| *of == row)
            .map(|(_, values)| values.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, tolerance: f32) -> bool {
        (a - b).abs() <= tolerance
    }

    #[test]
    fn sine() {
        let samples: Vec<f32> = (0..600)
            .map(|i| 2.0 * (i as f32 * std::f32::consts::TAU / 83.7 + 1.0).sin() + 0.5)
            .collect();
        let cycles = cycles(&samples).unwrap();
        assert!(close(cycles.period, 83.7, 0.05), "{cycles:?}");
        assert!(close(cycles.duty, 0.5, 0.01), "{cycles:?}");
        let rms = rms(&samples, Some(&cycles), |v| v - 0.5).unwrap();
        assert!(close(rms, 2.0 / 2f32.sqrt(), 0.01), "{rms}");
    }

    #[test]
    fn square_with_noise() {
        // 50 samples per period, about a quarter of it high, quantized like the
        // device does, with a glitch around the middle on every edge.
        let samples: Vec<f32> = (0..600)
            .map(|i| {
                let phase = (i + 7) % 50;
                let level = match phase {
                    0 => 1.0,
                    1 => 0.92,
                    2 => 1.04,
                    3..=12 => 2.0,
                    _ => 0.0,
                };
                let noise = if i % 3 == 0 { 0.04 } else { -0.04 };
                ((level + noise) * 25.0_f32).round() / 25.0
            })
            .collect();
        let cycles = cycles(&samples).unwrap();
        assert!(close(cycles.period, 50.0, 0.1), "{cycles:?}");
        // The edge itself takes three of the samples.
        assert!((0.20..=0.26).contains(&cycles.duty), "{cycles:?}");
    }

    #[test]
    fn rms_of_whole_periods() {
        // Two periods of four samples from sample 2 on, crossings on samples.
        let samples = [9.0, 9.0, 0.0, 1.0, 0.0, -1.0, 0.0, 1.0, 0.0, -1.0, 0.0, 9.0];
        let cycles = Cycles {
            period: 4.0,
            duty: 0.5,
            first: 2.0,
            last: 10.0,
        };
        let rms = rms(&samples, Some(&cycles), |v| v).unwrap();
        assert!(close(rms, 0.5f32.sqrt(), 1e-6), "{rms}");
    }

    fn trace(channel: usize, divs: Vec<f32>, per_div: f32) -> Trace {
        Trace {
            channel,
            whole: divs.clone(),
            divs,
            per_div,
            start_div: 0.0,
            curve: Vec::new(),
            curve_step: 0,
            clipped: false,
        }
    }

    /// 600 samples of a square 2 divisions high from 0 up, 50 samples a
    /// period, half of it high.
    fn square() -> Vec<f32> {
        (0..600)
            .map(|i| if i % 50 < 25 { 2.0 } else { 0.0 })
            .collect()
    }

    #[test]
    fn rows_in_volts_and_seconds() {
        // Zero a division up, 0.5 V a division at a 10x probe: ±0.5 V.
        let volts = |_| Volts {
            offset_div: 1.0,
            per_div: 0.5,
        };
        // 1 ms a division, 100 samples a division: 10 µs a sample.
        let rows = rows(&[trace(2, square(), 100.0)], volts, 1e-3, None);
        assert_eq!(rows.len(), 1);
        let (channel, values) = &rows[0];
        assert_eq!(*channel, 2);
        let value = |at: usize| values[at].unwrap();
        assert!((value(PP) - 1.0).abs() < 1e-9);
        assert!(value(MEAN).abs() < 1e-9);
        assert!((value(MIN) + 0.5).abs() < 1e-9);
        assert!((value(MAX) - 0.5).abs() < 1e-9);
        assert!((value(RMS) - 0.5).abs() < 1e-6);
        assert!((value(PERIOD) - 500e-6).abs() < 1e-9, "{}", value(PERIOD));
        assert!((value(DUTY) - 0.5).abs() < 0.01);

        // At 5 ns a division the device has a sample every 4 ns: 1.25 a
        // division.
        let fast = super::rows(&[trace(1, square(), 1.25)], volts, 5e-9, None);
        let period = fast[0].1[PERIOD].unwrap();
        assert!((period - 200e-9).abs() < 1e-15, "{period}");
    }

    #[test]
    fn rows_of_math() {
        let math = Math {
            trace: trace(MATH_CHANNEL, square(), 100.0),
            per_div: 3.0,
            unit: "V²",
        };
        let volts = |_| Volts {
            offset_div: 0.0,
            per_div: 1.0,
        };
        let rows = rows(&[], volts, 1e-3, Some(&math));
        assert_eq!(rows.len(), 1);
        let (channel, values) = &rows[0];
        assert_eq!(*channel, MATH_CHANNEL);
        // Its zero is in the middle of the screen; no RMS, period or duty.
        assert_eq!(values.len(), 4);
        assert_eq!(values[PP], Some(6.0));
        assert_eq!(values[MAX], Some(6.0));
        assert_eq!(values[MIN], Some(0.0));
    }

    #[test]
    fn nothing_to_measure() {
        // Flat, noise only.
        let flat: Vec<f32> = (0..600).map(|i| (i % 2) as f32 * 0.04).collect();
        assert_eq!(cycles(&flat), None);
        // Less than a period.
        let part: Vec<f32> = (0..600).map(|i| (i as f32 / 400.0).sin()).collect();
        assert_eq!(cycles(&part), None);
        assert_eq!(cycles(&[]), None);
        assert_eq!(rms(&[], None, |v| v), None);
    }

    #[test]
    fn readout_shows_the_mean_of_an_interval() {
        let start = Instant::now();
        let mut readout = Readout::default();
        // The first is shown at once.
        readout.add(vec![(1, vec![Some(1.0), None])]);
        assert_eq!(readout.update(start), None);
        assert_eq!(readout.row(1), Some(&[Some(1.0), None][..]));
        assert_eq!(readout.row(2), None);

        // The next wait until it is time, and are shown as their mean; a
        // value that only some had is the mean of those.
        readout.add(vec![(1, vec![Some(2.0), None])]);
        readout.add(vec![(1, vec![Some(4.0), Some(3.0)])]);
        let soon = start + READOUT_INTERVAL / 3;
        assert_eq!(
            readout.update(soon),
            Some(READOUT_INTERVAL - READOUT_INTERVAL / 3)
        );
        assert_eq!(readout.row(1), Some(&[Some(1.0), None][..]));
        assert_eq!(readout.update(start + READOUT_INTERVAL), None);
        assert_eq!(readout.row(1), Some(&[Some(3.0), Some(3.0)][..]));

        // Nothing waits: the values stay.
        assert_eq!(readout.update(start + READOUT_INTERVAL * 5), None);
        assert_eq!(readout.row(1), Some(&[Some(3.0), Some(3.0)][..]));

        // After a clear, at once again.
        readout.clear();
        assert_eq!(readout.row(1), None);
        readout.add(vec![(2, vec![Some(5.0)])]);
        assert_eq!(readout.update(start + READOUT_INTERVAL * 5), None);
        assert_eq!(readout.row(2), Some(&[Some(5.0)][..]));
    }
}
