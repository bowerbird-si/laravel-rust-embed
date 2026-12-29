# Migrating from PHP

Map PHP `embed/embed` v4 classes, properties, settings, and HTTP options to their Rust equivalents in `laravel-rust-embed`.

## Side-by-side example

PHP (`embed/embed` v4):

```php
use Embed\Embed;

$embed = new Embed();
$embed->setSettings([
    'twitch:parent' => 'app.example.com',
    'mastodon:iframe' => true,
]);

$info = $embed->get('https://example.com/articles/hello');

echo $info->title;
echo $info->description;
echo (string) $info->image;
echo $info->code?->html;
```

Rust (`laravel-rust-embed-core`):

```rust
use laravel_rust_embed_core::{Embed, EmbedError, Settings};
use serde_json::json;

async fn fetch_preview() -> Result<(), EmbedError> {
    let settings = Settings::new()
        .with("twitch:parent", json!("app.example.com"))
        .with("mastodon:iframe", json!(true));

    let mut embed = Embed::new();
    embed.set_settings(settings);
    let info = embed.get("https://example.com/articles/hello").await?;

    println!("{:?}", info.title());
    println!("{:?}", info.description());
    println!("{:?}", info.image());
    println!("{:?}", info.code().map(|c| &c.html));
    Ok(())
}
```

In a Laravel for Rust application, register `EmbedServiceProvider` and resolve `EmbedClient` from the container instead of constructing `Embed` manually.

## Type and API map

| PHP (`embed/embed` v4) | Rust (`laravel-rust-embed` / `laravel-rust-embed-core`) |
| --- | --- |
| `Embed\Embed` | `Embed` (core) or `EmbedClient` (Laravel singleton) |
| `$embed->get($url)` | `embed.get(url).await?` / `client.get(url).await?` |
| `$embed->getMulti(...$urls)` | `embed.get_multi(&urls).await?` / `client.get_multi(&urls).await?` |
| `$embed->setSettings([...])` | `embed.set_settings(settings)` or `EMBED_*` env vars |
| `Embed\Extractor` | `Extractor` (and owned `Metadata` snapshot) |
| `Embed\EmbedCode` | `EmbedCode { html, width, height, ratio }` |
| `Embed\Document` | `Document` |
| `Embed\Metas` | `Metas` |
| `Embed\OEmbed` | `OEmbed` |
| `Embed\LinkedData` | `LinkedData` |
| `Embed\ExtractorFactory` | `ExtractorFactory` |
| `Embed\Http\Crawler` | `Crawler` |
| `Embed\Http\CurlClient` | `SafeHttpClient` (async `reqwest` with SSRF policy and IP pinning) |
| `Embed\Http\NetworkException` | `EmbedError::Network` / `EmbedError::Timeout` / `EmbedError::TooManyRedirects` / `EmbedError::Blocked` |

## Property naming map

PHP camelCase properties map to Rust snake_case methods on `Extractor` and fields on `Metadata`:

| PHP property | Rust `Extractor` method / `Metadata` field |
| --- | --- |
| `$info->title` | `info.title()` / `meta.title` |
| `$info->description` | `info.description()` / `meta.description` |
| `$info->url` | `info.url()` / `meta.url` |
| `$info->image` | `info.image()` / `meta.image` |
| `$info->icon` | `info.icon()` / `meta.icon` |
| `$info->favicon` | `info.favicon()` / `meta.favicon` |
| `$info->code` | `info.code()` / `meta.code` |
| `$info->authorName` | `info.author_name()` / `meta.author_name` |
| `$info->authorUrl` | `info.author_url()` / `meta.author_url` |
| `$info->providerName` | `info.provider_name()` / `meta.provider_name` |
| `$info->providerUrl` | `info.provider_url()` / `meta.provider_url` |
| `$info->feeds` | `info.feeds()` / `meta.feeds` |
| `$info->keywords` | `info.keywords()` / `meta.keywords` |
| `$info->language` | `info.language()` / `meta.language` |
| `$info->languages` | `info.languages()` / `meta.languages` |
| `$info->publishedTime` | `info.published_time()` / `meta.published_time` (`jiff::Timestamp`) |
| `$info->license` | `info.license()` / `meta.license` |
| `$info->cms` | `info.cms()` / `meta.cms` |
| `$info->redirect` | `info.redirect()` / `meta.redirect` |

## Notable differences

- **Async I/O:** `get`, `get_multi`, and `extract_response` are `async` functions driven by Tokio.
- **SSRF-safe by default:** `SafeHttpClient` blocks non-public IP addresses, pins the resolved IP per hop, re-validates every redirect hop, strips credentials cross-origin, and enforces response-size and timeout caps out of the box. In tests that target a local fixture server, pass a custom `UrlPolicy` or `testing::fake()`.
- **Timestamp type:** `published_time` returns `Option<jiff::Timestamp>` instead of `DateTimeImmutable`.
- **No global header mutation:** Provider credentials such as `twitter:token` are attached only to requests targeting that provider's API origin and are never stored in shared default headers.
- **Public suffix list:** Host matching uses the `psl` crate rather than a bundled text file.
- `http.default_headers_and_referer` — PHP sends the previous URL. Automatic Referer headers omit fragments, use only the origin across origins and are omitted on HTTPS to HTTP redirects. Explicit values are preserved.
- `http.ip_classifier` — The classifier also checks the embedded IPv4 address in the IPv4-translated prefix ::ffff:0:0:0/96.
- `http.url_policy` — The default request URL limit is 8,192 bytes.
- **Document queries** (`document.html_parsing`). Rust uses html5ever. SVG CDATA retains literal entity references, and a table header closes an open caption. Direct text queries can differ from PHP on these inputs.
- **Response size** (`http.ssrf_redirect_and_pinning`). PHP stops appending chunks after passing its threshold. The default client returns `EmbedError::ResponseTooLarge` above 5,000,000 bytes so callers never parse a partial preview.
