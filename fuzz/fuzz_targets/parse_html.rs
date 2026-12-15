#![no_main]

use libfuzzer_sys::fuzz_target;
use url::Url;

use laravel_rust_embed_core::{Document, LinkedData, Metas, clean};

fuzz_target!(|data: &[u8]| {
    if data.len() > 256 * 1024 {
        return;
    }
    let Ok(base) = Url::parse("https://example.com/fuzz") else {
        return;
    };
    let doc = Document::from_bytes(data, Some("text/html; charset=utf-8"), base.clone());
    let metas = Metas::from_document(&doc, base.clone());
    let _ = metas.str(&["og:title", "description", "twitter:title"]);
    let _ = metas.url(&["og:image", "og:video"]);
    let ld = LinkedData::from_document(&doc, base);
    let _ = ld.str(&["description", "inLanguage"]);
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = clean(s, false);
        let _ = clean(s, true);
    }
});
