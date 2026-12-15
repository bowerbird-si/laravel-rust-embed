# Providers and extractors

Understand how `laravel-rust-embed` combines HTML metadata, oEmbed, JSON-LD, 19 built-in detectors, and 24 provider adapters, and how to register custom ones.

## Extraction sources

For each fetched page, `Extractor` builds four lazy views over the response:

- **`Document`** — bounded HTML5 DOM (`scraper`) with CSS selector helpers (`select`, `select_one`, `url`, `meta`, `link`).
- **`Metas`** — normalized `<meta>` lookup supporting `property`, `name`, and `itemprop` attributes (OpenGraph `og:*`, Twitter Cards `twitter:*`, Dublin Core, Apple, Microsoft, and standard HTML meta).
- **`OEmbed`** — discovers `<link rel="alternate" type="application/json+oembed">` or `text/xml+oembed`, or matches the built-in 392-endpoint oEmbed provider registry (`oembed.com` / `iamcal/oembed`), then fetches the oEmbed endpoint through the same SSRF-safe `Crawler`.
- **`LinkedData`** — parses `<script type="application/ld+json">` blocks and expands `@context` / `@graph` graphs with bounded depth (`MAX_JSONLD_DEPTH = 64`) and node count (`MAX_JSONLD_NODES = 10_000`).

## Built-in detectors

Each field on `Extractor` (and `Metadata`) is resolved by a dedicated detector combining oEmbed, OpenGraph, Twitter Cards, JSON-LD, HTML tags, and URL heuristics:

| Field | Primary sources |
| --- | --- |
| `title` | oEmbed `title`, `og:title`, `twitter:title`, JSON-LD `headline`/`name`, `<title>`, `<h1>` |
| `description` | `og:description`, `twitter:description`, `meta[name=description]`, JSON-LD `description`, oEmbed `description` |
| `url` | `<link rel="canonical">`, `og:url`, oEmbed `url`, fetched URL |
| `image` | `og:image`, `twitter:image`, `<link rel="image_src">`, JSON-LD `image`/`thumbnailUrl`, oEmbed `thumbnail_url` |
| `icon` | `<link rel="apple-touch-icon">`, `<link rel="icon">` (largest declared size), `<link rel="shortcut icon">` |
| `favicon` | `<link rel="icon">`, `<link rel="shortcut icon">`, fallback `/favicon.ico` |
| `code` | oEmbed `html`, Twitter player card, adapter-generated iframe (`EmbedCode { html, width, height, ratio }`) |
| `author_name` | oEmbed `author_name`, JSON-LD `author.name`, `meta[name=author]`, `article:author`, `twitter:creator` |
| `author_url` | oEmbed `author_url`, JSON-LD `author.url`, `<link rel="author">` |
| `provider_name` | oEmbed `provider_name`, `og:site_name`, JSON-LD `publisher.name`, host-derived fallback |
| `provider_url` | oEmbed `provider_url`, JSON-LD `publisher.url`, origin of `url` |
| `feeds` | `<link rel="alternate" type="application/rss+xml|application/atom+xml|application/feed+json">` |
| `keywords` | `meta[name=keywords]`, `article:tag`, `og:video:tag`, JSON-LD `keywords` |
| `language` | `<html lang>`, `og:locale`, `Content-Language`, `meta[name=language]` |
| `languages` | `<link rel="alternate" hreflang="...">` map |
| `published_time` | `article:published_time`, `og:updated_time`, JSON-LD `datePublished`/`uploadDate`, `<time datetime>`, URL path `/YYYY/MM/DD/` |
| `license` | `<link rel="license">`, `<a rel="license">`, `meta[name=license]` |
| `cms` | Generator meta and DOM signatures (`WordPress`, `Blogspot`, `MediaWiki`, `Opennemas`) |
| `redirect` | `<meta http-equiv="refresh">` redirect URL |

## Provider adapters

`ExtractorFactory` automatically selects a specialized adapter when the URL's registrable host or CMS matches one of the 24 built-in providers:

| Group | Adapters |
| --- | --- |
| Video & streaming | YouTube (`youtube.com`), Vimeo (`vimeo.com`), Twitch (`twitch.tv`), Kick (`kick.com`), Bilibili (`bilibili.com`), Youku / Tudou (`youku.com`, `tudou.com`), Tencent Video (`v.qq.com`) |
| Audio & radio | Bandcamp (`bandcamp.com`), NetEase Cloud Music (`music.163.com`), Cadena SER (`play.cadenaser.com`) |
| Social & visual | X / Twitter (`twitter.com`, `x.com`), Facebook (`facebook.com`), Instagram (`instagram.com`), Pinterest (`pinterest.com`), Flickr (`flickr.com`), ImageShack (`imageshack.com`), Slides (`slides.com`) |
| Code, docs & archives | GitHub (`github.com`), Gist (`gist.github.com`), Ideone (`ideone.com`), Snipplr (`snipplr.com`), Wikipedia (`wikipedia.org`), Archive.org (`archive.org`), Google Drive (`drive.google.com`) |

## Registering a custom adapter or detector

Add host-specific adapters or register named custom detectors on `ExtractorFactory`:

```rust
use std::sync::Arc;

use laravel_rust_embed_core::{
    Crawler, CustomDetector, Embed, Extractor, ExtractorFactory,
};
use serde_json::Value;

struct CustomHeadlineDetector;

impl CustomDetector for CustomHeadlineDetector {
    fn detect(&self, extractor: &Extractor) -> Option<Value> {
        extractor
            .metas()
            .str(&["custom:headline"])
            .or_else(|| extractor.title().map(str::to_owned))
            .map(Value::String)
    }
}

fn embed_with_custom_detector() -> Embed {
    let mut factory = ExtractorFactory::new();
    factory.add_detector("custom_headline", Arc::new(CustomHeadlineDetector));
    Embed::with_parts(Crawler::default(), factory)
}
```

Read the value back via `extractor.custom("custom_headline")`. Use `factory.add_adapter("docs.example.test", Arc::new(my_adapter))` to register a full `CustomAdapter` for a host pattern.
