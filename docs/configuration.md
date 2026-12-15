# Configuration

Configure `laravel-rust-embed` through `EMBED_*` environment variables, `EmbedConfig` in Rust, or `UrlPolicy` and `HttpClientConfig` in the core crate.

## Environment variables

`EmbedServiceProvider` loads the `embed` configuration section from these variables:

| Variable | Type | Default | Description |
| --- | --- | --- | --- |
| `EMBED_USER_AGENT` | string | `DEFAULT_USER_AGENT` | Optional `User-Agent` header override sent on outbound fetches |
| `EMBED_TIMEOUT` | integer (seconds) | `10` | Total request timeout across redirect hops |
| `EMBED_CONNECT_TIMEOUT` | integer (seconds) | `10` | TCP/TLS connect timeout per hop |
| `EMBED_MAX_REDIRS` | integer | `10` | Maximum redirect hops followed (capped at `50`) |
| `EMBED_MAX_RESPONSE_BYTES` | integer (bytes) | `5000000` (5 MB) | Maximum response body bytes read before aborting |
| `EMBED_ALLOW_PRIVATE_NETWORKS` | boolean | `false` | Allow loopback, RFC 1918, CGNAT, link-local, and ULA targets (leave `false` in production) |
| `EMBED_ALLOWED_HOSTS` | comma-separated hosts | empty | Host allowlist bypassing private-IP checks (supports `*.internal.test`) |
| `EMBED_ALLOWED_PORTS` | comma-separated ports | unset | Restrict outbound ports (for example `80,443`); unset allows any non-zero port |
| `EMBED_MASTODON_IFRAME` | boolean | `false` | Render Mastodon embeds as sandboxed iframes when `data-embed-url` matches the page host |
| `EMBED_TWITCH_PARENT` | string | unset | Required `parent` hostname for Twitch iframe embeds |
| `EMBED_FACEBOOK_TOKEN` | string | unset | Optional Meta Graph API token for Facebook oEmbed |
| `EMBED_INSTAGRAM_TOKEN` | string | unset | Optional Meta Graph API token for Instagram oEmbed |
| `EMBED_TWITTER_TOKEN` | string | unset | Optional X / Twitter API v2 bearer token |

Boolean flags accept `1`, `true`, `yes`, `on`, `0`, `false`, `no`, and `off` (case-insensitive). Any other value fails application boot with a `ConfigError`.

## Programmatic configuration in Laravel

Override any field inside `Application::configure().with_config(...)`:

```rust
use std::time::Duration;

use laravel::Application;
use laravel_rust_embed::{EmbedConfig, EmbedServiceProvider};

let app = Application::configure()
    .with_providers(|providers| {
        providers.add(EmbedServiceProvider::new());
    })
    .with_config(|config, _env| {
        let embed = config.section_mut::<EmbedConfig>();
        embed.timeout = Duration::from_secs(15).into();
        embed.max_redirs = 5;
        embed.allowed_ports = Some(vec![80, 443]);
        embed.twitch_parent = Some("app.example.com".to_owned());
    })
    .create();
```

## Boot-time validation

`EmbedConfig::validate()` runs automatically during `EmbedServiceProvider::boot()` and rejects:

- `timeout == 0` or `connect_timeout == 0`
- `max_redirs > 50` (`MAX_REDIRS_CAP`)
- `max_response_bytes == 0`
- `allowed_ports` containing `0`
- Invalid boolean values in `EMBED_ALLOW_PRIVATE_NETWORKS` or `EMBED_MASTODON_IFRAME`

## Core crate configuration

When using `laravel-rust-embed-core` directly, configure `UrlPolicy`, `HttpClientConfig`, `SafeHttpClient`, `Crawler`, and `Settings`:

```rust
use std::sync::Arc;
use std::time::Duration;

use laravel_rust_embed_core::{
    Crawler, Embed, ExtractorFactory, HttpClientConfig, SafeHttpClient, Settings, UrlPolicy,
};
use serde_json::json;

fn build_embed() -> Result<Embed, laravel_rust_embed_core::EmbedError> {
    let policy = UrlPolicy::default()
        .with_allowed_ports(vec![80, 443])
        .with_allowed_hosts(vec!["wiki.internal.test"]);

    let http_config = HttpClientConfig {
        user_agent: "MyAppLinkPreview/1.0".to_owned(),
        timeout: Duration::from_secs(12),
        connect_timeout: Duration::from_secs(4),
        max_redirs: 5,
        max_response_bytes: 2 * 1024 * 1024,
        ..HttpClientConfig::default()
    };

    let client = SafeHttpClient::new(policy, http_config)?;
    let settings = Settings::new()
        .with("mastodon:iframe", json!(true))
        .with("twitch:parent", json!("app.example.com"));

    Ok(Embed::with_parts(
        Crawler::new(Arc::new(client)),
        ExtractorFactory::with_settings(settings),
    ))
}
```

## Setting keys

`Settings` accepts the same colon-namespaced keys as PHP `embed/embed`:

- `oembed:query_parameters` — JSON object of extra query parameters added to oEmbed requests
- `facebook:token` — Meta Graph API token for Facebook oEmbed
- `instagram:token` — Meta Graph API token for Instagram oEmbed
- `twitter:token` — X / Twitter API v2 bearer token (sent only on Twitter API requests)
- `twitch:parent` — parent domain for Twitch iframe embeds
- `mastodon:iframe` — enable iframe embed output for Mastodon
