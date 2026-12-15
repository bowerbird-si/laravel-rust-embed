# Testing

Use `testing::fake()` in Laravel tests or a synthetic `HttpClient` in core tests so link-preview tests stay fast and never hit the network.

## Laravel testing fake

In tests running with `APP_ENV=testing`, call `testing::fake().await?` inside `app.scope(...)` to intercept `EmbedClient::get` and `EmbedClient::get_multi`:

```rust
use laravel::Application;
use laravel_rust_embed::{BlockReason, EmbedClient, EmbedServiceProvider, testing};

async fn preview_with_fake() -> laravel::Result<()> {
    let app = Application::configure()
        .with_env("APP_ENV", "testing")
        .with_providers(|providers| {
            providers.add(EmbedServiceProvider::new());
        })
        .create();
    app.boot().await?;

    app.scope(|| async {
        let fake = testing::fake().await?;
        fake.stub_html(
            "https://example.com/post",
            r#"<head><meta property="og:title" content="Stubbed Post"></head>"#,
        )
        .stub_blocked("http://127.0.0.1/admin", BlockReason::NonPublicAddress);

        let client = laravel::resolve::<EmbedClient>().await?;
        let meta = client.get("https://example.com/post").await.unwrap();
        assert_eq!(meta.title.as_deref(), Some("Stubbed Post"));

        let blocked = client.get("http://127.0.0.1/admin").await.unwrap_err();
        assert_eq!(blocked.block_reason(), Some(BlockReason::NonPublicAddress));

        fake.assert_fetched("https://example.com/post")
            .assert_fetched_times(2);

        testing::restore().await?;
        Ok(())
    })
    .await
}
```

### Available stubbing and assertion methods

| Method | Behaviour |
| --- | --- |
| `fake.stub(url, metadata)` | Return an exact `Metadata` struct for `url` |
| `fake.stub_html(url, html)` | Parse `html` through the real extractor and return its `Metadata` |
| `fake.stub_default_html(html)` | Fallback HTML used for any URL without a specific stub |
| `fake.stub_blocked(url, reason)` | Return `EmbedError::Blocked` with `reason` |
| `fake.stub_network_error(url, msg)` | Return `EmbedError::Network` with `msg` |
| `fake.fetched()` | Return all requested URLs in order |
| `fake.assert_fetched(url)` | Panic unless `url` was requested |
| `fake.assert_fetched_times(n)` | Panic unless exactly `n` requests were recorded |
| `fake.assert_nothing_fetched()` | Panic unless zero requests were recorded |
| `testing::restore().await?` | Remove the fake and restore the real client |

### Environment guard

`testing::fake()` returns an error whenever `APP_ENV` is not `testing`. A test helper cannot accidentally bypass SSRF-safe live fetching in staging or production.

## Core crate offline testing

For framework-free code or custom adapters that make follow-up oEmbed / API calls, implement the `HttpClient` trait or inject a `FnResolver` into `SafeHttpClient`:

```rust
use std::collections::HashMap;
use std::sync::Arc;

use laravel_rust_embed_core::{
    Crawler, Embed, EmbedError, ExtractorFactory, HttpClient, HttpRequest, HttpResponse,
};

struct MapHttpClient {
    responses: HashMap<String, HttpResponse>,
}

impl HttpClient for MapHttpClient {
    fn send<'a>(
        &'a self,
        request: HttpRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<HttpResponse, EmbedError>> + Send + 'a>> {
        Box::pin(async move {
            self.responses
                .get(&request.url)
                .cloned()
                .ok_or_else(|| EmbedError::Network {
                    message: format!("unmocked URL: {}", request.url),
                    code: 6,
                })
        })
    }
}

async fn test_oembed_offline() -> Result<(), EmbedError> {
    let mut responses = HashMap::new();
    responses.insert(
        "https://example.com/watch".to_owned(),
        HttpResponse::html(
            br#"<head>
                <link rel="alternate" type="application/json+oembed" href="https://example.com/oembed.json">
            </head>"#
                .to_vec(),
        ),
    );
    responses.insert(
        "https://example.com/oembed.json".to_owned(),
        HttpResponse::json(br#"{"type":"video","title":"Offline Video"}"#.to_vec()),
    );

    let crawler = Crawler::new(Arc::new(MapHttpClient { responses }));
    let info = Embed::with_parts(crawler, ExtractorFactory::new())
        .get("https://example.com/watch")
        .await?;
    assert_eq!(info.title(), Some("Offline Video"));
    Ok(())
}
```

When testing SSRF or redirect policy end-to-end against a local test server, install a custom resolver via `UrlPolicy::default().allow_private_networks().with_resolver(...)` inside that test and pass it to `SafeHttpClient::new`.
