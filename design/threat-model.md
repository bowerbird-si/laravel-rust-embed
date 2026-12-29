# Threat model: `laravel-rust-embed`

## Scope and trust boundary

`laravel-rust-embed` fetches untrusted user-supplied URLs and parses untrusted HTTP responses
(HTML, JSON, XML, JSON-LD, oEmbed payloads, redirect `Location` headers, and `<meta http-equiv="refresh">`
targets) to extract link-preview metadata and embed markup.

Every URL supplied to `Embed::get`, `Embed::get_multi`, discovered oEmbed endpoints, provider API
URLs, redirect targets, and meta-refresh targets crosses a trust boundary from attacker-controlled
input into outbound network requests and parsers.

## Assets to protect

1. **Internal network services and cloud metadata endpoints** (`169.254.169.254`, `127.0.0.0/8`,
   `::1`, RFC 1918, CGNAT `100.64.0.0/10`, link-local, unique-local IPv6, NAT64/6to4/IPv4-mapped
   wrappers, zoned IPv6).
2. **Application credentials and secrets** (`Authorization`, `Cookie`, `Proxy-Authorization` headers,
   and provider tokens such as `twitter:token`, `facebook:token`, `instagram:token`).
3. **Host CPU, memory, and file descriptors** (bounded response sizes, timeouts, redirect counts,
   parser recursion depth, and node counts).
4. **DNS privacy / non-oracle guarantees** (blocked request errors must not expose resolved IP
   addresses).
5. **Caller HTML rendering surfaces** (embed HTML returned in `EmbedCode::html` is untrusted remote
   markup and must be sanitized or rendered in sandboxed contexts by applications).

## Threats and mitigations

| Threat | Mitigation |
| --- | --- |
| **SSRF to private/loopback/metadata IPs** | `UrlPolicy` blocks non-`http`/`https` schemes, userinfo, backslashes, control chars, port `0`, and all non-public IPv4/IPv6 ranges (including IPv4-mapped, NAT64, 6to4, deprecated IPv4-compatible, and alternative `inet_aton` decimal/octal/hex/shortened literals). Zoned IPv6 literals containing `%` are rejected outright. |
| **DNS rebinding (TOCTOU between validation and connect)** | Hostnames are resolved once per hop via `UrlPolicy`'s resolver; every returned address must be allowed (one non-public address blocks the entire lookup). The HTTP client connects exclusively to the validated pinned `SocketAddr`(s) for that hop, with no second OS DNS resolution. |
| **Redirect-based SSRF and redirect loops** | Automatic HTTP client redirects are disabled. Each redirect hop (301/302/303/307/308) is resolved, validated through `UrlPolicy`, pinned to its validated IPs, and capped by `max_redirs` (default 10, hard cap 50). Control characters in `Location` headers are rejected. `<meta http-equiv="refresh">` follows at most one hop through the same `UrlPolicy`. |
| **Cross-origin credential leakage** | On any redirect that changes origin (scheme, host, or port), `Authorization`, `Cookie`, and `Proxy-Authorization` are stripped. Automatic `Referer` omits fragments, uses the origin across origins and is omitted on HTTPS-to-HTTP downgrades. Provider tokens (`twitter:token`) are attached strictly to the single provider API request and never added to shared default headers. |
| **SSRF via oEmbed / adapter discovery or remote JSON-LD `@context`** | Discovered oEmbed endpoints and provider API requests pass through the same `UrlPolicy` and pinned HTTP client. JSON-LD expansion never performs network or filesystem I/O and accepts only the bundled `schema.org` vocabulary. |
| **DNS oracle via error messages** | `BlockedRequest` errors return generic reason categories (`scheme`, `host`, `non_public_address`, `port`, `redirect`) without including resolved IP addresses. |
| **Unbounded downloads / slowloris / memory exhaustion** | Connect timeout (default 10 s) and total deadline across all hops (default 10 s) are enforced. Response bodies are streamed with a hard byte limit (default 5 MB) that aborts transfer immediately once reached. Non-text/HTML/JSON/XML binary responses (`image/*`, `video/*`, `audio/*`, `application/octet-stream`, etc.) abort body download immediately after headers. |
| **XXE / XML quadratic blowup / deeply nested JSON-LD** | XML oEmbed parsing uses `quick-xml` without DTD or external entity expansion and strips/rejects `<!DOCTYPE ...>` declarations. JSON-LD expansion enforces bounded recursion depth (max 64) and node budget (max 10 000). HTML parsing runs on bounded response bodies. |
| **Shared temp-file cookie jar leakage** | The HTTP client keeps no persistent filesystem cookie jar. |
| **Untrusted embed HTML (XSS)** | `EmbedCode::html` preserves provider/oEmbed markup faithfully for parity. Documentation explicitly instructs applications to sanitize or sandbox untrusted `EmbedCode::html` before rendering into a web page. |

## Verification

- Unit, conformance, and integration tests cover every `IpClassifier`, `UrlPolicy`, redirect-chain,
  DNS-pinning, cross-origin credential-stripping, size-cap, binary-abort, XML-entity, and remote
  JSON-LD context boundary.
- Fuzz targets under `fuzz/` exercise HTML metadata extraction, JSON-LD expansion, oEmbed XML/JSON
  parsing, and `UrlPolicy` / `IpClassifier` parsing against untrusted byte streams.
- `#![forbid(unsafe_code)]` across all library crates.
