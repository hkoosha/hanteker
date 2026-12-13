//! What is computed from the captured traces: the math trace and the
//! spectrum.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use crate::screen::{MATH_CHANNEL, Trace};

/// A signal no larger than this, in divisions around its mean, is taken for
/// the noise of the input: two steps of a sample.
const ALIAS_NOISE_DIVS: f32 = 0.08;
/// Up to how much a sample of a signal that is not sampled too slowly has
/// to do with the next one: the correlation of the two. A sine of a sixth
/// of the sample rate has this much, a slower one more.
const ALIAS_CORRELATION: f32 = 0.5;

/// Whether samples look like those of a signal that is too fast for the
/// rate they were taken at: each has little to do with the one beside it,
/// and they are more than noise.
///
/// The device takes every so-manieth sample for a slow time base and does
/// not filter before. What the signal has above half of the sample rate
/// comes out as something slower then, at any frequency below that half. A
/// stream of bits far faster than the samples is a band from its low level
/// to its high one, and its spectrum is flat. That can not be told for
/// sure from the samples: a signal a little below half of the sample rate
/// looks the same, and is not drawn well either.
pub fn looks_aliased(samples: &[f32]) -> bool {
    if samples.len() < 2 {
        return false;
    }
    let mean = samples.iter().sum::<f32>() / samples.len() as f32;
    let power: f32 = samples.iter().map(|v| (v - mean) * (v - mean)).sum();
    if (power / samples.len() as f32).sqrt() < ALIAS_NOISE_DIVS {
        return false;
    }
    let beside: f32 = samples
        .windows(2)
        .map(|pair| (pair[0] - mean) * (pair[1] - mean))
        .sum();
    beside / power < ALIAS_CORRELATION
}

/// What the math trace is made of the two channels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MathOp {
    Off,
    Add,
    Sub,
    SubReverse,
    Mul,
}

impl MathOp {
    pub const ALL: [MathOp; 5] = [
        MathOp::Off,
        MathOp::Add,
        MathOp::Sub,
        MathOp::SubReverse,
        MathOp::Mul,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MathOp::Off => "Off",
            MathOp::Add => "CH1 + CH2",
            MathOp::Sub => "CH1 − CH2",
            MathOp::SubReverse => "CH2 − CH1",
            MathOp::Mul => "CH1 × CH2",
        }
    }

    /// The unit of the result of two voltages.
    pub fn unit(self) -> &'static str {
        match self {
            MathOp::Mul => "V²",
            _ => "V",
        }
    }

    fn apply(self, ch1: f32, ch2: f32) -> f32 {
        match self {
            MathOp::Off => 0.0,
            MathOp::Add => ch1 + ch2,
            MathOp::Sub => ch1 - ch2,
            MathOp::SubReverse => ch2 - ch1,
            MathOp::Mul => ch1 * ch2,
        }
    }
}

/// How the samples of a channel become volts.
#[derive(Clone, Copy)]
pub struct Volts {
    /// Where zero volts is, in divisions from the centre of the screen.
    pub offset_div: f32,
    pub per_div: f32,
}

pub struct Math {
    /// As the traces of the channels, but with zero at the centre of the
    /// screen and with `per_div` of `unit` to the division.
    pub trace: Trace,
    pub per_div: f32,
    pub unit: &'static str,
}

/// The math trace of the traces of both channels. It is drawn at the larger
/// of their scales, or at the product of their scales if it is one.
pub fn math(op: MathOp, traces: [(&Trace, Volts); 2]) -> Option<Math> {
    let [(ch1, volts1), (ch2, volts2)] = traces;
    if op == MathOp::Off || ch1.divs.len() != ch2.divs.len() {
        return None;
    }
    let per_div = match op {
        MathOp::Mul => volts1.per_div * volts2.per_div,
        _ => volts1.per_div.max(volts2.per_div),
    };
    let combine = |ch1: &[f32], ch2: &[f32]| -> Vec<f32> {
        ch1.iter()
            .zip(ch2)
            .map(|(a, b)| {
                op.apply(
                    (a - volts1.offset_div) * volts1.per_div,
                    (b - volts2.offset_div) * volts2.per_div,
                ) / per_div
            })
            .collect()
    };
    Some(Math {
        trace: Trace {
            channel: MATH_CHANNEL,
            divs: combine(&ch1.divs, &ch2.divs),
            per_div: ch1.per_div,
            start_div: ch1.start_div,
            // Right for sums and differences. The curve of a product has
            // more to it than that of its factors, but not that it shows.
            curve: combine(&ch1.curve, &ch2.curve),
            curve_step: ch1.curve_step,
            whole: combine(&ch1.whole, &ch2.whole),
            clipped: ch1.clipped || ch2.clipped,
        },
        per_div,
        unit: op.unit(),
    })
}

