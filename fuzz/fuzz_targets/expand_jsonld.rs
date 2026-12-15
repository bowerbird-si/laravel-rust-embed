#![no_main]

use libfuzzer_sys::fuzz_target;

use laravel_rust_embed_core::JsonLdExpander;

fuzz_target!(|data: &[u8]| {
    if data.len() > 64 * 1024 {
        return;
    }
    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(data) {
        let _ = JsonLdExpander::expand(&val);
    }
});
