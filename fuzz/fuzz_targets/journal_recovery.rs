#![no_main]
use libfuzzer_sys::fuzz_target;
use squawk_core::journal::{decode_prefix, replay};

fuzz_target!(|data: &[u8]| {
    let (records, trailing) = decode_prefix(data);
    assert!(trailing <= data.len());
    let _ = replay(&records);
});
