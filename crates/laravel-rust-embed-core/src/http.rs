//! SSRF-safe HTTP client with IP pinning, per-hop redirect validation, size/timeout caps,
//! binary body abort, and crawler header management.
//!
//! PHP equivalents: `Embed\Http\Crawler`, `Embed\Http\CurlClient`, `Embed\Http\CurlDispatcher`.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy as RedirectPolicy;
use url::Url;

use crate::error::{BlockReason, EmbedError};
use crate::helpers::resolve_uri;
use crate::policy::UrlPolicy;

/// Default total request timeout across all redirect hops (10 seconds, matching PHP).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// Default TCP connect timeout (10 seconds, matching PHP).
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Default maximum redirect hops (10, matching PHP).
pub const DEFAULT_MAX_REDIRS: usize = 10;

/// Hard upper bound on redirect hops even if configured higher (50, matching PHP).
pub const MAX_REDIRS_CAP: usize = 50;

/// Default maximum response body bytes (5 MB = 5,000,000 bytes, matching PHP).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 5_000_000;

/// Default `User-Agent` header sent by [`Crawler`] (matching PHP `Embed\Http\Crawler`).
pub const DEFAULT_USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:73.0) Gecko/20100101 Firefox/73.0";

/// HTTP request representation passed to [`HttpClient`].
#[derive(Clone)]
#[non_exhaustive]
pub struct HttpRequest {
    /// HTTP method (typically `"GET"`).
    pub method: String,
    /// Target URL string (validated before sending).
    pub url: String,
    /// Request headers (case-preserving insertion map; lookup is ASCII case-insensitive).
    pub headers: Vec<(String, String)>,
}

impl std::fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

impl HttpRequest {
    /// Creates a new HTTP request with the given method and URL.
    #[must_use]
    pub fn new(method: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            method: method.into(),
            url: url.into(),
            headers: Vec::new(),
        }
    }

    /// Creates a `GET` request for `url`.
    #[must_use]
    pub fn get(url: impl Into<String>) -> Self {
        Self::new("GET", url)
    }

    /// Sets (replaces) a header ASCII-case-insensitively.
    pub fn set_header(&mut self, name: impl Into<String>, value: impl Into<String>) {
        let name = name.into();
        let value = value.into();
        self.headers
            .retain(|(existing, _)| !existing.eq_ignore_ascii_case(&name));
        self.headers.push((name, value));
    }

    /// Removes all headers matching `name` ASCII-case-insensitively.
    pub fn remove_header(&mut self, name: &str) {
        self.headers
            .retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
    }

    /// Returns the first header value matching `name` ASCII-case-insensitively.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// HTTP response returned by [`HttpClient`].
#[derive(Clone)]
#[non_exhaustive]
pub struct HttpResponse {
    /// HTTP status code (e.g. `200`, `404`).
    pub status: u16,
    /// Response headers with lowercase names and ordered values.
    pub headers: Vec<(String, String)>,
    /// Raw response body bytes (empty when aborted early for binary `Content-Type`).
    pub body: Vec<u8>,
    /// Final effective URL after redirects (also reflected in `Content-Location` when set).
    pub final_url: Option<String>,
}

impl std::fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl HttpResponse {
    /// Creates a new response with status, headers, and body.
    #[must_use]
    pub fn new(status: u16, headers: Vec<(String, String)>, body: Vec<u8>) -> Self {
        let normalized_headers = headers
            .into_iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v))
            .collect();
        Self {
            status,
            headers: normalized_headers,
            body,
            final_url: None,
        }
    }

    /// Creates a simple `200 OK` HTML response (useful for offline extraction and tests).
    #[must_use]
    pub fn html(body: impl Into<Vec<u8>>) -> Self {
        Self::new(
            200,
            vec![("content-type".to_owned(), "text/html; charset=utf-8".to_owned())],
            body.into(),
        )
    }

    /// Sets the final effective URL on this response.
    #[must_use]
    pub fn with_final_url(mut self, url: impl Into<String>) -> Self {
        self.final_url = Some(url.into());
        self
    }

    /// Returns the first header value matching `name` ASCII-case-insensitively.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Returns all header values matching `name` ASCII-case-insensitively.
    #[must_use]
    pub fn header_values(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }

    /// Returns the effective response URI from `final_url` or the `Content-Location` header.
    #[must_use]
    pub fn effective_url(&self) -> Option<&str> {
        self.final_url
            .as_deref()
            .or_else(|| self.header("content-location"))
            .filter(|s| !s.is_empty())
    }
}

