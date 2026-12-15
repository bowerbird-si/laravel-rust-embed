# Troubleshooting

Diagnose blocked URLs, timeouts, response-size caps, binary-body aborts, missing oEmbed data, and boot-time configuration errors.

## `EmbedError::Blocked` (`BlockReason::NonPublicAddress`)

**Symptom:** Fetching a URL fails with `EmbedError::Blocked { reason: BlockReason::NonPublicAddress, .. }`.

**Cause:** The hostname resolved to a loopback, RFC 1918, CGNAT (`100.64.0.0/10`), link-local / cloud metadata (`169.254.0.0/16`), ULA (`fc00::/7`), multicast, or reserved address, or used an alternate IP spelling (`0x7f000001`, `2130706433`, `::ffff:127.0.0.1`).

**Fix:** For untrusted user URLs, treat this as a rejected input (for example HTTP `422`). For a known internal host that your application intentionally previews, add only that hostname to `EMBED_ALLOWED_HOSTS` (or `UrlPolicy::with_allowed_hosts`) instead of setting `EMBED_ALLOW_PRIVATE_NETWORKS=true`.

## `EmbedError::Blocked` (`BlockReason::Redirect`) or `EmbedError::TooManyRedirects`

**Symptom:** A public URL fails partway through a redirect chain.

**Cause:** Either a redirect target pointed to a disallowed scheme, port, or non-public IP (`BlockReason::Redirect` / `BlockReason::NonPublicAddress`), or the chain exceeded `EMBED_MAX_REDIRS` (`EmbedError::TooManyRedirects`, default `10`, hard ceiling `50`).

**Fix:** Inspect the redirect chain. If a legitimate site uses more than 10 hops (up to 50), raise `EMBED_MAX_REDIRS`. Never bypass hop validation for untrusted inputs.

## `EmbedError::Blocked` (`BlockReason::Scheme`, `BlockReason::Host`, or `BlockReason::Port`)

**Symptom:** A URL using `file://`, `ftp://`, `gopher://`, embedded `user:pass@` credentials, backslashes, a zoned IPv6 literal, or a restricted port is rejected before DNS lookup.

**Cause:** `UrlPolicy` permits only `http` and `https`, and enforces `EMBED_ALLOWED_PORTS` when set.

**Fix:** Ensure user-supplied URLs include an `http://` or `https://` scheme and, if `EMBED_ALLOWED_PORTS` is configured, include any extra ports your application requires.

## `EmbedError::ResponseTooLarge`

**Symptom:** Fetching a large page fails with `EmbedError::ResponseTooLarge { limit }`.

**Cause:** The server sent a `Content-Length` or streamed body larger than `EMBED_MAX_RESPONSE_BYTES` (default `5,000,000` bytes).

**Fix:** Increase `EMBED_MAX_RESPONSE_BYTES` if you intentionally parse larger pages, or handle `EmbedError::ResponseTooLarge` gracefully by falling back to a plain link card.

## `EmbedError::Timeout`

**Symptom:** Fetching fails with `EmbedError::Timeout`.

**Cause:** The remote host exceeded `EMBED_CONNECT_TIMEOUT` (default 10s) or `EMBED_TIMEOUT` (default 10s).

**Fix:** Increase `EMBED_TIMEOUT` / `EMBED_CONNECT_TIMEOUT` if slow upstream sites are expected, or run link-preview extraction inside a queued background job rather than blocking a web request.

## Empty metadata on image, PDF, or video URLs

**Symptom:** Fetching a direct `.png`, `.mp4`, or `.pdf` URL returns a `Metadata` object with `title: None` and `description: None`.

**Cause:** `SafeHttpClient` aborts response bodies with binary `Content-Type` headers (non-`text/*` and non-HTML/XML/JSON) after reading headers so large media files are not buffered into memory.

**Fix:** This is intentional. Use `meta.url` and URL-derived `provider_name` / `provider_url`, or inspect the response headers via `Extractor::response()`.

## Missing `code` for Twitch or Mastodon

**Symptom:** `meta.code` is `None` for Twitch streams or Mastodon statuses.

**Cause:** Twitch iframe embeds require `EMBED_TWITCH_PARENT` (`twitch:parent`) to name the embedding host, and Mastodon iframe output is opt-in via `EMBED_MASTODON_IFRAME=true` (`mastodon:iframe`).

**Fix:** Set `EMBED_TWITCH_PARENT=your-app.example.com` and/or `EMBED_MASTODON_IFRAME=true`.

## Application fails to boot with `ConfigError`

**Symptom:** `app.boot().await` returns an error mentioning an `EMBED_*` variable.

**Cause:** A numeric limit is zero (or `EMBED_MAX_REDIRS > 50`), `EMBED_ALLOWED_PORTS` contains `0`, or a boolean env var is not one of `1`/`0`/`true`/`false`/`yes`/`no`/`on`/`off`.

**Fix:** Correct the value in `.env` or your `with_config` closure.

## `testing::fake()` returns an error

**Symptom:** Calling `testing::fake().await` fails with HTTP 500 `"the embed fake can only be installed in the testing environment (APP_ENV=testing)"`.

**Cause:** `APP_ENV` is not `testing`, or `EmbedServiceProvider` was not registered.

**Fix:** Set `.with_env("APP_ENV", "testing")` and register `EmbedServiceProvider::new()` in your test application builder.
