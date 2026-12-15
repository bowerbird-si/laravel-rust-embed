# laravel-rust-embed

Rust port of [`embed/embed`](https://github.com/php-embed/Embed) v4.8.1: link-preview and metadata extraction from web pages for Laravel for Rust.

It extracts titles, descriptions, authors, images, favicons, feeds, publish dates, OpenGraph and Twitter Card metadata, JSON-LD / Schema.org graphs, oEmbed documents, and 24 provider-specific adapters, using an SSRF-safe HTTP client by default. It ships a framework-free core crate (`laravel-rust-embed-core`) alongside the Laravel for Rust adapter (`laravel-rust-embed`).

| If you want to… | Read |
| --- | --- |
| Install the package and extract your first link preview | [Getting started](getting-started.md) |
| Configure `EMBED_*` variables, SSRF policy, timeouts, and adapter settings | [Configuration](configuration.md) |
| Understand detectors, oEmbed, JSON-LD, and the 24 provider adapters | [Providers and extractors](providers-and-extractors.md) |
| Test link previews without touching the network | [Testing](testing.md) |
| Follow end-to-end recipes for routes, batch fetching, and custom adapters | [Cookbook](cookbook.md) |
| Map PHP `Embed` classes, settings, and properties to Rust | [Migrating from PHP](migrating-from-php.md) |
| Diagnose SSRF blocks, timeouts, size caps, or missing metadata | [Troubleshooting](troubleshooting.md) |
| Review trust boundaries, IP pinning, redirects, and HTML sanitization | [Security](security.md) |

See the [README](../README.md#differences-from-php) for deliberate differences from the PHP package.

Community package, not affiliated with Laravel.
