#![no_main]

use libfuzzer_sys::fuzz_target;

use laravel_rust_embed_core::parse_oembed_xml;

fuzz_target!(|data: &[u8]| {
    if data.len() > 64 * 1024 {
        return;
    }
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = parse_oembed_xml(s);
    }
});