/// Pluggable asynchronous HTTP transport trait.
///
/// [`SafeHttpClient`] is the default SSRF-safe implementation. Callers may supply a custom
/// implementation (for example, an in-memory mock in tests); [`Crawler`] still validates every
/// request URL against [`UrlPolicy`] before invoking custom clients.
#[async_trait]
pub trait HttpClient: Send + Sync {
    /// Sends an HTTP request and returns its response.
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, EmbedError>;
}

/// Configuration for [`SafeHttpClient`].
///
/// PHP equivalent: settings passed to `Embed\Http\CurlClient::setSettings()`.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct HttpClientConfig {
    /// Total deadline across the initial request and all redirect hops (default 10s).
    pub timeout: Duration,
    /// TCP connect timeout per hop (default 10s).
    pub connect_timeout: Duration,
    /// Whether to follow HTTP 301/302/303/307/308 redirects (default `true`).
    pub follow_location: bool,
    /// Maximum number of redirects to follow (default 10, clamped to [`MAX_REDIRS_CAP`]).
    pub max_redirs: usize,
    /// Maximum response body size in bytes (default 5,000,000).
    pub max_response_bytes: usize,
    /// Optional `User-Agent` override.
    pub user_agent: Option<String>,
    /// Whether to verify TLS certificates (default `true`; disabling is insecure).
    pub verify_tls: bool,
    /// SSRF URL validation policy.
    pub url_policy: UrlPolicy,
}

impl Default for HttpClientConfig {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            follow_location: true,
            max_redirs: DEFAULT_MAX_REDIRS,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            user_agent: None,
            verify_tls: true,
            url_policy: UrlPolicy::default(),
        }
    }
}

impl HttpClientConfig {
    /// Creates a new configuration with safe defaults.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the [`UrlPolicy`].
    #[must_use]
    pub fn with_url_policy(mut self, policy: UrlPolicy) -> Self {
        self.url_policy = policy;
        self
    }

    /// Sets the total request timeout.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sets the TCP connect timeout.
    #[must_use]
    pub fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Sets the maximum number of redirect hops (capped at [`MAX_REDIRS_CAP`]).
    #[must_use]
    pub fn with_max_redirs(mut self, max_redirs: usize) -> Self {
        self.max_redirs = max_redirs.min(MAX_REDIRS_CAP);
        self
    }

    /// Sets whether redirects are followed.
    #[must_use]
    pub fn with_follow_location(mut self, follow: bool) -> Self {
        self.follow_location = follow;
        self
    }

    /// Sets the maximum response body size in bytes.
    #[must_use]
    pub fn with_max_response_bytes(mut self, max_bytes: usize) -> Self {
        self.max_response_bytes = max_bytes;
        self
    }

    /// Sets an explicit `User-Agent` header.
    #[must_use]
    pub fn with_user_agent(mut self, ua: impl Into<String>) -> Self {
        self.user_agent = Some(ua.into());
        self
    }
}

/// Per-hop pinned DNS resolver that NEVER falls back to OS DNS.
///
/// Guarantees that TCP connects strictly to the exact IP address(es) validated by [`UrlPolicy`],
/// preventing DNS rebinding (TOCTOU) between policy validation and socket connect.
#[derive(Debug)]
struct PinnedDnsResolver {
    expected_host: String,
    pinned_addrs: Vec<SocketAddr>,
}

impl Resolve for PinnedDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().trim_end_matches('.').to_ascii_lowercase();
        let expected = self.expected_host.trim_end_matches('.').to_ascii_lowercase();
        let addrs = self.pinned_addrs.clone();
        Box::pin(async move {
            if host != expected {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "unexpected hostname during pinned DNS resolution",
                )) as Box<dyn std::error::Error + Send + Sync>);
            }
            let iter: Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

