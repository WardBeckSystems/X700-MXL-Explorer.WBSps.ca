// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Loudness to ITU-R BS.1770 (International Telecommunication Union, Radiocommunication sector, recommendation
//! BS.1770): the K-weighting filter, momentary (400 milliseconds) and short-term (3 seconds) loudness, in LUFS
//! (Loudness Units relative to Full Scale).
//!
//! * The K-weighting is two biquads: a high shelf (+4 decibels above about 1.5 kilohertz) and a high pass (about 38
//!   hertz). The coefficients come from the analogue prototypes, so the filter is correct at each sample rate (the
//!   values in BS.1770 are for 48 kilohertz only).
//! * The weighted mean square goes into 100 millisecond blocks. Momentary loudness is the mean of the last 4 blocks,
//!   short-term loudness the mean of the last 30 blocks. Momentary and short-term loudness have no gate.
//! * Channel weights: 1.0 for each channel. For a 6-channel flow (left, right, centre, LFE (Low Frequency Effects),
//!   left surround, right surround), the LFE (index 3) has weight 0 and the surrounds (index 4, 5) have weight 1.41
//!   (BS.1770 table 3).
//!
//! Why a separate file: the meters (meter.rs) feed it from the WBS (Ward-Beck Systems) ring and from GStreamer alike,
//! and its tests need no flow.

use std::collections::VecDeque;

/// Short-term window in 100 millisecond blocks. Why: BS.1770 / EBU (European Broadcasting Union) R 128 short-term
/// loudness is 3 seconds.
pub const SHORT_BLOCKS: usize = 30;
/// Momentary window in 100 millisecond blocks. Why: momentary loudness is 400 milliseconds.
pub const MOMENTARY_BLOCKS: usize = 4;

/// One biquad, direct form II transposed, in f64.
///
/// Why: the K-weighting is two of them in series; f64 keeps the 38 hertz high pass stable at high sample rates.
#[derive(Clone, Copy, Debug, Default)]
pub struct Biquad {
    feedforward_0: f64,
    feedforward_1: f64,
    feedforward_2: f64,
    feedback_1: f64,
    feedback_2: f64,
    state_1: f64,
    state_2: f64,
}

impl Biquad {
    /// Filters one sample. Why: the meter filters each sample of each channel.
    #[inline]
    pub fn run(&mut self, input: f64) -> f64 {
        let output = self.feedforward_0 * input + self.state_1;
        self.state_1 = self.feedforward_1 * input - self.feedback_1 * output + self.state_2;
        self.state_2 = self.feedforward_2 * input - self.feedback_2 * output;
        output
    }
}

/// The two K-weighting stages for sample rate `sample_rate` (hertz).
///
/// Why: BS.1770 gives the coefficients at 48 kilohertz only. These come from the same analogue shelf and high pass
/// (corner frequency, quality and gain as fitted to the 48 kilohertz values), so 44.1 kilohertz and 96 kilohertz flows
/// read the same as 48 kilohertz flows.
pub fn weighting_filters(sample_rate: f64) -> [Biquad; 2] {
    // Stage 1: the head's high shelf.
    let (corner_frequency, gain_decibels, quality) = (1_681.974_450_955_533, 3.999_843_853_973_347, 0.707_175_236_955_419_6);
    let warped = (std::f64::consts::PI * corner_frequency / sample_rate).tan();
    let high_gain = 10f64.powf(gain_decibels / 20.0);
    let band_gain = high_gain.powf(0.499_666_774_154_541_6);
    let normalizer = 1.0 + warped / quality + warped * warped;
    let shelf = Biquad {
        feedforward_0: (high_gain + band_gain * warped / quality + warped * warped) / normalizer,
        feedforward_1: 2.0 * (warped * warped - high_gain) / normalizer,
        feedforward_2: (high_gain - band_gain * warped / quality + warped * warped) / normalizer,
        feedback_1: 2.0 * (warped * warped - 1.0) / normalizer,
        feedback_2: (1.0 - warped / quality + warped * warped) / normalizer,
        ..Default::default()
    };
    // Stage 2: the RLB (revised low-frequency B-curve) high pass.
    let (corner_frequency, quality) = (38.135_470_876_024_44, 0.500_327_037_323_877_3);
    let warped = (std::f64::consts::PI * corner_frequency / sample_rate).tan();
    let normalizer = 1.0 + warped / quality + warped * warped;
    let high_pass = Biquad {
        feedforward_0: 1.0,
        feedforward_1: -2.0,
        feedforward_2: 1.0,
        feedback_1: 2.0 * (warped * warped - 1.0) / normalizer,
        feedback_2: (1.0 - warped / quality + warped * warped) / normalizer,
        ..Default::default()
    };
    [shelf, high_pass]
}

