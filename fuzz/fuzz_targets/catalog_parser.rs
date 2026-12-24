#![no_main]
use libfuzzer_sys::fuzz_target;
use squawk_models::catalog::Catalog;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = Catalog::from_toml(text);
    }
});