/// SSRF-safe HTTP client with DNS IP pinning, manual per-hop redirect validation, cross-origin
/// credential stripping, timeout/size caps, and binary body abort.
///
/// PHP equivalents: `Embed\Http\CurlClient` and `Embed\Http\CurlDispatcher`.
#[derive(Debug, Clone)]
pub struct SafeHttpClient {
    config: HttpClientConfig,
}

impl Default for SafeHttpClient {
    fn default() -> Self {
        Self::new(HttpClientConfig::default())
    }
}

impl SafeHttpClient {
    /// Creates a new [`SafeHttpClient`] with the given configuration.
    #[must_use]
    pub fn new(config: HttpClientConfig) -> Self {
        Self { config }
    }

    /// Returns the active [`UrlPolicy`].
    #[must_use]
    pub fn url_policy(&self) -> &UrlPolicy {
        &self.config.url_policy
    }

    /// Updates the active [`UrlPolicy`].
    pub fn set_url_policy(&mut self, policy: UrlPolicy) {
        self.config.url_policy = policy;
    }

    /// Returns the active configuration.
    #[must_use]
    pub fn config(&self) -> &HttpClientConfig {
        &self.config
    }

    fn build_pinned_client(
        &self,
        lookup_host: &str,
        ips: &[IpAddr],
        port: u16,
        remaining: Duration,
    ) -> Result<reqwest::Client, EmbedError> {
        let pinned_addrs: Vec<SocketAddr> = ips.iter().map(|ip| SocketAddr::new(*ip, port)).collect();
        let resolver = Arc::new(PinnedDnsResolver {
            expected_host: lookup_host.to_owned(),
            pinned_addrs,
        });

        let connect_timeout = self.config.connect_timeout.min(remaining);
        let mut builder = reqwest::Client::builder()
            .redirect(RedirectPolicy::none())
            .no_proxy()
            .dns_resolver(resolver)
            .connect_timeout(connect_timeout)
            .timeout(remaining);

        if !self.config.verify_tls {
            builder = builder.danger_accept_invalid_certs(true);
        }

        builder.build().map_err(|err| EmbedError::Network {
            message: format!("Failed to initialize HTTP client: {err}"),
            code: 0,
        })
    }
}

#[async_trait]
impl HttpClient for SafeHttpClient {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, EmbedError> {
        let timeout = self.config.timeout;
        if timeout.is_zero() {
            return self.send_hops(request).await;
        }
        // Include DNS validation and all redirect hops in one request budget.
        tokio::time::timeout(timeout, self.send_hops(request))
            .await
            .map_err(|_| EmbedError::Timeout { timeout })?
    }
}

