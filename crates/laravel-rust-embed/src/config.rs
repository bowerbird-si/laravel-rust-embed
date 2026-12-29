//! Typed `embed` configuration section read from `EMBED_*` environment variables.

use std::time::Duration;

use laravel::config::{Env, Section};
use laravel::time::ExactDuration;
use laravel_rust_embed_core::{
    Crawler, DEFAULT_CONNECT_TIMEOUT, DEFAULT_MAX_REDIRS, DEFAULT_MAX_RESPONSE_BYTES, DEFAULT_TIMEOUT, Embed,
    ExtractorFactory, HttpClientConfig, MAX_REDIRS_CAP, SafeHttpClient, Settings, UrlPolicy,
};
use serde_json::Value;

/// Parses a boolean environment flag (`1`, `true`, `on`, `yes` / `0`, `false`, `off`, `no`, `""`).
#[must_use]
pub fn parse_bool_flag(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" | "" => Some(false),
        _ => None,
    }
}

fn read_bool_env(env: &Env, name: &str) -> Option<bool> {
    let raw: String = env.get(name)?;
    parse_bool_flag(&raw)
}

fn read_allow_private_networks(env: &Env) -> Option<bool> {
    read_bool_env(env, "EMBED_ALLOW_PRIVATE_NETWORKS")
}

fn read_mastodon_iframe(env: &Env) -> Option<bool> {
    read_bool_env(env, "EMBED_MASTODON_IFRAME")
}

fn read_allowed_hosts(env: &Env) -> Option<Vec<String>> {
    let raw: String = env.get("EMBED_ALLOWED_HOSTS")?;
    let list: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    Some(list)
}

fn read_allowed_ports(env: &Env) -> Option<Vec<u16>> {
    let raw: String = env.get("EMBED_ALLOWED_PORTS")?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut ports = Vec::new();
    for item in trimmed.split(',') {
        let part = item.trim();
        if part.is_empty() {
            continue;
        }
        let port = part.parse::<u16>().ok()?;
        ports.push(port);
    }
    Some(ports)
}

/// Invalid `embed` configuration value detected during validation or boot.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{message}")]
pub struct ConfigError {
    message: String,
}

impl ConfigError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// Application settings for link-preview fetching and metadata extraction (`EMBED_*` env vars).
///
/// ```
/// use std::time::Duration;
/// use laravel::Application;
/// use laravel_rust_embed::EmbedConfig;
///
/// let _builder = Application::configure().with_config(|config, _env| {
///     config.section_mut::<EmbedConfig>().timeout = Duration::from_secs(15).into();
/// });
/// ```
#[derive(Clone, Section)]
#[non_exhaustive]
pub struct EmbedConfig {
    /// Total request timeout across all redirect hops (`EMBED_TIMEOUT`, seconds, default 10).
    #[env("EMBED_TIMEOUT", seconds, default = DEFAULT_TIMEOUT.as_secs())]
    pub timeout: ExactDuration,

    /// TCP connect timeout per hop (`EMBED_CONNECT_TIMEOUT`, seconds, default 10).
    #[env("EMBED_CONNECT_TIMEOUT", seconds, default = DEFAULT_CONNECT_TIMEOUT.as_secs())]
    pub connect_timeout: ExactDuration,

    /// Maximum redirect hops (`EMBED_MAX_REDIRS`, default 10, max 50).
    #[env("EMBED_MAX_REDIRS", default = DEFAULT_MAX_REDIRS)]
    pub max_redirs: usize,

    /// Maximum response body bytes read per request (`EMBED_MAX_RESPONSE_BYTES`, default 5,000,000).
    #[env("EMBED_MAX_RESPONSE_BYTES", default = DEFAULT_MAX_RESPONSE_BYTES)]
    pub max_response_bytes: usize,

    /// Allow private/loopback/link-local IP addresses (`EMBED_ALLOW_PRIVATE_NETWORKS`, default `false`).
    ///
    /// Leave `false` in production unless your application intentionally fetches intranet URLs.
    #[env(with = read_allow_private_networks, default = false)]
    pub allow_private_networks: bool,

