#![no_main]
use libfuzzer_sys::fuzz_target;
use squawk_core::text::{PipelineConfig, ProcessContext, chunk_text, process};

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let cfg = PipelineConfig::default();
        for code_mode in [false, true] {
            let out = process(text, &cfg, &ProcessContext { code_mode, app: None });
            assert!(out.text.len() <= text.len() * 8 + 64);
        }
        assert_eq!(chunk_text(text, 16).concat(), text);
    }
});