/// The weight of each channel of a flow `channels` wide.
///
/// Why: BS.1770 leaves out the LFE and gives the surround channels +1.5 decibels. Only a 6-channel flow is taken as
/// 5.1 (left, right, centre, LFE, left surround, right surround); every other width is weighted 1.0.
pub fn weights(channels: usize) -> Vec<f64> {
    if channels == 6 {
        vec![1.0, 1.0, 1.0, 0.0, 1.41, 1.41]
    } else {
        vec![1.0; channels]
    }
}

/// Loudness in LUFS of a weighted mean square. Why: BS.1770 equation 2 (−0.691 decibels puts 997 hertz at 0 decibels).
pub fn lufs(mean_square: f64) -> f64 {
    if mean_square > 0.0 {
        -0.691 + 10.0 * mean_square.log10()
    } else {
        f64::NEG_INFINITY
    }
}

/// A BS.1770 loudness meter for one flow.
///
/// Why: the FLOW module shows the flow's momentary and short-term loudness and five minutes of both.
pub struct Loudness {
    filters: Vec<[Biquad; 2]>,
    weights: Vec<f64>,
    block_length: usize,
    accumulated: f64,
    accumulated_samples: usize,
    /// Weighted mean square of each 100 millisecond block, newest last (at most SHORT_BLOCKS).
    blocks: VecDeque<f64>,
    /// Sample peak of each channel since the last `take_peaks`.
    peaks: Vec<f32>,
    /// True peak interpolator and true peak of each channel since the last `take_true_peaks` (XTM (Ward-Beck XTM console) issue 116).
    true_peak_meters: Vec<crate::truepeak::TruePeak>,
    true_peaks: Vec<f32>,
}

impl Loudness {
    /// Makes a meter for `channels` channels at `rate` hertz.
    ///
    /// Why: each flow has its own width and rate, and the filters hold state for each channel.
    pub fn new(rate: f64, channels: usize) -> Loudness {
        let rate = if rate > 0.0 { rate } else { 48000.0 };
        Loudness {
            filters: vec![weighting_filters(rate); channels],
            weights: weights(channels),
            block_length: ((rate / 10.0).round() as usize).max(1),
            accumulated: 0.0,
            accumulated_samples: 0,
            blocks: VecDeque::with_capacity(SHORT_BLOCKS + 1),
            peaks: vec![0.0; channels],
            true_peak_meters: vec![crate::truepeak::TruePeak::new(); channels],
            true_peaks: vec![0.0; channels],
        }
    }

    /// Feeds planar samples (one slice for each channel, all the same length).
    ///
    /// Why: the ring reader gives planar samples; the GStreamer reader de-interleaves into planar first.
    pub fn feed(&mut self, planar: &[Vec<f32>]) {
        let sample_count = planar.iter().map(Vec::len).min().unwrap_or(0);
        let channel_count = planar.len().min(self.filters.len());
        for sample_index in 0..sample_count {
            let mut sum = 0.0;
            for channel in 0..channel_count {
                let sample = planar[channel][sample_index];
                let magnitude = sample.abs();
                if magnitude > self.peaks[channel] {
                    self.peaks[channel] = magnitude;
                }
                let true_peak = self.true_peak_meters[channel].step(sample);
                if true_peak > self.true_peaks[channel] {
                    self.true_peaks[channel] = true_peak;
                }
                let weight = self.weights[channel];
                if weight == 0.0 {
                    continue;
                }
                let [shelf, high_pass] = &mut self.filters[channel];
                let weighted = high_pass.run(shelf.run(sample as f64));
                sum += weight * weighted * weighted;
            }
            self.accumulated += sum;
            self.accumulated_samples += 1;
            if self.accumulated_samples == self.block_length {
                self.blocks.push_back(self.accumulated / self.block_length as f64);
                if self.blocks.len() > SHORT_BLOCKS {
                    self.blocks.pop_front();
                }
                self.accumulated = 0.0;
                self.accumulated_samples = 0;
            }
        }
    }

    /// Loudness of the mean of the last `block_count` blocks; None until `block_count` blocks are full.
    ///
    /// Why: a window that is not yet full would read low; the face shows a dash instead.
    fn window(&self, block_count: usize) -> Option<f64> {
        (self.blocks.len() >= block_count).then(|| lufs(self.blocks.iter().rev().take(block_count).sum::<f64>() / block_count as f64))
    }

    /// Momentary loudness (400 milliseconds) in LUFS. Why: the FLOW module's M.
    pub fn momentary(&self) -> Option<f64> {
        self.window(MOMENTARY_BLOCKS)
    }

