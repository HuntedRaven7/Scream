#![no_main]
use libfuzzer_sys::fuzz_target;
use squawk_core::audio::Resampler;

fuzz_target!(|data: &[u8]| {
    if let Ok(mut r) = Resampler::new(48_000, 16_000, 480) {
        let samples: Vec<f32> = data.chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        let out = r.process(&samples).unwrap_or_default();
        assert!(out.iter().all(|s| s.is_finite()));
    }
});
