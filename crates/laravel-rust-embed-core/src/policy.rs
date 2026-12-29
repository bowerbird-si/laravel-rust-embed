//! SSRF URL validation policy and pluggable DNS resolver.
//!
//! PHP equivalent: `Embed\Http\UrlPolicy`.

use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;

use url::Url;

use crate::error::{BlockReason, EmbedError};
use crate::ip::IpClassifier;

/// Pluggable asynchronous DNS resolver used by [`UrlPolicy`].
///
/// The default [`SystemDnsResolver`] uses `tokio::net::lookup_host`. Custom resolvers can be
/// installed via [`UrlPolicy::with_resolver`] for testing or custom DNS routing.
pub trait DnsResolver: Send + Sync {
    /// Resolves an ASCII hostname into one or more IP addresses.
    fn resolve<'a>(
        &'a self,
        host: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, EmbedError>> + Send + 'a>>;
}

/// System DNS resolver backed by `tokio::net::lookup_host`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemDnsResolver;

impl DnsResolver for SystemDnsResolver {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, EmbedError>> + Send + 'a>> {
        Box::pin(async move {
            let addrs = tokio::net::lookup_host((host, 0))
                .await
                .map_err(|_| EmbedError::Network {
                    message: format!("Could not resolve host: {host}"),
                    code: 6,
                })?;
            let ips: Vec<IpAddr> = addrs.map(|sa| sa.ip()).collect();
            if ips.is_empty() {
                return Err(EmbedError::Network {
                    message: format!("Could not resolve host: {host}"),
                    code: 6,
                });
            }
            Ok(ips)
        })
    }
}

/// Closure-backed [`DnsResolver`] returning string IP addresses (matching PHP's `withResolver`).
pub struct FnResolver<F>(F);

impl<F> std::fmt::Debug for FnResolver<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FnResolver(..)")
    }
}

impl<F> DnsResolver for FnResolver<F>
where
    F: Fn(&str) -> Vec<String> + Send + Sync,
{
    fn resolve<'a>(
        &'a self,
        host: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, EmbedError>> + Send + 'a>> {
        Box::pin(async move {
            let records = (self.0)(host);
            let mut ips = Vec::new();
            for rec in records {
                let Some(addr) = IpClassifier::parse_ip(&rec) else {
                    ips.clear();
                    break;
                };
                if !ips.contains(&addr) {
                    ips.push(addr);
                }
            }
            if ips.is_empty() {
                return Err(EmbedError::Network {
                    message: format!("Could not resolve host: {host}"),
                    code: 6,
                });
            }
            Ok(ips)
        })
    }
}

/// Validated target information returned by [`UrlPolicy::validate`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValidatedTarget {
    /// Parsed URL.
    pub url: Url,
    /// ASCII (punycode) hostname or canonical IP literal to connect to.
    pub lookup_host: String,
    /// Effective TCP port (`80`, `443`, or explicit port).
    pub port: u16,
    /// Validated IP addresses in lookup order, pinned for the HTTP connection.
    pub ips: Vec<IpAddr>,
}

/// Decides whether an absolute `http` or `https` URL may be requested.
///
/// Immutable builder: each `with_*` / `allow_*` method returns a modified copy.
/// By default, only public IPv4 and IPv6 addresses on `http` / `https` URLs without userinfo,
/// backslashes, control characters, or zoned IPv6 literals are allowed.
///
/// PHP equivalent: `Embed\Http\UrlPolicy`.
#[derive(Clone)]
pub struct UrlPolicy {
    max_url_length: usize,
    allow_private: bool,
    allowed_hosts: Vec<String>,
    allowed_ports: Option<Vec<u16>>,
    resolver: Arc<dyn DnsResolver>,
}

impl std::fmt::Debug for UrlPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UrlPolicy")
            .field("allow_private", &self.allow_private)
            .field("allowed_hosts", &self.allowed_hosts)
            .field("allowed_ports", &self.allowed_ports)
            .finish_non_exhaustive()
    }
}

impl Default for UrlPolicy {
    fn default() -> Self {
        Self {
            max_url_length: 8192,
            allow_private: false,
            allowed_hosts: Vec::new(),
            allowed_ports: None,
            resolver: Arc::new(SystemDnsResolver),
        }
    }
}

impl UrlPolicy {
    pub(crate) fn check_length(&self, raw_url: &str) -> Result<(), EmbedError> {
        if raw_url.len() > self.max_url_length {
            return Err(EmbedError::InvalidUrl {
                message: format!("URL exceeds maximum length of {} bytes", self.max_url_length),
            });
        }
        Ok(())
    }

    /// Sets the maximum request URL length in bytes. Zero restores the 8,192 byte default.
    #[must_use]
    pub fn with_max_url_length(mut self, bytes: usize) -> Self {
        self.max_url_length = if bytes == 0 { 8192 } else { bytes };
        self
    }

