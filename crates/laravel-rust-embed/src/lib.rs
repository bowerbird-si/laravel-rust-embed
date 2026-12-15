//! Rust port of embed/embed: link-preview and metadata extraction: OpenGraph, Twitter Cards, oEmbed, JSON-LD, HTML meta, icons, and provider adapters.
//!
//! Upstream: <https://github.com/php-embed/Embed>
//!
//! ```
//! assert_eq!(laravel_rust_embed::version(), env!("CARGO_PKG_VERSION"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// The version of this crate.
///
/// ```
/// assert!(!laravel_rust_embed::version().is_empty());
/// ```
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}
