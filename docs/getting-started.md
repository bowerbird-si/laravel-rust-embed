# Getting started

Install `laravel-rust-embed`, register `EmbedServiceProvider`, and extract link-preview metadata from a URL or HTML document.

## Requirements

- Rust 1.99 or newer (edition 2024)
- `laravel-rust` 0.3 (only required for the adapter crate; `laravel-rust-embed-core` has no framework dependency)

## Installation

For a Laravel for Rust application, add `laravel-rust-embed`:

```bash
cargo add --git https://github.com/bowerbird-si/laravel-rust-embed laravel-rust-embed
```

Or in `Cargo.toml`:

```toml
[dependencies]
laravel-rust-embed = { git = "https://github.com/bowerbird-si/laravel-rust-embed" }
```

If you only want the framework-free extractor and SSRF-safe client, depend on `laravel-rust-embed-core`:

```bash
cargo add --git https://github.com/bowerbird-si/laravel-rust-embed laravel-rust-embed-core
```

## Register the service provider

Add `EmbedServiceProvider` when configuring your Laravel for Rust application:

```rust
use laravel::Application;
use laravel_rust_embed::EmbedServiceProvider;

let app = Application::configure()
    .with_providers(|providers| {
        providers.add(EmbedServiceProvider::new());
    })
    .create();
```

At boot, `EmbedServiceProvider` loads the `embed` configuration section from `EMBED_*` environment variables, validates all limits and allowlists, and registers a shared `EmbedClient` singleton in the container. Invalid configuration fails fast during boot.

## Extract link previews in a route or service

Resolve `EmbedClient` from the container and call `get` for a URL or `extract_html` for an HTML document you already have:

```rust
use laravel_rust_embed::{EmbedClient, EmbedError, Metadata};

async fn preview_url(url: &str) -> laravel::Result<Result<Metadata, EmbedError>> {
    let client = laravel::resolve::<EmbedClient>().await?;
    Ok(client.get(url).await)
}
```

`Metadata` holds the extracted `title`, `description`, `url`, `image`, `icon`, `favicon`, `author_name`, `author_url`, `provider_name`, `provider_url`, `code` (`EmbedCode`), `feeds`, `keywords`, `languages`, `published_time`, `license`, `cms`, and `redirect`.

If you also want direct access to the parsed `Document`, `Metas`, `OEmbed`, or `LinkedData` helpers, call `client.get_extractor(url).await?` instead.

## Framework-free usage

`laravel-rust-embed-core` exposes `Embed`, `Crawler`, `SafeHttpClient`, `UrlPolicy`, and `HttpResponse` directly:

```rust
use laravel_rust_embed_core::{Embed, HttpResponse};

async fn preview_html() -> Result<(), laravel_rust_embed_core::EmbedError> {
    let html = r#"<!doctype html>
    <html lang="en">
      <head>
        <title>Fallback</title>
        <meta property="og:title" content="Example Article">
        <meta property="og:description" content="Extracted without a framework.">
        <meta property="og:image" content="/cover.jpg">
      </head>
      <body></body>
    </html>"#;

    let embed = Embed::new();
    let info = embed
        .extract_response(
            "https://example.com/articles/hello",
            HttpResponse::html(html.as_bytes().to_vec()),
        )
        .await?;

    println!("title: {:?}", info.title());
    println!("image: {:?}", info.image());
    Ok(())
}
```

## Next steps

- Tune timeouts, redirect limits, and host allowlists in [Configuration](configuration.md).
- See how detectors, oEmbed, JSON-LD, and provider adapters resolve fields in [Providers and extractors](providers-and-extractors.md).
- Write offline tests using `testing::fake()` in [Testing](testing.md).