    /// Short-term loudness (3 seconds) in LUFS. Why: the FLOW module's S.
    pub fn short_term(&self) -> Option<f64> {
        self.window(SHORT_BLOCKS)
    }

    /// The sample peak of each channel since the last call, and a new start.
    ///
    /// Why: the FLOW module's peak bars show each 200 millisecond interval's highest sample.
    pub fn take_peaks(&mut self) -> Vec<f32> {
        let peaks = self.peaks.clone();
        self.peaks.iter_mut().for_each(|peak| *peak = 0.0);
        peaks
    }

    /// The true peak (BS.1770-4 Annex 2, 4× oversampled) of each channel since the last call, and a new start.
    ///
    /// Why: XTM#116: the FLOW module's bars can show decibels true peak beside the sample peak.
    pub fn take_true_peaks(&mut self) -> Vec<f32> {
        let true_peaks = self.true_peaks.clone();
        self.true_peaks.iter_mut().for_each(|true_peak| *true_peak = 0.0);
        true_peaks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `seconds` seconds of a sine of `frequency` hertz and `amplitude` on channel `on` of `channels` channels at
    /// `sample_rate`.
    fn sine(sample_rate: f64, frequency: f64, amplitude: f64, seconds: f64, channels: usize, on: usize) -> Vec<Vec<f32>> {
        let sample_count = (sample_rate * seconds) as usize;
        (0..channels)
            .map(|channel| {
                (0..sample_count)
                    .map(|sample_index| {
                        if channel == on {
                            (amplitude * (2.0 * std::f64::consts::PI * frequency * sample_index as f64 / sample_rate).sin()) as f32
                        } else {
                            0.0
                        }
                    })
                    .collect()
            })
            .collect()
    }

    // A sine of peak A has a mean square of A²/2. The K-weighting adds about +0.69 decibels at 997 hertz, and the
    // −0.691 decibels of equation 2 takes it away. So a 0 dBFS 997 hertz sine on one channel reads −3.01 LUFS
    // (BS.1770's own check), and a −20 dBFS sine (peak 0.1) reads −20 − 3.01 = −23.01 LUFS.
    #[test]
    fn full_scale_997_hertz_reads_minus_3_01() {
        for sample_rate in [44100.0, 48000.0, 96000.0] {
            let mut loudness = Loudness::new(sample_rate, 1);
            loudness.feed(&sine(sample_rate, 997.0, 1.0, 4.0, 1, 0));
            let momentary = loudness.momentary().unwrap();
            let short_term = loudness.short_term().unwrap();
            assert!((momentary + 3.01).abs() < 0.05, "{sample_rate}: M {momentary}");
            assert!((short_term + 3.01).abs() < 0.05, "{sample_rate}: S {short_term}");
        }
    }

    #[test]
    fn minus_20_dbfs_1_khz_reads_minus_23() {
        let mut loudness = Loudness::new(48000.0, 2);
        loudness.feed(&sine(48000.0, 1000.0, 0.1, 3.5, 2, 0));
        let momentary = loudness.momentary().unwrap();
        assert!((momentary + 23.01).abs() < 0.05, "M {momentary}");
        let peaks = loudness.take_peaks();
        assert!((peaks[0] - 0.1).abs() < 1e-4 && peaks[1] == 0.0);
        assert_eq!(loudness.take_peaks(), vec![0.0, 0.0]);
    }

    #[test]
    fn windows_fill_before_they_read() {
        let mut loudness = Loudness::new(48000.0, 1);
        loudness.feed(&sine(48000.0, 1000.0, 0.1, 0.3, 1, 0));
        assert!(loudness.momentary().is_none());
        loudness.feed(&sine(48000.0, 1000.0, 0.1, 0.2, 1, 0));
        assert!(loudness.momentary().is_some());
        assert!(loudness.short_term().is_none());
    }

    #[test]
    fn lfe_is_left_out_and_surrounds_weigh_more() {
        let mut loudness = Loudness::new(48000.0, 6);
        loudness.feed(&sine(48000.0, 1000.0, 0.5, 1.0, 6, 3));
        assert_eq!(loudness.momentary(), Some(f64::NEG_INFINITY));
        let mut front = Loudness::new(48000.0, 6);
        front.feed(&sine(48000.0, 1000.0, 0.1, 1.0, 6, 0));
        let mut rear = Loudness::new(48000.0, 6);
        rear.feed(&sine(48000.0, 1000.0, 0.1, 1.0, 6, 4));
        let difference = rear.momentary().unwrap() - front.momentary().unwrap();
        assert!((difference - 10.0 * 1.41f64.log10()).abs() < 0.01, "{difference}");
    }
}
