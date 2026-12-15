//! Framework-free core crate for [`laravel-rust-embed`](https://github.com/bowerbird-si/laravel-rust-embed),
//! a Rust port of [`embed/embed`](https://github.com/php-embed/Embed) v4.8.1.
//!
//! Extracts link-preview and rich embed metadata from OpenGraph, Twitter Cards, oEmbed (JSON and
//! XML), JSON-LD / Schema.org, HTML `<meta>` and `<link>` tags, and 24 provider adapters, using an
//! SSRF-safe HTTP client by default.
//!
//! Community package, not affiliated with Laravel.
//!
//! # Security defaults
//!
//! - [`UrlPolicy`] blocks non-`http`/`https` schemes, userinfo, backslashes, control characters,
//!   port `0`, zoned IPv6 literals, and all non-public IPv4/IPv6 ranges (including embedded IPv4
//!   and alternative `inet_aton` spellings).
//! - [`SafeHttpClient`] resolves DNS once per hop, pins TCP connections to validated IP addresses,
//!   re-validates every redirect hop up to `max_redirs`, strips credentials cross-origin, enforces
//!   connect/total timeouts and response byte caps, and aborts binary bodies immediately.
//! - [`JsonLdExpander`] never performs network or filesystem I/O and recognizes only the bundled
//!   `schema.org` vocabulary, with bounded nesting depth and node counts.
//! - XML oEmbed parsing rejects inline DTD entity subsets and never expands external entities.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod adapters;
pub mod detectors;
pub mod document;
pub mod embed_code;
pub mod error;
pub mod extractor;
pub mod helpers;
pub mod http;
pub mod ip;
pub mod jsonld;
pub mod metas;
pub mod oembed;
mod oembed_providers;
pub mod policy;

pub use adapters::CustomAdapter;
pub use detectors::{CMS_BLOGSPOT, CMS_MEDIAWIKI, CMS_OPENNEMAS, CMS_WORDPRESS, Metadata};
pub use document::{Document, QueryResult};
pub use embed_code::EmbedCode;
pub use error::{BlockReason, EmbedError};
pub use extractor::{CustomDetector, Embed, Extractor, ExtractorFactory, Settings};
pub use helpers::{
    HtmlAttr, clean, clean_path, get_directory, html, is_empty_value, is_http, match_path, parse_time,
    resolve_path, resolve_uri,
};
pub use http::{
    Crawler, DEFAULT_CONNECT_TIMEOUT, DEFAULT_MAX_REDIRS, DEFAULT_MAX_RESPONSE_BYTES, DEFAULT_TIMEOUT,
    DEFAULT_USER_AGENT, HttpClient, HttpClientConfig, HttpRequest, HttpResponse, MAX_REDIRS_CAP,
    SafeHttpClient, is_binary_content_type,
};
pub use ip::IpClassifier;
pub use jsonld::{JsonLdError, JsonLdExpander, LinkedData, MAX_JSONLD_DEPTH, MAX_JSONLD_NODES};
pub use metas::Metas;
pub use oembed::{OEmbed, detect_endpoint_from_providers, parse_oembed_json, parse_oembed_xml};
pub use policy::{DnsResolver, FnResolver, SystemDnsResolver, UrlPolicy, ValidatedTarget};