impl SafeHttpClient {
    async fn send_hops(&self, mut request: HttpRequest) -> Result<HttpResponse, EmbedError> {
        let max_redirs = self.config.max_redirs.min(MAX_REDIRS_CAP);
        let deadline = if self.config.timeout.is_zero() {
            None
        } else {
            Instant::now().checked_add(self.config.timeout)
        };
        let explicit_referer = request.header("referer").is_some_and(|v| !v.trim().is_empty());

        let mut followed: usize = 0;

        loop {
            let remaining = match deadline {
                Some(dl) => {
                    let now = Instant::now();
                    if now >= dl {
                        return Err(EmbedError::Timeout {
                            timeout: self.config.timeout,
                        });
                    }
                    dl.saturating_duration_since(now)
                }
                None => Duration::from_secs(3600),
            };

            let target = self.config.url_policy.validate(&request.url).await?;
            let client =
                self.build_pinned_client(&target.lookup_host, &target.ips, target.port, remaining)?;

            let method = reqwest::Method::from_bytes(request.method.as_bytes()).map_err(|_| {
                EmbedError::InvalidConfig {
                    message: format!("invalid HTTP method: {}", request.method),
                }
            })?;

            let mut header_map = HeaderMap::new();
            let mut has_ua = false;
            for (name, value) in &request.headers {
                if name.eq_ignore_ascii_case("user-agent") {
                    has_ua = true;
                }
                if let (Ok(hn), Ok(hv)) = (
                    HeaderName::from_bytes(name.as_bytes()),
                    HeaderValue::from_str(value),
                ) {
                    header_map.insert(hn, hv);
                }
            }
            if let Some(ref cfg_ua) = self.config.user_agent {
                if let Ok(hv) = HeaderValue::from_str(cfg_ua) {
                    header_map.insert(reqwest::header::USER_AGENT, hv);
                }
            } else if !has_ua && let Ok(hv) = HeaderValue::from_str("Embed/rust") {
                header_map.insert(reqwest::header::USER_AGENT, hv);
            }

            let resp = client
                .request(method, target.url.clone())
                .headers(header_map)
                .send()
                .await
                .map_err(|err| {
                    if err.is_timeout() {
                        EmbedError::Timeout {
                            timeout: self.config.timeout,
                        }
                    } else {
                        EmbedError::Network {
                            message: err.without_url().to_string(),
                            code: 7,
                        }
                    }
                })?;

            let status = resp.status().as_u16();
            let mut resp_headers: Vec<(String, String)> = Vec::new();
            let mut location: Option<String> = None;
            let mut content_type: Option<String> = None;

            for (name, value) in resp.headers() {
                if let Ok(val_str) = value.to_str() {
                    let lower = name.as_str().to_ascii_lowercase();
                    if lower == "location" {
                        location = Some(val_str.to_owned());
                    } else if lower == "content-type" && content_type.is_none() {
                        content_type = Some(val_str.to_owned());
                    }
                    resp_headers.push((lower, val_str.to_owned()));
                }
            }

            // Handle HTTP redirects manually so every hop is re-validated and re-pinned.
            if self.config.follow_location
                && is_redirect_status(status)
                && let Some(raw_loc) = location
            {
                let loc = raw_loc.trim();
                if !loc.is_empty() {
                    if followed >= max_redirs {
                        return Err(EmbedError::TooManyRedirects { limit: max_redirs });
                    }
                    if loc.bytes().any(|b| b <= 0x1f || b == 0x7f) {
                        return Err(EmbedError::blocked(BlockReason::Redirect));
                    }

                    let next_url = resolve_uri(&target.url, loc)
                        .map_err(|_| EmbedError::blocked(BlockReason::Redirect))?;

                    let next_method = method_after_redirect(&request.method, status);
                    request.method = next_method;

                    if matches!(request.method.as_str(), "GET" | "HEAD") {
                        request.remove_header("content-type");
                        request.remove_header("content-length");
                    }

                    // Strip credentials whenever crossing origin (scheme, host, or port).
                    if !same_origin(&target.url, &next_url) {
                        request.remove_header("authorization");
                        request.remove_header("cookie");
                        request.remove_header("proxy-authorization");
                    }

                    // Preserve explicit caller Referer; otherwise set to previous URL
                    // (omitted on HTTPS -> HTTP downgrade).
                    if !explicit_referer {
                        if target.url.scheme() == "https" && next_url.scheme() == "http" {
                            request.remove_header("referer");
                        } else {
                            let referer = automatic_referer(&target.url, &next_url);
                            request.set_header("Referer", referer.as_str());
                        }
                    }

                    request.url = next_url.to_string();
                    followed += 1;
                    continue;
                }
            }

            // Abort body transfer immediately for binary content types (image/*, video/*, audio/*, etc.)
            let is_binary = content_type.as_deref().is_some_and(is_binary_content_type);

            let body = if is_binary {
                Vec::new()
            } else {
                read_bounded_body(
                    resp,
                    self.config.max_response_bytes,
                    deadline,
                    self.config.timeout,
                )
                .await?
            };

            let effective = target.url.to_string();
            resp_headers.push(("content-location".to_owned(), effective.clone()));

            return Ok(HttpResponse {
                status,
                headers: resp_headers,
                body,
                final_url: Some(effective),
            });
        }
    }
}

