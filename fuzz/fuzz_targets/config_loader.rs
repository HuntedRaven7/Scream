#![no_main]
use libfuzzer_sys::fuzz_target;
use squawk_core::config::migrate_and_parse;

fuzz_target!(|data: &[u8]| {
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(data) {
        let _ = migrate_and_parse(value);
    }
});
