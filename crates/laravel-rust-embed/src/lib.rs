//! Rust port of [`embed/embed`](https://github.com/php-embed/Embed) v4.8.1 for
//! [Laravel for Rust](https://github.com/laravel/rust-framework): link-preview and metadata
//! extraction from OpenGraph, Twitter Cards, oEmbed, JSON-LD, HTML meta, and 24 provider
//! adapters, with SSRF-safe fetching by default. Community package, not affiliated with Laravel.
//!
//! # Quick start
//!
//! Register [`EmbedServiceProvider`] on your application and resolve [`EmbedClient`] from the
//! container:
//!
//! ```
//! use laravel::Application;
//! use laravel_rust_embed::EmbedServiceProvider;
//!
//! let _builder = Application::configure().with_providers(|providers| {
//!     providers.add(EmbedServiceProvider::new());
//! });
//! ```
//!
//! For framework-free usage, re-exported core types such as [`Embed`], [`UrlPolicy`], and
//! [`HttpResponse`] work directly without booting a Laravel application.
//!
//! # Security defaults
//!
//! Outbound fetches enforce [`UrlPolicy`] by default (blocking loopback, RFC 1918, CGNAT,
//! link-local, metadata, multicast, reserved, embedded IPv4, `inet_aton` non-public spellings,
//! and zoned IPv6 addresses), pin resolved IPs per hop against DNS rebinding, re-validate every
//! redirect hop up to `max_redirs`, strip credentials cross-origin, cap timeouts and response
//! sizes, and abort binary bodies immediately.
//!
//! **Important:** [`EmbedCode::html`] contains HTML returned by remote pages or oEmbed providers.
//! Sanitize or sandbox it before rendering into a web page.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod testing;

mod client;
mod config;
mod provider;

pub use client::EmbedClient;
pub use config::{ConfigError, EmbedConfig, parse_bool_flag};
pub use provider::EmbedServiceProvider;

pub use laravel_rust_embed_core::{
    BlockReason, CMS_BLOGSPOT, CMS_MEDIAWIKI, CMS_OPENNEMAS, CMS_WORDPRESS, Crawler, CustomAdapter,
    CustomDetector, DEFAULT_CONNECT_TIMEOUT, DEFAULT_MAX_REDIRS, DEFAULT_MAX_RESPONSE_BYTES, DEFAULT_TIMEOUT,
    DEFAULT_USER_AGENT, DnsResolver, Document, Embed, EmbedCode, EmbedError, Extractor, ExtractorFactory,
    FnResolver, HtmlAttr, HttpClient, HttpClientConfig, HttpRequest, HttpResponse, IpClassifier, JsonLdError,
    JsonLdExpander, LinkedData, MAX_JSONLD_DEPTH, MAX_JSONLD_NODES, MAX_REDIRS_CAP, Metadata, Metas, OEmbed,
    QueryResult, SafeHttpClient, Settings, SystemDnsResolver, UrlPolicy, ValidatedTarget, clean, clean_path,
    detect_endpoint_from_providers, get_directory, html, is_binary_content_type, is_empty_value, is_http,
    match_path, parse_oembed_json, parse_oembed_xml, parse_time, resolve_path, resolve_uri,
};

/// The version of this crate.
///
/// ```
/// assert!(!laravel_rust_embed::version().is_empty());
/// ```
#[must_use]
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
