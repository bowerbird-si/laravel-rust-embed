# Security

Review the trust boundaries, default SSRF protections, redirect and credential handling, bounded parsing limits, and safe rendering practices for `laravel-rust-embed`.

## Trust boundary

Link-preview extraction treats every input URL, DNS answer, HTTP redirect, response header, HTML body, JSON-LD graph, and oEmbed document as untrusted.

## Default SSRF protections

`SafeHttpClient` and `UrlPolicy::default()` enforce the following rules on every outbound request — including initial page fetches, redirect hops, discovered oEmbed endpoints, and adapter API calls:

- **Scheme restriction:** Only `http` and `https` are permitted. Schemes such as `file`, `ftp`, `gopher`, and `data` are rejected before DNS resolution.
- **No embedded credentials:** URLs containing `user:pass@` userinfo are rejected.
- **Non-public address blocking:** After parsing literals and resolving DNS, requests are blocked if any resolved IP is loopback (`127.0.0.0/8`, `::1`), RFC 1918 private (`10/8`, `172.16/12`, `192.168/16`), CGNAT (`100.64.0.0/10`), link-local / cloud metadata (`169.254.0.0/16`, `fe80::/10`), IPv6 ULA (`fc00::/7`), unspecified (`0.0.0.0/8`, `::`), multicast, broadcast, documentation/benchmarking/reserved, IPv4-mapped/compatible/NAT64/6to4/Teredo embedded non-public IPv4, `inet_aton` hex/octal/decimal non-public literals, or zoned IPv6 addresses (`[fe80::1%eth0]`).
- **DNS rebinding protection (IP pinning):** Each hop resolves DNS once, validates every returned address, and pins the validated `SocketAddr` directly into the HTTP connection so the transport never re-resolves the hostname.
- **Per-hop redirect validation:** Automatic HTTP client redirects are disabled. `SafeHttpClient` validates every `Location` target against `UrlPolicy` and DNS again, up to `max_redirs` (default `10`, hard ceiling `50`).
- **Cross-origin credential stripping:** `Authorization`, `Cookie`, and `Proxy-Authorization` headers are stripped whenever a redirect changes scheme, host, or port. Adapter API tokens (such as `twitter:token`) are attached only to the specific API request and never added to shared default headers.
- **No IP disclosure in errors:** `EmbedError::Blocked` messages omit resolved IP addresses so callers can safely log or surface error reasons without exposing internal network topology.

## Resource and parser bounds

- **Finite timeouts:** `connect_timeout` defaults to `10s` and total `timeout` defaults to `10s`.
- **Response size cap:** Responses with `Content-Length` exceeding `max_response_bytes` (default `5,000,000` bytes) are rejected immediately; streamed bodies return `EmbedError::ResponseTooLarge` when decoded bytes exceed the limit.
- **Binary body abort:** Non-text / non-HTML / non-XML / non-JSON responses are aborted after reading headers so media downloads cannot exhaust memory.
- **Bounded HTML, XML, and JSON-LD parsing:** XML oEmbed parsing uses `quick-xml` without external entity resolution or DTD entity expansion. JSON-LD expansion enforces `MAX_JSONLD_DEPTH = 64` and `MAX_JSONLD_NODES = 10_000`.
- **Linear-time provider matching:** The built-in 392-endpoint oEmbed registry uses linear-time glob matching rather than backtracking regular expressions.
- **Zero `unsafe` code:** Both crates enforce `#![forbid(unsafe_code)]`.

## Rendering `EmbedCode::html` safely

`Metadata::code` (`EmbedCode::html`) contains HTML supplied by remote pages, oEmbed endpoints, or provider adapters (such as `<iframe>` or `<blockquote>` snippets).

- **Never insert `EmbedCode::html` directly into unescaped HTML** without sanitizing it with an allowlist HTML sanitizer or isolating it in a sandboxed iframe (`sandbox`, strict `Content-Security-Policy`).
- Prefer rendering structured fields (`title`, `description`, `image`, `url`, `provider_name`) with normal template auto-escaping whenever an interactive embed is not required.
- When proxying or displaying `image`, `icon`, or `favicon` URLs, validate their scheme (`https://`) before placing them in `<img src>`.

## Reporting vulnerabilities

See [SECURITY.md](../SECURITY.md) for private vulnerability reporting instructions and response timelines.