    /// Comma-separated hostnames or `*.suffix` patterns exempt from the public-IP check
    /// (`EMBED_ALLOWED_HOSTS`).
    #[env(with = read_allowed_hosts, default = Vec::new())]
    pub allowed_hosts: Vec<String>,

    /// Optional comma-separated list of allowed TCP ports (`EMBED_ALLOWED_PORTS`, e.g. `80,443`).
    #[env(with = read_allowed_ports)]
    pub allowed_ports: Option<Vec<u16>>,

    /// Optional `User-Agent` override (`EMBED_USER_AGENT`).
    #[env("EMBED_USER_AGENT")]
    pub user_agent: Option<String>,

    /// Render Mastodon embeds as sandboxed iframes when `data-embed-url` matches the page host
    /// (`EMBED_MASTODON_IFRAME`, default `false`).
    #[env(with = read_mastodon_iframe, default = false)]
    pub mastodon_iframe: bool,

    /// Hostname passed as Twitch iframe `parent` parameter (`EMBED_TWITCH_PARENT`).
    #[env("EMBED_TWITCH_PARENT")]
    pub twitch_parent: Option<String>,

    /// Optional Meta Graph API token for Facebook oEmbed (`EMBED_FACEBOOK_TOKEN`).
    #[env("EMBED_FACEBOOK_TOKEN")]
    pub facebook_token: Option<String>,

    /// Optional Meta Graph API token for Instagram oEmbed (`EMBED_INSTAGRAM_TOKEN`).
    #[env("EMBED_INSTAGRAM_TOKEN")]
    pub instagram_token: Option<String>,

    /// Optional Bearer token for Twitter API v2 (`EMBED_TWITTER_TOKEN`).
    /// Sent strictly on Twitter API requests and never added to shared default headers.
    #[env("EMBED_TWITTER_TOKEN")]
    pub twitter_token: Option<String>,

    #[env("EMBED_ALLOW_PRIVATE_NETWORKS")]
    raw_allow_private: Option<String>,

    #[env("EMBED_MASTODON_IFRAME")]
    raw_mastodon_iframe: Option<String>,

    #[env("EMBED_ALLOWED_PORTS")]
    raw_allowed_ports: Option<String>,
}

impl std::fmt::Debug for EmbedConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmbedConfig")
            .field("max_redirs", &self.max_redirs)
            .finish_non_exhaustive()
    }
}

impl EmbedConfig {
    /// Validates all settings and rejects malformed environment values.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] describing the first invalid setting.
    pub fn validate(&self) -> Result<(), ConfigError> {
        for (name, raw) in [
            ("EMBED_ALLOW_PRIVATE_NETWORKS", &self.raw_allow_private),
            ("EMBED_MASTODON_IFRAME", &self.raw_mastodon_iframe),
        ] {
            if let Some(value) = raw
                && parse_bool_flag(value).is_none()
            {
                return Err(ConfigError::new(format!(
                    "invalid {name} value '{value}': expected a boolean ('true'/'false'/'1'/'0')"
                )));
            }
        }

        if let Some(raw_ports) = &self.raw_allowed_ports {
            let trimmed = raw_ports.trim();
            if !trimmed.is_empty() {
                for part in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let port = part.parse::<u16>().map_err(|_| {
                        ConfigError::new(format!(
                            "invalid EMBED_ALLOWED_PORTS entry '{part}': expected a TCP port 1..=65535"
                        ))
                    })?;
                    if port == 0 {
                        return Err(ConfigError::new(
                            "invalid EMBED_ALLOWED_PORTS entry '0': port 0 is not allowed",
                        ));
                    }
                }
            }
        }

        if let Some(ref ports) = self.allowed_ports
            && ports.contains(&0)
        {
            return Err(ConfigError::new("`embed.allowed_ports` cannot contain port 0"));
        }

