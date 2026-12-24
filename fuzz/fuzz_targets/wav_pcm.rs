#![no_main]
use libfuzzer_sys::fuzz_target;
use squawk_core::audio::{AudioSource, WavFileSource};

fuzz_target!(|data: &[u8]| {
    if let Ok(mut src) = WavFileSource::from_bytes(data) {
        let mut buf = [0.0_f32; 1024];
        loop {
            let n = src.read(&mut buf);
            if n == 0 { break; }
            assert!(buf[..n].iter().all(|s| s.is_finite() && (*s).abs() <= 1.0));
        }
    }
});