#[derive(Clone)]
pub struct Spectrum {
    /// The level at each frequency, from zero up in steps of `step` Hz: in
    /// dB of the RMS value of a sine of that frequency, 0 dB being 1.
    pub db: Vec<f32>,
    pub step: f64,
    /// Frequency in Hz and level of the highest peak.
    pub peak: Option<(f64, f32)>,
}

/// Levels below this are not told apart, in dB.
const FLOOR_DB: f32 = -200.0;

/// The spectrum of `samples` taken `rate` times a second, up to half of
/// that rate. Their mean is taken off before, so there is nothing at zero.
///
/// The samples are weighted with a Hann window, which keeps a frequency that
/// does not fit the capture a whole number of times from smearing all over
/// the spectrum.
pub fn spectrum(samples: &[f32], rate: f64) -> Option<Spectrum> {
    let count = samples.len();
    if count < 8 || rate <= 0.0 {
        return None;
    }
    let transform = Transform::of(count);
    let window = &transform.window;
    // The mean as the window weighs it: the plain one is off where the
    // capture does not hold whole periods, and what it is off by would show
    // as a level at zero.
    let mean = samples
        .iter()
        .zip(window)
        .map(|(&value, weight)| value as f64 * weight)
        .sum::<f64>()
        / window.iter().sum::<f64>();
    let weighted: Vec<f64> = samples
        .iter()
        .zip(window)
        .map(|(&value, weight)| (value as f64 - mean) * weight)
        .collect();
    // The window sums up to half the count: this makes a sine of amplitude
    // one come out as one, and the square root of a half is its RMS value.
    let scale = 2.0 / (0.5 * count as f64) * std::f64::consts::FRAC_1_SQRT_2;

    let db: Vec<f32> = transform
        .squares(&weighted)
        .into_iter()
        .enumerate()
        .map(|(bin, square)| {
            // At half the rate, when the count is even, there is no mirror
            // of the frequency to make up for, and what the samples hold of
            // it, every second one up and down, is as high as its RMS value.
            let scale = if 2 * bin == count {
                1.0 / (0.5 * count as f64)
            } else {
                scale
            };
            let rms = square.sqrt() * scale;
            (20.0 * rms.log10()).max(FLOOR_DB as f64) as f32
        })
        .collect();

    let step = rate / count as f64;
    let peak = peak_of(&db, step);
    Some(Spectrum { db, step, peak })
}

/// What the transform of so many samples needs whatever the samples are.
///
/// A capture is of 1200 samples, which is no power of two: one frequency
/// at a time that was half as many steps as their number squared, some
/// seven hundred thousand, with each capture. The fast transform takes a power of
/// two, so the transform of the samples is made of two of those, of as
/// many values as a power of two at least twice the samples, by the way of
/// Bluestein: `nk` is `(n² + k² - (k - n)²) / 2`, which makes the turns
/// of the samples by `nk` a sum over the differences `k - n`, and that is
/// what the fast transform does in one go.
struct Transform {
    count: usize,
    /// The Hann window.
    window: Vec<f64>,
    /// How many values the fast transforms are of: `count` itself if it is
    /// a power of two.
    size: usize,
    /// For [`fft`] of `size` values: the cosine and the sine of what each
    /// step of it turns its values by, a half turn backwards in as many
    /// parts as the step has values to the half. The parts of the step of
    /// one first, then of two, of four and so on, each next to the other.
    turns: Vec<(f64, f64)>,
    /// Unless `count` is a power of two: the cosine and the sine of a half
    /// turn times `n² / count`, for each sample `n`.
    chirp: Vec<(f64, f64)>,
    /// And the transform of the chirp turned the other way, for the
    /// differences from `1 - count` to `count - 1`, those below zero at the
    /// end: the real and the imaginary parts.
    filter: (Vec<f64>, Vec<f64>),
}

