#![no_main]

use libfuzzer_sys::fuzz_target;

use laravel_rust_embed_core::{IpClassifier, is_http, match_path};

fuzz_target!(|data: &[u8]| {
    if data.len() > 4096 {
        return;
    }
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = IpClassifier::is_public(s);
        let _ = IpClassifier::canonical(s);
        let _ = IpClassifier::equals(s, "127.0.0.1");
        let _ = is_http(s);
        let _ = match_path("/*/*/blob/*", s);
    }
});
