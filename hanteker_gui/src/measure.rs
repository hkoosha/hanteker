//! Measurements taken from captured samples. The device does not hand out
//! the ones it shows on its own screen.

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
    let above: f32 = rising
        .windows(2)
        .filter_map(|pair| {
            let fall = falling.iter().find(|&&f| f > pair[0] && f < pair[1])?;
            Some(fall - pair[0])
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
        Some(cycles) => cycles.first.ceil() as usize..=cycles.last.floor() as usize,
        None => 0..=samples.len().checked_sub(1)?,
    };
    let part = samples.get(range)?;
    if part.is_empty() {
        return None;
    }
    let sum: f32 = part.iter().map(|&v| convert(v).powi(2)).sum();
    Some((sum / part.len() as f32).sqrt())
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
}