    /// Allows non-public addresses (loopback, RFC 1918, link-local, etc.).
    ///
    /// PHP equivalent: `UrlPolicy::allowPrivateNetworks()`.
    #[must_use]
    pub fn allow_private_networks(mut self) -> Self {
        self.allow_private = true;
        self
    }

    /// Sets whether non-public addresses are allowed.
    #[must_use]
    pub fn with_allow_private(mut self, allow: bool) -> Self {
        self.allow_private = allow;
        self
    }

    /// Hosts (exact names, IP literals, or `*.suffix` wildcards) that may resolve to non-public
    /// addresses.
    ///
    /// PHP equivalent: `UrlPolicy::withAllowedHosts(...$hosts)`.
    #[must_use]
    pub fn with_allowed_hosts<I, S>(mut self, hosts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_hosts = hosts.into_iter().map(Into::into).collect();
        self
    }

    /// Restricts effective TCP ports (`80` for `http`, `443` for `https` when omitted).
    ///
    /// PHP equivalent: `UrlPolicy::withAllowedPorts($ports)`.
    #[must_use]
    pub fn with_allowed_ports<I>(mut self, ports: I) -> Self
    where
        I: IntoIterator<Item = u16>,
    {
        self.allowed_ports = Some(ports.into_iter().collect());
        self
    }

    /// Installs a custom asynchronous [`DnsResolver`].
    #[must_use]
    pub fn with_dns_resolver(mut self, resolver: Arc<dyn DnsResolver>) -> Self {
        self.resolver = resolver;
        self
    }

    /// Installs a closure-based synchronous resolver returning IP address strings.
    ///
    /// PHP equivalent: `UrlPolicy::withResolver($callable)`.
    #[must_use]
    pub fn with_resolver<F>(mut self, resolver: F) -> Self
    where
        F: Fn(&str) -> Vec<String> + Send + Sync + 'static,
    {
        self.resolver = Arc::new(FnResolver(resolver));
        self
    }

    /// Validates a raw URL string against the policy and resolves its pinned IP addresses.
    ///
    /// Inspects raw string syntax BEFORE WHATWG URL normalization so backslashes, spaces,
    /// zoned IPv6 literals, alternative IPv4 literals, and userinfo are caught consistently.
    ///
    /// PHP equivalent: `UrlPolicy::validate($request)`.
    ///
    /// # Errors
    ///
    /// Returns [`EmbedError::Blocked`] when refused by policy, or [`EmbedError::Network`] on DNS
    /// resolution failure.
    pub async fn validate(&self, raw_url: &str) -> Result<ValidatedTarget, EmbedError> {
        self.check_length(raw_url)?;
        // Check raw string for backslashes or control characters before URL parsing normalizes them.
        if raw_url.contains('\\') {
            return Err(EmbedError::blocked(BlockReason::Host));
        }

        // Extract raw scheme before parsing so relative URLs and non-http schemes return Scheme.
        let Some((raw_scheme, rest)) = raw_url.split_once("://") else {
            return Err(EmbedError::blocked(BlockReason::Scheme));
        };
        let scheme = raw_scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return Err(EmbedError::blocked(BlockReason::Scheme));
        }

        // Extract raw authority to check userinfo, spaces, zoned IPv6, port 0, and raw host text
        // (preserving raw numeric literals like `2130706433` or `0177.0.0.1` and Unicode IDNs).
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if authority.is_empty() {
            return Err(EmbedError::blocked(BlockReason::Host));
        }
        if authority.contains('@') {
            return Err(EmbedError::blocked(BlockReason::Host));
        }

        let (raw_host, explicit_port) = split_authority(authority)?;
        let host = sanitize_host(raw_host)?;

        if let Some(0) = explicit_port {
            return Err(EmbedError::blocked(BlockReason::Port));
        }
        let effective_port = explicit_port.unwrap_or(if scheme == "https" { 443 } else { 80 });
        if let Some(allowed) = &self.allowed_ports
            && !allowed.contains(&effective_port)
        {
            return Err(EmbedError::blocked(BlockReason::Port));
        }

        // Reject zoned IPv6 explicitly (e.g., `fe80::1%eth0` or `fe80::1%25eth0`).
        if host.contains('%') {
            return Err(EmbedError::blocked(BlockReason::Host));
        }

        let (lookup_host, ips) = if let Some(literal_ip) = IpClassifier::parse_ip(host) {
            (host.to_owned(), vec![literal_ip])
        } else {
            let ascii = to_ascii_host(host)?;
            let resolved = self.resolver.resolve(&ascii).await?;
            let mut seen = std::collections::HashSet::with_capacity(resolved.len());
            let mut deduped = Vec::with_capacity(resolved.len());
            for ip in resolved {
                if seen.insert(ip) {
                    deduped.push(ip);
                }
            }
            if deduped.is_empty() {
                return Err(EmbedError::Network {
                    message: format!("Could not resolve host: {ascii}"),
                    code: 6,
                });
            }
            (ascii, deduped)
        };

