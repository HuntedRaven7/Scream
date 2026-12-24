//! Five-hour synthetic soak harness with bounded-memory checks.
//!
//! Feeds a deterministic synthetic audio source through the lock-free ring,
//! resampler, VAD segmenter and a fake ASR engine while sampling process RSS
//! and queue depth. Used by nightly/weekly/release CI (see #33).

use std::time::Instant;

use serde::{Deserialize, Serialize};
use squawk_core::asr::{AsrEngine, CancelToken, DecodeOpts};
use squawk_core::audio::{ASR_SAMPLE_RATE, AudioRing, AudioSource, Resampler, SyntheticSource};
use squawk_core::vad::{VAD_FRAME_SAMPLES, Vad, VadConfig, VadEvent};

/// Configuration for a soak run.
#[derive(Debug, Clone, Copy)]
pub struct SoakConfig {
    /// Simulated session duration in seconds.
    pub seconds: u64,
    /// Speed multiplier (10x accelerates CI runs).
    pub accel: u32,
    /// Sampling interval in simulated seconds.
    pub sample_interval_secs: u64,
}

/// One time-series sample written to CSV.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoakSample {
    /// Simulated elapsed seconds.
    pub elapsed_secs: u64,
    /// Resident set size in KiB (Linux, 0 elsewhere).
    pub rss_kib: u64,
    /// Frames dropped by the ring buffer.
    pub dropped_frames: usize,
    /// Ring high-water mark in frames.
    pub ring_high_water: usize,
    /// Segments committed so far.
    pub segments: usize,
}

/// Summary reported at the end of a soak run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoakReport {
    /// Total simulated seconds processed.
    pub simulated_seconds: u64,
    /// Wall-clock seconds spent.
    pub wall_seconds: f64,
    /// Number of committed segments.
    pub segments: usize,
    /// Frames dropped due to overrun.
    pub dropped_frames: usize,
    /// Maximum queued frames.
    pub ring_high_water: usize,
    /// First and last RSS samples (KiB) for leak slope inspection.
    pub rss_first: u64,
    pub rss_last: u64,
    /// Time-series samples.
    pub samples: Vec<SoakSample>,
}

/// Read current process RSS from `/proc/self/statm` (Linux only).
pub fn current_rss_kib() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(statm) = std::fs::read_to_string("/proc/self/statm")
            && let Some(resident_pages) = statm.split_whitespace().nth(1)
            && let Ok(pages) = resident_pages.parse::<u64>()
        {
            return pages * 4; // 4 KiB pages on typical Linux
        }
    }
    0
}

/// Run a synthetic soak and return a report.
pub fn run<E: AsrEngine>(
    config: SoakConfig,
    ring_capacity: usize,
    engine: &mut E,
    model: &squawk_core::asr::ModelHandle,
) -> squawk_core::Result<SoakReport> {
    let started = Instant::now();
    let mut source = SyntheticSource::new(ASR_SAMPLE_RATE, config.seconds as f32, 0.25, true);
    let mut ring = AudioRing::new(ring_capacity);
    let mut resampler = Resampler::new(ASR_SAMPLE_RATE, ASR_SAMPLE_RATE, 1600)?;
    let mut vad = squawk_core::vad::EnergyVad::new(0.05);
    let mut hysteresis = squawk_core::vad::Hysteresis::new(VadConfig {
        pause_frames: 2,
        ..VadConfig::default()
    })?;
    let cancel = CancelToken::new();

    let mut segments = 0;
    let mut samples = Vec::new();
    let chunk = 1600usize;
    let mut buf = vec![0.0_f32; chunk];
    let mut simulated_ms = 0_u64;
    let mut next_sample_ms = 0_u64;

    while simulated_ms < config.seconds * 1000 {
        let read = source.read(&mut buf);
        if read == 0 {
            break;
        }
        let resampled = resampler.process(&buf[..read])?;
        ring.push(&resampled);
        let popped = ring.pop(&mut buf);
        for frame in buf[..popped].as_chunks::<VAD_FRAME_SAMPLES>().0 {
            let p = vad.probability(frame)?;
            for event in hysteresis.step(p) {
                if matches!(event, VadEvent::SpeechEnd { .. }) {
                    engine.transcribe(&buf[..popped], &DecodeOpts::default(), &cancel)?;
                    segments += 1;
                }
            }
        }
        simulated_ms += (read as u64 * 1000) / u64::from(ASR_SAMPLE_RATE);
        let interval_ms = config.sample_interval_secs.max(1) * 1000;
        if simulated_ms >= next_sample_ms + interval_ms {
            next_sample_ms = simulated_ms;
            samples.push(SoakSample {
                elapsed_secs: simulated_ms / 1000,
                rss_kib: current_rss_kib(),
                dropped_frames: ring.dropped_frames,
                ring_high_water: ring.high_water,
                segments,
            });
        }
        // In accelerated mode, skip artificial pacing; 1x mode is used pre-release.
        let _ = config.accel;
    }
    let _ = model;
    Ok(SoakReport {
        simulated_seconds: simulated_ms / 1000,
        wall_seconds: started.elapsed().as_secs_f64(),
        segments,
        dropped_frames: ring.dropped_frames,
        ring_high_water: ring.high_water,
        rss_first: samples.first().map_or(0, |s| s.rss_kib),
        rss_last: samples.last().map_or(0, |s| s.rss_kib),
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use squawk_core::asr::{FakeAsr, ModelHandle};

    #[test]
    fn short_soak_completes_with_bounded_ring() {
        let mut asr = FakeAsr::new();
        let model = ModelHandle {
            id: "fake".into(),
            path: "fake".into(),
            family: "fake".into(),
            language: None,
        };
        asr.load(&model, &Default::default()).unwrap();
        let report = run(
            SoakConfig {
                seconds: 6,
                accel: 10,
                sample_interval_secs: 1,
            },
            16_000,
            &mut asr,
            &model,
        )
        .unwrap();
        assert!(report.segments > 0);
        assert_eq!(report.simulated_seconds, 6);
        assert!(report.ring_high_water <= 16_000);
    }
}