impl Transform {
    /// The one for `count` samples. Kept for the next spectrum, which is
    /// mostly of as many samples.
    fn of(count: usize) -> Rc<Self> {
        thread_local! {
            static LAST: RefCell<Option<Rc<Transform>>> = const { RefCell::new(None) };
        }
        LAST.with_borrow_mut(|last| match last {
            Some(transform) if transform.count == count => transform.clone(),
            _ => last.insert(Rc::new(Self::new(count))).clone(),
        })
    }

    fn new(count: usize) -> Self {
        let turn = std::f64::consts::TAU / count as f64;
        let window = (0..count)
            .map(|i| 0.5 - 0.5 * (i as f64 * turn).cos())
            .collect();
        let size = if count.is_power_of_two() {
            count
        } else {
            (2 * count - 1).next_power_of_two()
        };
        let turns = (0..size.trailing_zeros())
            .map(|step| 1usize << step)
            .flat_map(|half| {
                (0..half).map(move |part| {
                    let angle = -std::f64::consts::PI * part as f64 / half as f64;
                    let (sin, cos) = angle.sin_cos();
                    (cos, sin)
                })
            })
            .collect();
        let mut transform = Self {
            count,
            window,
            size,
            turns,
            chirp: Vec::new(),
            filter: (Vec::new(), Vec::new()),
        };
        if size == count {
            return transform;
        }
        // n² is taken by what it is over whole turns, 2 · count half turns:
        // the sine of a large angle is not as exact.
        transform.chirp = (0..count as u64)
            .map(|n| {
                let halves = (n * n) % (2 * count as u64);
                let (sin, cos) = (std::f64::consts::PI * halves as f64 / count as f64).sin_cos();
                (cos, sin)
            })
            .collect();
        let (mut re, mut im) = (vec![0.0; size], vec![0.0; size]);
        for (n, &(cos, sin)) in transform.chirp.iter().enumerate() {
            re[n] = cos;
            im[n] = sin;
            if n > 0 {
                re[size - n] = cos;
                im[size - n] = sin;
            }
        }
        fft(&mut re, &mut im, &transform.turns);
        transform.filter = (re, im);
        transform
    }

    /// The squares of the magnitudes of the transform of `values`, as many
    /// as `count`, at each frequency from zero to half of the rate.
    fn squares(&self, values: &[f64]) -> Vec<f64> {
        debug_assert_eq!(values.len(), self.count);
        let bins = self.count / 2 + 1;
        let (mut re, mut im) = (vec![0.0; self.size], vec![0.0; self.size]);
        if self.chirp.is_empty() {
            re.copy_from_slice(values);
            fft(&mut re, &mut im, &self.turns);
            return re
                .iter()
                .zip(&im)
                .take(bins)
                .map(|(re, im)| re * re + im * im)
                .collect();
        }
        // The values turned by the chirp backwards.
        for ((re, im), (&value, &(cos, sin))) in re
            .iter_mut()
            .zip(&mut im)
            .zip(values.iter().zip(&self.chirp))
        {
            *re = value * cos;
            *im = -value * sin;
        }
        fft(&mut re, &mut im, &self.turns);
        // Times the filter, and the transform back: that is the transform
        // forwards of what is turned the other way, turned back. The turn
        // by the chirp, of each frequency, that would follow changes no
        // magnitude, and is left out.
        let (filter_re, filter_im) = &self.filter;
        for ((re, im), (&f_re, &f_im)) in re
            .iter_mut()
            .zip(&mut im)
            .zip(filter_re.iter().zip(filter_im))
        {
            let product = (*re * f_re - *im * f_im, *re * f_im + *im * f_re);
            *re = product.0;
            *im = -product.1;
        }
        fft(&mut re, &mut im, &self.turns);
        let size = self.size as f64;
        re.iter()
            .zip(&im)
            .take(bins)
            .map(|(re, im)| (re * re + im * im) / (size * size))
            .collect()
    }
}