        // One non-public address blocks the whole lookup. An allowlisted IP does not exempt other
        // non-public IPs returned alongside it.
        if !self.allow_private && !self.host_allowed(host) && !self.host_allowed(&lookup_host) {
            for &ip in &ips {
                let canonical = IpClassifier::canonical(&ip.to_string()).unwrap_or_else(|| ip.to_string());
                if !IpClassifier::is_public_addr(ip) && !self.host_allowed(&canonical) {
                    return Err(EmbedError::blocked(BlockReason::NonPublicAddress));
                }
            }
        }

        let parsed = Url::parse(raw_url).map_err(|_| EmbedError::blocked(BlockReason::Host))?;
        // The HTTP client dials literal addresses directly, without calling the resolver.
        let literal = match parsed.host() {
            Some(url::Host::Ipv4(ip)) => Some(IpAddr::V4(ip)),
            Some(url::Host::Ipv6(ip)) => Some(IpAddr::V6(ip)),
            Some(url::Host::Domain(_)) => None,
            None => return Err(EmbedError::blocked(BlockReason::Host)),
        };
        if literal.is_some_and(|ip| !ips.contains(&ip)) {
            return Err(EmbedError::blocked(BlockReason::Host));
        }
        Ok(ValidatedTarget {
            url: parsed,
            lookup_host,
            port: effective_port,
            ips,
        })
    }

    fn host_allowed(&self, host: &str) -> bool {
        let host_lower = host.trim_end_matches('.').to_lowercase();
        let host_ascii = idna::domain_to_ascii(&host_lower).ok();

        for pattern in &self.allowed_hosts {
            let pat = pattern.trim_end_matches('.').to_lowercase();
            if pat.is_empty() {
                continue;
            }
            if matches_host_pattern(&host_lower, &pat) {
                return true;
            }
            if let Some(ref ascii) = host_ascii
                && let Ok(pat_ascii) = idna::domain_to_ascii(&pat)
                && matches_host_pattern(ascii, &pat_ascii)
            {
                return true;
            }
        }
        false
    }
}

fn matches_host_pattern(host: &str, pattern: &str) -> bool {
    if let Some(suffix) = pattern.strip_prefix("*.") {
        if suffix.is_empty() {
            return false;
        }
        let dotted = format!(".{suffix}");
        host.len() > dotted.len() && host.ends_with(&dotted)
    } else {
        host == pattern
    }
}

fn split_authority(authority: &str) -> Result<(&str, Option<u16>), EmbedError> {
    if let Some(after_open) = authority.strip_prefix('[') {
        let Some(close_idx) = after_open.find(']') else {
            return Err(EmbedError::blocked(BlockReason::Host));
        };
        let host = &after_open[..close_idx];
        let trailing = &after_open[close_idx + 1..];
        if trailing.is_empty() {
            return Ok((host, None));
        }
        let Some(port_str) = trailing.strip_prefix(':') else {
            return Err(EmbedError::blocked(BlockReason::Host));
        };
        let port = parse_port(port_str)?;
        return Ok((host, Some(port)));
    }

    if let Some((host, port_str)) = authority.rsplit_once(':') {
        if host.contains(':') {
            // Unbracketed IPv6 literal is invalid in URL authority.
            return Err(EmbedError::blocked(BlockReason::Host));
        }
        let port = parse_port(port_str)?;
        return Ok((host, Some(port)));
    }

    Ok((authority, None))
}

fn parse_port(port_str: &str) -> Result<u16, EmbedError> {
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(EmbedError::blocked(BlockReason::Port));
    }
    port_str
        .parse::<u16>()
        .map_err(|_| EmbedError::blocked(BlockReason::Port))
}

fn sanitize_host(raw_host: &str) -> Result<&str, EmbedError> {
    let trimmed = raw_host.trim_end_matches('.');
    if trimmed.is_empty() {
        return Err(EmbedError::blocked(BlockReason::Host));
    }
    for b in trimmed.bytes() {
        if b <= 0x20 || b == 0x7f || matches!(b, b'\\' | b'@' | b'[' | b']') {
            return Err(EmbedError::blocked(BlockReason::Host));
        }
    }
    Ok(trimmed)
}

fn to_ascii_host(host: &str) -> Result<String, EmbedError> {
    if host.is_ascii() {
        return Ok(host.to_owned());
    }
    idna::domain_to_ascii(host).map_err(|_| EmbedError::blocked(BlockReason::Host))
}
