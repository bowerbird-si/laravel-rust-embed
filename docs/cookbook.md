# Cookbook

End-to-end recipes for link-preview routes, batch extraction, host allowlists, custom detectors, and framework-free extraction. Every recipe below is compiled and tested in CI.

## Recipe 1: Link-preview endpoint in a Laravel route

Register `EmbedServiceProvider`, validate the incoming URL with `#[laravel::input]`, resolve `EmbedClient`, and map `EmbedError` into safe HTTP status codes without leaking internal network details:

```rust
use laravel::container::Inject;
use laravel::http::{Json, Response};
use laravel::routing::Router;
use laravel::validation::Valid;
use laravel_rust_embed::{EmbedClient, EmbedError};
use serde::Serialize;

#[laravel::input]
#[validate(anyone)]
struct PreviewInput {
    #[validate(required)]
    url: String,
}

#[derive(Serialize)]
struct PreviewResponse {
    title: Option<String>,
    description: Option<String>,
    image: Option<String>,
    provider: String,
}

async fn preview_handler(
    client: Inject<EmbedClient>,
    Valid(input): Valid<PreviewInput>,
) -> Response {
    match client.get(&input.url).await {
        Ok(meta) => Response::new(Json(PreviewResponse {
            title: meta.title,
            description: meta.description,
            image: meta.image,
            provider: meta.provider_name,
        })),
        Err(EmbedError::InvalidUrl { .. } | EmbedError::Blocked { .. }) => {
            Response::new("URL is not allowed").with_status(422)
        }
        Err(_) => Response::new("Could not fetch link preview").with_status(502),
    }
}

fn routes(route: &mut Router) {
    route.post("/preview", preview_handler);
}
```

## Recipe 2: Fetch multiple link previews concurrently

Use `EmbedClient::get_multi` (or `Embed::get_multi` in core) to fetch a batch of URLs and preserve input order:

```rust
use laravel_rust_embed::{EmbedClient, EmbedError, Metadata};

async fn preview_batch(client: &EmbedClient, urls: &[&str]) -> Result<Vec<Metadata>, EmbedError> {
    client.get_multi(urls).await
}
```

When a testing fake is installed, `get_multi` serves every URL through the fake in the same order.

## Recipe 3: Restrict outbound ports and allow an internal wiki host

Lock outbound fetches to ports `80` and `443` while explicitly allowing one internal documentation host without opening all private networks:

```rust
use laravel_rust_embed_core::UrlPolicy;

fn corporate_wiki_policy() -> UrlPolicy {
    UrlPolicy::default()
        .with_allowed_ports(vec![80, 443])
        .with_allowed_hosts(vec!["wiki.internal.test"])
}
```

In a Laravel application, configure the same policy via `.env`:

```dotenv
EMBED_ALLOWED_PORTS=80,443
EMBED_ALLOWED_HOSTS=wiki.internal.test
```

## Recipe 4: Extract metadata from already-fetched HTML

When another service already fetched the HTML body, run the full detector pipeline (OpenGraph, Twitter Cards, JSON-LD, meta tags, favicons, CMS detection) without opening any network connection:

```rust
use laravel_rust_embed::{EmbedClient, EmbedError, Metadata};

async fn extract_cached_page(
    client: &EmbedClient,
    url: &str,
    html: &str,
) -> Result<Metadata, EmbedError> {
    client.extract_html(url, html).await
}
```

## Recipe 5: Add a custom named detector

Register a `CustomDetector` on `ExtractorFactory` and read its output from `Extractor::custom(...)`:

```rust
use std::sync::Arc;

use laravel_rust_embed_core::{
    Crawler, CustomDetector, Embed, EmbedError, Extractor, ExtractorFactory, HttpResponse,
};
use serde_json::Value;

struct DocsTitleDetector;

impl CustomDetector for DocsTitleDetector {
    fn detect(&self, extractor: &Extractor) -> Option<Value> {
        extractor
            .metas()
            .str(&["docs:title"])
            .or_else(|| extractor.title().map(str::to_owned))
            .map(Value::String)
    }
}

async fn extract_docs_page(url: &str, html: &str) -> Result<Option<String>, EmbedError> {
    let mut factory = ExtractorFactory::new();
    factory.add_detector("docs_title", Arc::new(DocsTitleDetector));
    let embed = Embed::with_parts(Crawler::default(), factory);
    let info = embed
        .extract_response(url, HttpResponse::html(html.as_bytes().to_vec()))
        .await?;
    Ok(info
        .custom("docs_title")
        .and_then(Value::as_str)
        .map(str::to_owned))
}
```

## Recipe 6: Configure Twitch parent domains

Pass provider-specific settings via `EmbedConfig` (`EMBED_TWITCH_PARENT`) or `Settings` so the Twitch adapter emits an iframe with the required `parent` parameter:

```rust
use laravel_rust_embed_core::{Embed, EmbedError, HttpResponse, Settings};
use serde_json::json;

async fn extract_twitch_embed(url: &str, html: &str) -> Result<Option<String>, EmbedError> {
    let settings = Settings::new().with("twitch:parent", json!("app.example.com"));
    let mut embed = Embed::new();
    embed.set_settings(settings);
    let info = embed
        .extract_response(url, HttpResponse::html(html.as_bytes().to_vec()))
        .await?;
    Ok(info.code().map(|c| c.html.clone()))
}
```