/// The fast Fourier transform of as many values as a power of two, in
/// place. `turns` are what the values are turned by, as [`Transform`] has
/// them.
fn fft(re: &mut [f64], im: &mut [f64], turns: &[(f64, f64)]) {
    let count = re.len();
    debug_assert!(count.is_power_of_two() && im.len() == count);
    debug_assert!(count < 2 || turns.len() == count - 1);
    if count < 2 {
        return;
    }
    // Each value to the place its index has with its bits in reverse.
    let bits = count.trailing_zeros();
    for idx in 0..count {
        let other = idx.reverse_bits() >> (usize::BITS - bits);
        if other > idx {
            re.swap(idx, other);
            im.swap(idx, other);
        }
    }
    // The first step turns nothing: a sum and a difference of each two.
    // On its own, as half of all the pieces there are to go through are
    // those of this step, each a loop of one.
    for values in [&mut *re, &mut *im] {
        for [a, b] in values.as_chunks_mut::<2>().0 {
            (*a, *b) = (*a + *b, *a - *b);
        }
    }
    let mut half = 2;
    while half < count {
        // From the table, not each from the one before by a product: that
        // has every step wait for the last.
        let turns = &turns[half - 1..2 * half - 1];
        for (re, im) in re
            .chunks_exact_mut(2 * half)
            .zip(im.chunks_exact_mut(2 * half))
        {
            let (a_re, b_re) = re.split_at_mut(half);
            let (a_im, b_im) = im.split_at_mut(half);
            let both = a_re.iter_mut().zip(a_im).zip(b_re.iter_mut().zip(b_im));
            for (((a_re, a_im), (b_re, b_im)), (w_re, w_im)) in both.zip(turns) {
                let turned_re = *b_re * w_re - *b_im * w_im;
                let turned_im = *b_re * w_im + *b_im * w_re;
                *b_re = *a_re - turned_re;
                *b_im = *a_im - turned_im;
                *a_re += turned_re;
                *a_im += turned_im;
            }
        }
        half *= 2;
    }
}

/// Frequency in Hz and level of the highest peak of levels `step` Hz apart.
fn peak_of(db: &[f32], step: f64) -> Option<(f64, f32)> {
    // The highest bin. A sine between two bins shows in both, lower than it
    // is: with a Hann window, the ratio of the two tells where between them
    // it is and how much it lost.
    (1..db.len().saturating_sub(1))
        .max_by(|&a, &b| db[a].total_cmp(&db[b]))
        .filter(|&bin| db[bin] > FLOOR_DB)
        .map(|bin| {
            let (left, top, right) = (db[bin - 1], db[bin], db[bin + 1]);
            let (next, towards) = if right > left {
                (right, 1.0)
            } else {
                (left, -1.0)
            };
            let ratio = 10f64.powf((next - top) as f64 / 20.0);
            let shift = ((2.0 * ratio - 1.0) / (ratio + 1.0)).clamp(0.0, 0.5);
            let angle = std::f64::consts::PI * shift;
            let lost = if shift > 1e-6 {
                angle / angle.sin() * (1.0 - shift * shift)
            } else {
                1.0
            };
            (
                (bin as f64 + towards * shift) * step,
                top + 20.0 * lost.log10() as f32,
            )
        })
}

/// The spectra of the last captures, to show their mean: what is in one
/// capture and not in the next, noise and what an edge that falls between
/// two samples makes of a signal, evens out.
#[derive(Default)]
pub struct SpectrumAverage {
    /// The squares of the RMS values of each spectrum, the oldest first.
    powers: VecDeque<Vec<f32>>,
    step: f64,
}

impl SpectrumAverage {
    pub fn clear(&mut self) {
        self.powers.clear();
    }

    /// How many spectra the mean is of.
    pub fn count(&self) -> usize {
        self.powers.len()
    }

    /// Takes one more spectrum and keeps no more than the last `most`. One
    /// of other frequencies than those before starts the mean anew.
    pub fn add(&mut self, spectrum: &Spectrum, most: usize) {
        let same = self
            .powers
            .back()
            .is_some_and(|last| last.len() == spectrum.db.len() && self.step == spectrum.step);
        if !same {
            self.powers.clear();
        }
        self.step = spectrum.step;
        self.powers.push_back(
            spectrum
                .db
                .iter()
                .map(|&db| 10f32.powf(db / 10.0))
                .collect(),
        );
        while self.powers.len() > most.max(1) {
            self.powers.pop_front();
        }
    }

