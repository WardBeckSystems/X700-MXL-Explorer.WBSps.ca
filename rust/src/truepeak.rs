// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! True peak (decibels true peak), ITU-R (International Telecommunication Union, Radiocommunication sector) BS.1770-4
//! Annex 2: 4× oversampling with the standard's 48-tap polyphase interpolator (4 phases × 12 taps); the true peak of a
//! sample is the largest magnitude of the four phases and of the sample itself.
//!
//! Why: XTM (Ward-Beck XTM console) issue #116 (DSP (Digital Signal Processing) audit 1.1). Delivery rules limit true
//! peak, not sample peak; the sample peak under-reads inter-sample overs by up to about 3 decibels. The twin of the
//! XTM's `assembly/core/truePeak.ts` and `src/audio/engine/true-peak.ts`: the three read alike (the same table, the
//! same test).

/// The 48 coefficients of BS.1770-4 Annex 2: `COEFFICIENTS[phase][tap]` (tap `tap` multiplies the sample `tap` back).
pub const COEFFICIENTS: [[f64; 12]; 4] = [
    [
        0.0017089843750,
        0.0109863281250,
        -0.0196533203125,
        0.0332031250000,
        -0.0594482421875,
        0.1373291015625,
        0.9721679687500,
        -0.1022949218750,
        0.0476074218750,
        -0.0266113281250,
        0.0148925781250,
        -0.0083007812500,
    ],
    [
        -0.0291748046875,
        0.0292968750000,
        -0.0517578125000,
        0.0891113281250,
        -0.1665039062500,
        0.4650878906250,
        0.7797851562500,
        -0.2003173828125,
        0.1015625000000,
        -0.0582275390625,
        0.0330810546875,
        -0.0189208984375,
    ],
    [
        -0.0189208984375,
        0.0330810546875,
        -0.0582275390625,
        0.1015625000000,
        -0.2003173828125,
        0.7797851562500,
        0.4650878906250,
        -0.1665039062500,
        0.0891113281250,
        -0.0517578125000,
        0.0292968750000,
        -0.0291748046875,
    ],
    [
        -0.0083007812500,
        0.0148925781250,
        -0.0266113281250,
        0.0476074218750,
        -0.1022949218750,
        0.9721679687500,
        0.1373291015625,
        -0.0594482421875,
        0.0332031250000,
        -0.0196533203125,
        0.0109863281250,
        0.0017089843750,
    ],
];

/// The interpolator of one channel: the last 12 samples, written twice so a window is always contiguous.
///
/// Why: each channel keeps its history from block to block, so an over across a block edge is found.
#[derive(Clone, Debug, Default)]
pub struct TruePeak {
    history: [f64; 24],
    position: usize,
}

impl TruePeak {
    /// A cleared interpolator. Why: a new flow starts from silence.
    pub fn new() -> TruePeak {
        TruePeak::default()
    }

    /// Pushes one sample and gives its true peak magnitude (linear). Why: the step for each sample of every meter.
    #[inline]
    pub fn step(&mut self, sample: f32) -> f32 {
        let sample = sample as f64;
        let position = self.position;
        self.history[position] = sample;
        self.history[position + 12] = sample;
        let mut largest = sample.abs();
        for phase in &COEFFICIENTS {
            let mut interpolated = 0.0;
            for (tap, coefficient) in phase.iter().enumerate() {
                interpolated += coefficient * self.history[position + 12 - tap];
            }
            largest = largest.max(interpolated.abs());
        }
        self.position = if position == 11 { 0 } else { position + 1 };
        largest as f32
    }

    /// The largest true peak of `samples` (linear). Why: a block's one value for the bars.
    pub fn block(&mut self, samples: &[f32]) -> f32 {
        samples.iter().fold(0f32, |largest, &sample| largest.max(self.step(sample)))
    }
}

/// Decibels true peak of a linear true peak; None at silence. Why: JSON (JavaScript Object Notation) has no −∞; the
/// face shows a dash.
pub fn decibels_true_peak(true_peak: f32) -> Option<f64> {
    (true_peak > 0.0).then(|| 20.0 * (true_peak as f64).log10())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The done-when of #116: √2 sin(πn/2 + π/4) has samples at ±1.0 (0 dBFS) and its crest between them at +3.01
    /// decibels.
    #[test]
    fn quarter_rate_sine_at_45_degrees_reads_plus_3_decibels_true_peak() {
        let samples: Vec<f32> = (0..4800)
            .map(|sample_index| {
                (2f64.sqrt()
                    * (std::f64::consts::FRAC_PI_2 * sample_index as f64 + std::f64::consts::FRAC_PI_4).sin())
                    as f32
            })
            .collect();
        let sample = samples.iter().fold(0f32, |largest, value| largest.max(value.abs()));
        let mut meter = TruePeak::new();
        meter.block(&samples[..1024]);
        let true_peak = decibels_true_peak(meter.block(&samples[1024..])).unwrap();
        assert!(
            (20.0 * (sample as f64).log10()).abs() <= 0.1,
            "sample peak {sample}"
        );
        assert!((true_peak - 3.0).abs() <= 0.1, "true peak {true_peak}");
    }

    /// In band the true peak is the sample peak: 997 hertz at −6 dBFS reads −6 decibels true peak.
    #[test]
    fn in_band_sine_reads_its_peak() {
        let amplitude = 10f64.powf(-6.0 / 20.0);
        let samples: Vec<f32> = (0..4800)
            .map(|sample_index| (amplitude * (2.0 * std::f64::consts::PI * 997.0 * sample_index as f64 / 48_000.0).sin()) as f32)
            .collect();
        let true_peak = decibels_true_peak(TruePeak::new().block(&samples)).unwrap();
        assert!((true_peak + 6.0).abs() <= 0.1, "{true_peak}");
    }

    /// Phases 0 and 3, 1 and 2 mirror each other (a linear-phase interpolator).
    #[test]
    fn the_table_mirrors() {
        for tap in 0..12 {
            assert_eq!(COEFFICIENTS[0][tap], COEFFICIENTS[3][11 - tap]);
            assert_eq!(COEFFICIENTS[1][tap], COEFFICIENTS[2][11 - tap]);
        }
    }

    /// An over across a block edge is found: the history carries over.
    #[test]
    fn blocks_of_one_read_as_one_block() {
        let samples: Vec<f32> = (0..999).map(|sample_index| ((sample_index as f32) * 1.7).sin() * 0.9).collect();
        let whole = TruePeak::new().block(&samples);
        let mut meter = TruePeak::new();
        let pieces = samples.chunks(7).fold(0f32, |largest, chunk| largest.max(meter.block(chunk)));
        assert_eq!(whole, pieces);
    }
}