async fn read_bounded_body(
    resp: reqwest::Response,
    max_bytes: usize,
    deadline: Option<Instant>,
    total_timeout: Duration,
) -> Result<Vec<u8>, EmbedError> {
    if resp.content_length().is_some_and(|len| len > max_bytes as u64) {
        return Err(EmbedError::ResponseTooLarge { limit: max_bytes });
    }
    let mut buf = Vec::new();
    let mut stream = resp.bytes_stream();

    while let Some(next_chunk) = match deadline {
        Some(dl) => {
            let now = Instant::now();
            if now >= dl {
                return Err(EmbedError::Timeout {
                    timeout: total_timeout,
                });
            }
            tokio::time::timeout(dl.saturating_duration_since(now), stream.next())
                .await
                .map_err(|_| EmbedError::Timeout {
                    timeout: total_timeout,
                })?
        }
        None => stream.next().await,
    } {
        let chunk = next_chunk.map_err(|err| EmbedError::Network {
            message: err.without_url().to_string(),
            code: 56,
        })?;
        let remaining = max_bytes.saturating_sub(buf.len());
        if chunk.len() > remaining {
            return Err(EmbedError::ResponseTooLarge { limit: max_bytes });
        }
        buf.extend_from_slice(&chunk);
    }

    Ok(buf)
}

fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn method_after_redirect(current: &str, status: u16) -> String {
    let upper = current.to_ascii_uppercase();
    if status == 303 {
        if upper == "HEAD" {
            "HEAD".to_owned()
        } else {
            "GET".to_owned()
        }
    } else if matches!(status, 301 | 302) && upper == "POST" {
        "GET".to_owned()
    } else {
        upper
    }
}

fn automatic_referer(current: &Url, next: &Url) -> Url {
    let mut referer = current.clone();
    referer.set_fragment(None);
    if !same_origin(current, next) {
        referer.set_path("/");
        referer.set_query(None);
    }
    referer
}

#[test]
fn automatic_referer_scope() -> Result<(), url::ParseError> {
    let current = Url::parse("https://example.com/page?q=one#part")?;
    let other = Url::parse("https://example.com:8443/next")?;
    assert_eq!(
        automatic_referer(&current, &current).as_str(),
        "https://example.com/page?q=one"
    );
    assert_eq!(
        automatic_referer(&current, &other).as_str(),
        "https://example.com/"
    );
    Ok(())
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && a.host_str()
            .unwrap_or_default()
            .eq_ignore_ascii_case(b.host_str().unwrap_or_default())
        && a.port_or_known_default() == b.port_or_known_default()
}

/// Returns `true` when `content_type` is not text, HTML, JSON, or XML.
///
/// Mirrors PHP's `CurlDispatcher` binary check while also permitting `application/xml` for XML
/// oEmbed endpoints.
#[must_use]
pub fn is_binary_content_type(content_type: &str) -> bool {
    let lower = content_type.to_ascii_lowercase();
    !(lower.contains("text") || lower.contains("html") || lower.contains("json") || lower.contains("xml"))
}

/// High-level crawler managing default headers, URL policy, and HTTP dispatch.
///
/// PHP equivalent: `Embed\Http\Crawler`.
#[derive(Clone)]
pub struct Crawler {
    client: Arc<dyn HttpClient>,
    url_policy: UrlPolicy,
    default_headers: BTreeMap<String, String>,
    is_custom_client: bool,
}

impl std::fmt::Debug for Crawler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Crawler")
            .field("url_policy", &self.url_policy)
            .field("header_count", &self.default_headers.len())
            .field("is_custom_client", &self.is_custom_client)
            .finish_non_exhaustive()
    }
}

impl Default for Crawler {
    fn default() -> Self {
        Self::new()
    }
}