    /// The mean of what was taken: of the powers, as the levels are of RMS
    /// values.
    pub fn spectrum(&self) -> Option<Spectrum> {
        let bins = self.powers.back()?.len();
        let db: Vec<f32> = (0..bins)
            .map(|bin| {
                let power: f32 = self.powers.iter().map(|powers| powers[bin]).sum::<f32>()
                    / self.powers.len() as f32;
                (10.0 * power.log10()).max(FLOOR_DB)
            })
            .collect();
        let peak = peak_of(&db, self.step);
        Some(Spectrum {
            db,
            step: self.step,
            peak,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(channel: usize, divs: Vec<f32>) -> Trace {
        Trace {
            channel,
            whole: divs.clone(),
            divs,
            per_div: 100.0,
            start_div: 0.0,
            curve: Vec::new(),
            curve_step: 0,
            clipped: false,
        }
    }

    #[test]
    fn math_ops() {
        let ch1 = trace(1, vec![1.0, 2.0, -1.0]);
        let ch2 = trace(2, vec![0.0, 1.0, 3.0]);
        // 2 V, 4 V and -2 V against 0.5 V, 1 V and 2 V.
        let volts = [
            Volts {
                offset_div: 0.0,
                per_div: 2.0,
            },
            Volts {
                offset_div: -1.0,
                per_div: 0.5,
            },
        ];
        let of = |op| math(op, [(&ch1, volts[0]), (&ch2, volts[1])]).unwrap();

        let sum = of(MathOp::Add);
        assert_eq!(sum.per_div, 2.0);
        assert_eq!(sum.trace.divs, vec![1.25, 2.5, 0.0]);
        assert_eq!(sum.trace.whole, sum.trace.divs);
        assert_eq!(of(MathOp::Sub).trace.divs, vec![0.75, 1.5, -2.0]);
        assert_eq!(of(MathOp::SubReverse).trace.divs, vec![-0.75, -1.5, 2.0]);
        let product = of(MathOp::Mul);
        assert_eq!((product.per_div, product.unit), (1.0, "V²"));
        assert_eq!(product.trace.divs, vec![1.0, 4.0, -4.0]);

        assert!(math(MathOp::Off, [(&ch1, volts[0]), (&ch2, volts[1])]).is_none());
        let short = trace(2, vec![0.0]);
        assert!(math(MathOp::Add, [(&ch1, volts[0]), (&short, volts[1])]).is_none());
    }

    #[test]
    fn spectrum_of_sine() {
        // 2 V of amplitude on 1 V, 60.3 Hz, sampled a thousand times a
        // second: between two of the steps of 0.83 Hz.
        let samples: Vec<f32> = (0..1200)
            .map(|i| 1.0 + 2.0 * (i as f32 * std::f32::consts::TAU * 60.3 / 1000.0).sin())
            .collect();
        let spectrum = spectrum(&samples, 1000.0).unwrap();
        assert_eq!(spectrum.db.len(), 601);
        assert!((spectrum.step - 1000.0 / 1200.0).abs() < 1e-9);

        let (frequency, level) = spectrum.peak.unwrap();
        assert!((frequency - 60.3).abs() < 0.01, "{frequency}");
        // 1.41 V RMS is 3 dB.
        assert!((level - 3.01).abs() < 0.02, "{level}");
        // Nothing of the 1 V, and little far off the sine.
        assert!(spectrum.db[0] < -60.0);
        assert!(spectrum.db[300] < -60.0);
    }

    #[test]
    fn transform_as_one_frequency_at_a_time() {
        // Of a power of two, by the fast transform alone, and of other
        // counts, by the way of Bluestein: the same as the plain sum.
        for count in [8, 9, 64, 100, 1024, 1199, 1200, 3000] {
            let values: Vec<f64> = (0..count)
                .map(|i| ((i * 7919) % 101) as f64 / 50.0 - 1.0)
                .collect();
            let squares = Transform::new(count).squares(&values);
            assert_eq!(squares.len(), count / 2 + 1);
            let largest = squares.iter().copied().fold(0.0, f64::max);
            for (bin, &square) in squares.iter().enumerate() {
                let (mut re, mut im) = (0.0, 0.0);
                for (n, &value) in values.iter().enumerate() {
                    let angle = std::f64::consts::TAU * ((n * bin) % count) as f64 / count as f64;
                    re += value * angle.cos();
                    im -= value * angle.sin();
                }
                let plain = re * re + im * im;
                assert!(
                    (square - plain).abs() <= 1e-9 * largest,
                    "{count} {bin}: {square} {plain}"
                );
            }
        }
    }

    #[test]
    fn spectrum_at_half_the_rate() {
        // Up and down by 1 V from one sample to the next: 1 V RMS.
        let samples: Vec<f32> = (0..1200)
            .map(|i| if i % 2 == 0 { 1.0 } else { -1.0 })
            .collect();
        let spectrum = spectrum(&samples, 1000.0).unwrap();
        assert!(spectrum.db[600].abs() < 0.01, "{}", spectrum.db[600]);
        // An odd count has no frequency at half the rate.
        let odd = super::spectrum(&samples[1..], 1000.0).unwrap();
        assert_eq!(odd.db.len(), 600);
    }

    #[test]
    fn spectrum_average() {
        let sine = |amplitude: f32| -> Vec<f32> {
            (0..1200)
                .map(|i| amplitude * (i as f32 * std::f32::consts::TAU * 60.0 / 1000.0).sin())
                .collect()
        };
        let mut average = SpectrumAverage::default();
        assert!(average.spectrum().is_none());

        // 1 V and 7 V of amplitude: the mean of their powers is that of 5 V.
        average.add(&spectrum(&sine(1.0), 1000.0).unwrap(), 4);
        average.add(&spectrum(&sine(7.0), 1000.0).unwrap(), 4);
        assert_eq!(average.count(), 2);
        let mean = average.spectrum().unwrap();
        let (frequency, level) = mean.peak.unwrap();
        assert!((frequency - 60.0).abs() < 0.01, "{frequency}");
        let five = 20.0 * (5.0 * std::f32::consts::FRAC_1_SQRT_2).log10();
        assert!((level - five).abs() < 0.02, "{level}");

        // No more than the last ones are kept.
        for _ in 0..4 {
            average.add(&spectrum(&sine(1.0), 1000.0).unwrap(), 4);
        }
        assert_eq!(average.count(), 4);
        let (_, level) = average.spectrum().unwrap().peak.unwrap();
        assert!((level + 3.01).abs() < 0.02, "{level}");

        // Other frequencies: nothing of what was before stays.
        average.add(&spectrum(&sine(1.0), 2000.0).unwrap(), 4);
        assert_eq!(average.count(), 1);
        average.clear();
        assert!(average.spectrum().is_none());
    }

    #[test]
    fn aliased() {
        let sine = |period: f32, amplitude: f32| -> Vec<f32> {
            (0..1200)
                .map(|i| amplitude * (i as f32 * std::f32::consts::TAU / period).sin())
                .collect()
        };
        // Bits far faster than the samples: each sample is of another bit.
        let bits: Vec<f32> = (0..1200u32)
            .map(|i| {
                if i.wrapping_mul(2654435761) >> 31 == 0 {
                    -1.0
                } else {
                    1.0
                }
            })
            .collect();
        assert!(looks_aliased(&bits));
        // Three samples a period, and two.
        assert!(looks_aliased(&sine(3.0, 2.0)));
        assert!(looks_aliased(&sine(2.1, 2.0)));

        assert!(!looks_aliased(&sine(80.0, 2.0)));
        assert!(!looks_aliased(&sine(8.0, 2.0)));
        // A square of 100 samples, with its edges.
        let square: Vec<f32> = (0..1200)
            .map(|i| if i / 50 % 2 == 0 { -1.5 } else { 1.5 })
            .collect();
        assert!(!looks_aliased(&square));
        // The noise of an input with nothing on it: a step up, a step down.
        let noise: Vec<f32> = bits.iter().map(|bit| bit * 0.02).collect();
        assert!(!looks_aliased(&noise));
        assert!(!looks_aliased(&[0.0; 1200]));
        assert!(!looks_aliased(&[]));
    }

    #[test]
    fn spectrum_of_nothing() {
        assert!(spectrum(&[0.0; 4], 1000.0).is_none());
        let flat = spectrum(&[1.0; 100], 1000.0).unwrap();
        assert!(flat.peak.is_none());
    }
}
