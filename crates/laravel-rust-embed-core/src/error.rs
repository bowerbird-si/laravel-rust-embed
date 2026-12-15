//! Typed errors for `laravel-rust-embed-core`.
//!
//! PHP equivalents: `Embed\Http\BlockedRequestException`, `Embed\Http\NetworkException`,
//! `Embed\Http\RequestException`, `Embed\JsonLd\JsonLdException`.

use std::time::Duration;

/// Reason a request was refused by [`UrlPolicy`](crate::UrlPolicy) before a connection was used.
///
/// Messages are intentionally generic and never include resolved IP addresses so callers cannot
/// use policy failures as a DNS oracle.
///
/// PHP equivalent: `Embed\Http\BlockedRequestException::getReason()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BlockReason {
    /// The URL scheme is not `http` or `https`.
    Scheme,
    /// The URL host is missing, malformed, contains userinfo/backslashes, or uses a zoned IPv6 literal.
    Host,
    /// The URL literal or DNS lookup resolved to a non-public IP address.
    NonPublicAddress,
    /// The URL port is `0` or not in the configured port allowlist.
    Port,
    /// A redirect `Location` target was malformed or disallowed.
    Redirect,
}

impl BlockReason {
    /// Returns the PHP-compatible snake_case reason string (`"scheme"`, `"host"`,
    /// `"non_public_address"`, `"port"`, or `"redirect"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Scheme => "scheme",
            Self::Host => "host",
            Self::NonPublicAddress => "non_public_address",
            Self::Port => "port",
            Self::Redirect => "redirect",
        }
    }

    /// Returns the generic, DNS-oracle-safe message for this block reason.
    #[must_use]
    pub const fn default_message(self) -> &'static str {
        match self {
            Self::Scheme => "The URL scheme is not allowed.",
            Self::Host => "The URL host is not allowed.",
            Self::NonPublicAddress => "The URL resolves to a non-public address.",
            Self::Port => "The URL port is not allowed.",
            Self::Redirect => "The redirect target is not allowed.",
        }
    }
}

impl std::fmt::Display for BlockReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Errors returned by URL validation, HTTP fetching, and metadata extraction.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum EmbedError {
    /// The request was refused by [`UrlPolicy`](crate::UrlPolicy).
    ///
    /// PHP equivalent: `Embed\Http\BlockedRequestException`.
    #[error("{message}")]
    Blocked {
        /// Machine-readable reason category.
        reason: BlockReason,
        /// Generic message that omits resolved IP addresses.
        message: String,
    },

    /// A URL string could not be parsed as an HTTP(S) URI.
    #[error("invalid URL: {message}")]
    InvalidUrl {
        /// Description of the URL parsing failure.
        message: String,
    },

    /// A network or DNS resolution failure occurred.
    ///
    /// PHP equivalent: `Embed\Http\NetworkException`.
    #[error("{message}")]
    Network {
        /// Generic network error message.
        message: String,
        /// Optional cURL-compatible error code (`6` for DNS failure, `47` for redirect cap, `28` for timeout).
        code: i32,
    },

    /// The request exceeded its configured timeout budget.
    #[error("request timed out after {timeout:?}")]
    Timeout {
        /// The configured timeout duration that elapsed.
        timeout: Duration,
    },

    /// A redirect chain exceeded the configured `max_redirs` limit.
    #[error("maximum redirect count ({limit}) exceeded")]
    TooManyRedirects {
        /// Maximum hops allowed.
        limit: usize,
    },

    /// A response body exceeded the configured `max_response_bytes` cap.
    #[error("response exceeded maximum size of {limit} bytes")]
    ResponseTooLarge {
        /// Maximum response body size in bytes.
        limit: usize,
    },

    /// Invalid client or policy configuration.
    #[error("invalid configuration: {message}")]
    InvalidConfig {
        /// Description of the invalid configuration value.
        message: String,
    },
}

impl EmbedError {
    /// Constructs a [`Self::Blocked`] error with the default generic message for `reason`.
    #[must_use]
    pub fn blocked(reason: BlockReason) -> Self {
        Self::Blocked {
            reason,
            message: reason.default_message().to_owned(),
        }
    }

    /// Constructs a [`Self::Blocked`] error with an explicit generic message.
    #[must_use]
    pub fn blocked_with_message(reason: BlockReason, message: impl Into<String>) -> Self {
        Self::Blocked {
            reason,
            message: message.into(),
        }
    }

    /// Returns the [`BlockReason`] when this error is [`Self::Blocked`].
    #[must_use]
    pub const fn block_reason(&self) -> Option<BlockReason> {
        match self {
            Self::Blocked { reason, .. } => Some(*reason),
            _ => None,
        }
    }
}