impl Crawler {
    /// Creates a new [`Crawler`] backed by [`SafeHttpClient`] with default headers and default
    /// SSRF-safe [`UrlPolicy`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_safe_client(SafeHttpClient::default())
    }

    /// Creates a [`Crawler`] backed by a configured [`SafeHttpClient`].
    #[must_use]
    pub fn with_safe_client(client: SafeHttpClient) -> Self {
        let policy = client.url_policy().clone();
        Self {
            client: Arc::new(client),
            url_policy: policy,
            default_headers: default_crawler_headers(),
            is_custom_client: false,
        }
    }

    /// Creates a [`Crawler`] backed by a custom [`HttpClient`] implementation.
    ///
    /// Requests sent through a custom client are still validated against [`UrlPolicy`] first.
    #[must_use]
    pub fn with_client(client: Arc<dyn HttpClient>, policy: UrlPolicy) -> Self {
        Self {
            client,
            url_policy: policy,
            default_headers: default_crawler_headers(),
            is_custom_client: true,
        }
    }

    /// Returns the active [`UrlPolicy`].
    #[must_use]
    pub fn url_policy(&self) -> &UrlPolicy {
        &self.url_policy
    }

    /// Updates the [`UrlPolicy`].
    ///
    /// Note: when using a [`SafeHttpClient`], prefer setting the policy on [`HttpClientConfig`]
    /// before calling [`Self::with_safe_client`]; for custom clients, this updates the policy
    /// enforced before dispatch.
    pub fn set_url_policy(&mut self, policy: UrlPolicy) {
        self.url_policy = policy;
    }

    /// Adds default headers (existing keys are overwritten by new values, matching PHP's
    /// `$headers + $this->defaultHeaders` precedence).
    ///
    /// PHP equivalent: `Crawler::addDefaultHeaders($headers)`.
    pub fn add_default_headers<I, K, V>(&mut self, headers: I)
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        for (k, v) in headers {
            let key = k.into();
            let val = v.into();
            // Remove case-insensitive duplicates before inserting.
            let existing_key = self
                .default_headers
                .keys()
                .find(|ek| ek.eq_ignore_ascii_case(&key))
                .cloned();
            if let Some(old) = existing_key {
                self.default_headers.remove(&old);
            }
            self.default_headers.insert(key, val);
        }
    }

    /// Creates a request populated with this crawler's default headers.
    ///
    /// PHP equivalent: `Crawler::createRequest($method, $uri)`.
    #[must_use]
    pub fn create_request(&self, method: &str, url: &str) -> HttpRequest {
        let mut req = HttpRequest::new(method, url);
        for (k, v) in &self.default_headers {
            req.set_header(k.clone(), v.clone());
        }
        req
    }

    /// Validates (for custom clients) and dispatches a single HTTP request.
    ///
    /// PHP equivalent: `Crawler::sendRequest($request)`.
    ///
    /// # Errors
    ///
    /// Returns [`EmbedError`] if the URL is blocked or the request fails.
    pub async fn send_request(&self, request: HttpRequest) -> Result<HttpResponse, EmbedError> {
        if self.is_custom_client {
            self.url_policy.validate(&request.url).await?;
        }
        self.client.send(request).await
    }

    /// Dispatches multiple HTTP requests concurrently and returns their responses in order.
    ///
    /// PHP equivalent: `Crawler::sendRequests(...$requests)`.
    ///
    /// # Errors
    ///
    /// Returns the first [`EmbedError`] if any request fails validation or transport.
    pub async fn send_requests(&self, requests: Vec<HttpRequest>) -> Result<Vec<HttpResponse>, EmbedError> {
        if self.is_custom_client {
            for req in &requests {
                self.url_policy.validate(&req.url).await?;
            }
        }
        let futures = requests.into_iter().map(|req| self.client.send(req));
        futures_util::future::try_join_all(futures).await
    }

    /// Extracts the effective response URL from `final_url` or `Content-Location`.
    ///
    /// PHP equivalent: `Crawler::getResponseUri($response)`.
    #[must_use]
    pub fn response_uri(&self, response: &HttpResponse) -> Option<Url> {
        response.effective_url().and_then(|u| Url::parse(u).ok())
    }
}

fn default_crawler_headers() -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    headers.insert("User-Agent".to_owned(), DEFAULT_USER_AGENT.to_owned());
    headers.insert("Cache-Control".to_owned(), "max-age=0".to_owned());
    headers
}