        if Duration::from(self.timeout).is_zero() {
            return Err(ConfigError::new("`embed.timeout` must be greater than zero"));
        }
        if Duration::from(self.connect_timeout).is_zero() {
            return Err(ConfigError::new(
                "`embed.connect_timeout` must be greater than zero",
            ));
        }
        if self.max_redirs > MAX_REDIRS_CAP {
            return Err(ConfigError::new(format!(
                "`embed.max_redirs` ({}) exceeds the maximum allowed limit ({MAX_REDIRS_CAP})",
                self.max_redirs
            )));
        }
        if self.max_response_bytes == 0 {
            return Err(ConfigError::new(
                "`embed.max_response_bytes` must be greater than zero",
            ));
        }
        Ok(())
    }

    /// Builds a [`UrlPolicy`] reflecting this configuration.
    #[must_use]
    pub fn to_url_policy(&self) -> UrlPolicy {
        let mut policy = UrlPolicy::default()
            .with_allow_private(self.allow_private_networks)
            .with_allowed_hosts(self.allowed_hosts.clone());
        if let Some(ref ports) = self.allowed_ports {
            policy = policy.with_allowed_ports(ports.iter().copied());
        }
        policy
    }

    /// Builds a [`Settings`] bag reflecting this configuration.
    #[must_use]
    pub fn to_settings(&self) -> Settings {
        let mut settings = Settings::new();
        if self.mastodon_iframe {
            settings.set("mastodon:iframe", Value::Bool(true));
        }
        if let Some(ref parent) = self.twitch_parent
            && !parent.trim().is_empty()
        {
            settings.set("twitch:parent", Value::String(parent.clone()));
        }
        if let Some(ref token) = self.facebook_token
            && !token.trim().is_empty()
        {
            settings.set("facebook:token", Value::String(token.clone()));
        }
        if let Some(ref token) = self.instagram_token
            && !token.trim().is_empty()
        {
            settings.set("instagram:token", Value::String(token.clone()));
        }
        if let Some(ref token) = self.twitter_token
            && !token.trim().is_empty()
        {
            settings.set("twitter:token", Value::String(token.clone()));
        }
        settings
    }

    /// Builds a core [`Embed`] instance configured with this [`EmbedConfig`].
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if validation fails.
    pub fn to_embed(&self) -> Result<Embed, ConfigError> {
        self.validate()?;
        let mut http_cfg = HttpClientConfig::new()
            .with_url_policy(self.to_url_policy())
            .with_timeout(Duration::from(self.timeout))
            .with_connect_timeout(Duration::from(self.connect_timeout))
            .with_max_redirs(self.max_redirs)
            .with_max_response_bytes(self.max_response_bytes);
        if let Some(ref ua) = self.user_agent
            && !ua.trim().is_empty()
        {
            http_cfg = http_cfg.with_user_agent(ua.clone());
        }
        let crawler = Crawler::with_safe_client(SafeHttpClient::new(http_cfg));
        let factory = ExtractorFactory::with_settings(self.to_settings());
        Ok(Embed::with_parts(crawler, factory))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_ssrf_safe_and_valid() {
        let cfg = EmbedConfig::default();
        assert!(!cfg.allow_private_networks);
        assert!(cfg.allowed_hosts.is_empty());
        assert!(cfg.allowed_ports.is_none());
        assert_eq!(cfg.max_redirs, DEFAULT_MAX_REDIRS);
        assert_eq!(cfg.max_response_bytes, DEFAULT_MAX_RESPONSE_BYTES);
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn rejects_invalid_limits_and_port_zero() {
        let cfg = EmbedConfig {
            max_redirs: 100,
            ..EmbedConfig::default()
        };
        assert!(cfg.validate().is_err());

        let cfg2 = EmbedConfig {
            allowed_ports: Some(vec![0, 80]),
            ..EmbedConfig::default()
        };
        assert!(cfg2.validate().is_err());
    }
}
