//! Top-level [`Embed`], [`ExtractorFactory`], [`Extractor`], and [`Settings`] types.
//!
//! PHP equivalents: `Embed\Embed`, `Embed\ExtractorFactory`, `Embed\Extractor`.

use std::collections::BTreeMap;
use std::sync::Arc;

use jiff::Timestamp;
use serde_json::Value;
use url::Url;

use crate::adapters::{BuiltinAdapter, CustomAdapter, DEFAULT_ADAPTERS};
use crate::detectors::{
    DetectorContext, Metadata, detect_author_name, detect_author_url, detect_cms, detect_code,
    detect_description, detect_favicon, detect_feeds, detect_icon, detect_image, detect_keywords,
    detect_language, detect_languages, detect_license, detect_provider_name, detect_provider_url,
    detect_published_time, detect_redirect, detect_title, detect_url,
};
use crate::document::Document;
use crate::embed_code::EmbedCode;
use crate::error::EmbedError;
use crate::helpers::resolve_uri;
use crate::http::{Crawler, HttpRequest, HttpResponse};
use crate::jsonld::LinkedData;
use crate::metas::Metas;
use crate::oembed::OEmbed;

/// Custom named detector callback registered on [`ExtractorFactory`] or [`Extractor`].
///
/// PHP equivalent: `Embed\Detectors\Detector` subclass registered via `addDetector()`.
pub trait CustomDetector: Send + Sync {
    /// Computes the custom detector value from the extracted page context.
    fn detect(&self, extractor: &Extractor) -> Option<Value>;
}

impl<F> CustomDetector for F
where
    F: Fn(&Extractor) -> Option<Value> + Send + Sync,
{
    fn detect(&self, extractor: &Extractor) -> Option<Value> {
        (self)(extractor)
    }
}

/// Key-value extraction settings matching PHP `Embed::setSettings($settings)`.
///
/// Recognized keys include:
/// - `oembed:query_parameters`: map of extra query string parameters for oEmbed requests
/// - `mastodon:iframe`: boolean enabling direct Mastodon iframe rendering
/// - `twitch:parent`: hostname string for Twitch iframe `parent` parameter
/// - `facebook:token`: Meta Graph API access token for Facebook oEmbed
/// - `instagram:token`: Meta Graph API access token for Instagram oEmbed
/// - `twitter:token`: Bearer token for Twitter API v2 (scoped strictly to Twitter API requests)
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct Settings {
    values: BTreeMap<String, Value>,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings").finish_non_exhaustive()
    }
}

impl Settings {
    /// Creates an empty settings bag.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets an arbitrary setting key/value.
    pub fn set(&mut self, key: impl Into<String>, value: Value) -> &mut Self {
        self.values.insert(key.into(), value);
        self
    }

    /// Builder-style setter for an arbitrary setting key/value.
    #[must_use]
    pub fn with(mut self, key: impl Into<String>, value: Value) -> Self {
        self.set(key, value);
        self
    }

    /// Returns the raw JSON value for `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    /// Returns the string setting for `key`, if present and a string.
    #[must_use]
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.values.get(key).and_then(Value::as_str)
    }

    /// Returns the boolean setting for `key` (defaults to `false`).
    #[must_use]
    pub fn get_bool(&self, key: &str) -> bool {
        self.values.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    /// Returns `oembed:query_parameters` as a string map.
    #[must_use]
    pub fn oembed_query_parameters(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        if let Some(Value::Object(map)) = self.values.get("oembed:query_parameters") {
            for (k, v) in map {
                let s = match v {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => if *b { "1" } else { "0" }.to_owned(),
                    _ => continue,
                };
                out.insert(k.clone(), s);
            }
        }
        out
    }

    /// Returns all settings entries.
    #[must_use]
    pub fn all(&self) -> &BTreeMap<String, Value> {
        &self.values
    }
}

#[derive(Clone)]
enum AdapterEntry {
    Builtin(BuiltinAdapter),
    Custom(Arc<dyn CustomAdapter>),
}

/// Factory mapping URL hosts to built-in or custom provider adapters and custom detectors.
///
/// PHP equivalent: `Embed\ExtractorFactory`.
#[derive(Clone)]
pub struct ExtractorFactory {
    adapters: Vec<(String, AdapterEntry)>,
    default_adapter: Option<Arc<dyn CustomAdapter>>,
    custom_detectors: BTreeMap<String, Arc<dyn CustomDetector>>,
    settings: Settings,
}

impl std::fmt::Debug for ExtractorFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtractorFactory")
            .field("adapter_count", &self.adapters.len())
            .field(
                "custom_detectors",
                &self.custom_detectors.keys().collect::<Vec<_>>(),
            )
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

impl Default for ExtractorFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtractorFactory {
    /// Creates an [`ExtractorFactory`] populated with all 24 built-in provider adapters.
    #[must_use]
    pub fn new() -> Self {
        let adapters = DEFAULT_ADAPTERS
            .iter()
            .map(|(host, adapter)| ((*host).to_owned(), AdapterEntry::Builtin(*adapter)))
            .collect();
        Self {
            adapters,
            default_adapter: None,
            custom_detectors: BTreeMap::new(),
            settings: Settings::new(),
        }
    }

    /// Creates a factory with initial [`Settings`].
    #[must_use]
    pub fn with_settings(settings: Settings) -> Self {
        let mut factory = Self::new();
        factory.settings = settings;
        factory
    }

    /// Replaces the factory's [`Settings`].
    ///
    /// PHP equivalent: `ExtractorFactory::setSettings($settings)`.
    pub fn set_settings(&mut self, settings: Settings) {
        self.settings = settings;
    }

    /// Returns a reference to the factory's [`Settings`].
    #[must_use]
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Registers or replaces a host-based custom adapter (matches exact host or subdomain).
    ///
    /// PHP equivalent: `ExtractorFactory::addAdapter($pattern, $class)`.
    pub fn add_adapter(&mut self, host_pattern: impl Into<String>, adapter: Arc<dyn CustomAdapter>) {
        let pattern = host_pattern.into();
        if let Some(existing) = self.adapters.iter_mut().find(|(h, _)| h == &pattern) {
            existing.1 = AdapterEntry::Custom(adapter);
        } else {
            self.adapters.push((pattern, AdapterEntry::Custom(adapter)));
        }
    }

    /// Removes an adapter by host pattern (e.g. `"youtube.com"`).
    ///
    /// PHP equivalent: `ExtractorFactory::removeAdapter($pattern)`.
    pub fn remove_adapter(&mut self, host_pattern: &str) {
        self.adapters.retain(|(h, _)| h != host_pattern);
    }

    /// Sets a custom fallback adapter used when no host-specific adapter matches.
    ///
    /// PHP equivalent: `ExtractorFactory::setDefault($class)`.
    pub fn set_default(&mut self, adapter: Arc<dyn CustomAdapter>) {
        self.default_adapter = Some(adapter);
    }

    /// Registers a custom named detector available on every created [`Extractor`].
    ///
    /// PHP equivalent: `ExtractorFactory::addDetector($name, $class)`.
    pub fn add_detector(&mut self, name: impl Into<String>, detector: Arc<dyn CustomDetector>) {
        self.custom_detectors.insert(name.into(), detector);
    }

    /// Lets the matched adapter rewrite a URI before requesting it (for example NetEase `#/` routes).
    ///
    /// PHP equivalent: `ExtractorFactory::normalizeUri($uri)`.
    #[must_use]
    pub fn normalize_uri(&self, uri: &Url) -> Url {
        match self.match_adapter(uri) {
            Some(AdapterEntry::Builtin(b)) => b.normalize_uri(uri),
            Some(AdapterEntry::Custom(c)) => c.normalize_uri(uri),
            None => self
                .default_adapter
                .as_ref()
                .map_or_else(|| uri.clone(), |d| d.normalize_uri(uri)),
        }
    }

    fn match_adapter(&self, uri: &Url) -> Option<&AdapterEntry> {
        let host = uri.host_str().unwrap_or_default();
        for (adapter_host, entry) in &self.adapters {
            if host == adapter_host {
                return Some(entry);
            }
            if host.len() > adapter_host.len()
                && host.ends_with(adapter_host.as_str())
                && host.as_bytes()[host.len() - adapter_host.len() - 1] == b'.'
            {
                return Some(entry);
            }
        }
        None
    }

    /// Builds an [`Extractor`] from a fetched request/response pair, running oEmbed discovery,
    /// JSON-LD expansion, provider API lookups, and all 19 detectors.
    pub async fn create_extractor(
        &self,
        uri: Url,
        request_uri: Url,
        response: HttpResponse,
        crawler: &Crawler,
    ) -> Extractor {
        let content_type = response.header("content-type");
        let document = Document::from_bytes(&response.body, content_type, uri.clone());
        let metas = Metas::from_document(&document, uri.clone());
        let linked_data = LinkedData::from_document(&document, uri.clone());

        let matched = self.match_adapter(&uri).cloned();
        let extra_oembed_query = self.settings.oembed_query_parameters();

        let custom_oembed = match &matched {
            Some(AdapterEntry::Builtin(b)) => {
                b.custom_oembed_endpoint(&uri, &request_uri, &extra_oembed_query, &self.settings)
            }
            _ => None,
        };

        let oembed = OEmbed::discover_and_fetch(
            &document,
            &uri,
            &request_uri,
            crawler,
            &extra_oembed_query,
            custom_oembed,
        )
        .await;

        let api = match &matched {
            Some(AdapterEntry::Builtin(b)) => b.fetch_api(&uri, &request_uri, crawler, &self.settings).await,
            _ => Value::Null,
        };

        let ctx = DetectorContext {
            uri: &uri,
            request_uri: &request_uri,
            response: &response,
            document: &document,
            metas: &metas,
            oembed: &oembed,
            linked_data: &linked_data,
            mastodon_iframe: self.settings.get_bool("mastodon:iframe"),
            twitch_parent: self.settings.get_str("twitch:parent"),
        };

        let mut metadata = match &matched {
            Some(AdapterEntry::Builtin(b)) => Metadata {
                title: b.title(&ctx, &api),
                description: b.description(&ctx, &api),
                url: detect_url(&ctx).to_string(),
                code: b.code(&ctx, &api),
                image: b.image(&ctx, &api).map(|u| u.to_string()),
                author_name: b.author_name(&ctx, &api),
                author_url: b.author_url(&ctx, &api).map(|u| u.to_string()),
                provider_name: b.provider_name(&ctx),
                provider_url: detect_provider_url(&ctx),
                favicon: detect_favicon(&ctx).to_string(),
                icon: detect_icon(&ctx).map(|u| u.to_string()),
                feeds: b.feeds(&ctx).into_iter().map(|u| u.to_string()).collect(),
                keywords: detect_keywords(&ctx),
                language: detect_language(&ctx),
                languages: detect_languages(&ctx)
                    .into_iter()
                    .map(|(k, v)| (k, v.to_string()))
                    .collect(),
                license: detect_license(&ctx),
                cms: detect_cms(&ctx),
                published_time: b.published_time(&ctx, &api),
                redirect: detect_redirect(&ctx).map(|u| u.to_string()),
                oembed_endpoint: oembed.endpoint().map(|u| u.to_string()),
            },
            _ => Metadata {
                title: detect_title(&ctx),
                description: detect_description(&ctx),
                url: detect_url(&ctx).to_string(),
                code: detect_code(&ctx),
                image: detect_image(&ctx).map(|u| u.to_string()),
                author_name: detect_author_name(&ctx),
                author_url: detect_author_url(&ctx).map(|u| u.to_string()),
                provider_name: detect_provider_name(&ctx),
                provider_url: detect_provider_url(&ctx),
                favicon: detect_favicon(&ctx).to_string(),
                icon: detect_icon(&ctx).map(|u| u.to_string()),
                feeds: detect_feeds(&ctx).into_iter().map(|u| u.to_string()).collect(),
                keywords: detect_keywords(&ctx),
                language: detect_language(&ctx),
                languages: detect_languages(&ctx)
                    .into_iter()
                    .map(|(k, v)| (k, v.to_string()))
                    .collect(),
                license: detect_license(&ctx),
                cms: detect_cms(&ctx),
                published_time: detect_published_time(&ctx),
                redirect: detect_redirect(&ctx).map(|u| u.to_string()),
                oembed_endpoint: oembed.endpoint().map(|u| u.to_string()),
            },
        };

        if let Some(AdapterEntry::Custom(custom)) = &matched {
            custom.customize(&mut metadata);
        } else if matched.is_none()
            && let Some(ref default_custom) = self.default_adapter
        {
            default_custom.customize(&mut metadata);
        }

        let mut extractor = Extractor {
            uri,
            request_uri,
            response,
            document,
            metas,
            oembed,
            linked_data,
            metadata,
            settings: self.settings.clone(),
            custom_results: BTreeMap::new(),
        };

        for (name, detector) in &self.custom_detectors {
            if let Some(val) = detector.detect(&extractor) {
                extractor.custom_results.insert(name.clone(), val);
            }
        }

        extractor
    }
}

/// Extracted link-preview metadata, underlying DOM/meta/oEmbed/JSON-LD APIs, and custom detector
/// outputs for a single URL.
///
/// PHP equivalent: `Embed\Extractor`.
#[derive(Debug, Clone)]
pub struct Extractor {
    uri: Url,
    request_uri: Url,
    response: HttpResponse,
    document: Document,
    metas: Metas,
    oembed: OEmbed,
    linked_data: LinkedData,
    metadata: Metadata,
    settings: Settings,
    custom_results: BTreeMap<String, Value>,
}

impl Extractor {
    /// Returns the extracted title. PHP: `$info->title`.
    #[must_use]
    pub fn title(&self) -> Option<&str> {
        self.metadata.title.as_deref()
    }

    /// Returns the extracted description. PHP: `$info->description`.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.metadata.description.as_deref()
    }

    /// Returns the canonical/effective URL string. PHP: `$info->url`.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.metadata.url
    }

    /// Returns the embed code markup and dimensions, if available. PHP: `$info->code`.
    #[must_use]
    pub fn code(&self) -> Option<&EmbedCode> {
        self.metadata.code.as_ref()
    }

    /// Returns the primary preview image URL. PHP: `$info->image`.
    #[must_use]
    pub fn image(&self) -> Option<&str> {
        self.metadata.image.as_deref()
    }

    /// Returns the author display name. PHP: `$info->authorName`.
    #[must_use]
    pub fn author_name(&self) -> Option<&str> {
        self.metadata.author_name.as_deref()
    }

    /// Returns the author profile URL. PHP: `$info->authorUrl`.
    #[must_use]
    pub fn author_url(&self) -> Option<&str> {
        self.metadata.author_url.as_deref()
    }

    /// Returns the provider/site display name. PHP: `$info->providerName`.
    #[must_use]
    pub fn provider_name(&self) -> &str {
        &self.metadata.provider_name
    }

    /// Returns the provider/site origin URL. PHP: `$info->providerUrl`.
    #[must_use]
    pub fn provider_url(&self) -> &str {
        &self.metadata.provider_url
    }

    /// Returns the favicon URL. PHP: `$info->favicon`.
    #[must_use]
    pub fn favicon(&self) -> &str {
        &self.metadata.favicon
    }

    /// Returns the app/touch icon URL, if declared. PHP: `$info->icon`.
    #[must_use]
    pub fn icon(&self) -> Option<&str> {
        self.metadata.icon.as_deref()
    }

    /// Returns discovered RSS/Atom/JSON/XML feed URLs. PHP: `$info->feeds`.
    #[must_use]
    pub fn feeds(&self) -> &[String] {
        &self.metadata.feeds
    }

    /// Returns deduplicated lowercase keywords. PHP: `$info->keywords`.
    #[must_use]
    pub fn keywords(&self) -> &[String] {
        &self.metadata.keywords
    }

    /// Returns the detected document language. PHP: `$info->language`.
    #[must_use]
    pub fn language(&self) -> Option<&str> {
        self.metadata.language.as_deref()
    }

    /// Returns alternate language URLs keyed by `hreflang`. PHP: `$info->languages`.
    #[must_use]
    pub fn languages(&self) -> &BTreeMap<String, String> {
        &self.metadata.languages
    }

    /// Returns the license URL or copyright string. PHP: `$info->license`.
    #[must_use]
    pub fn license(&self) -> Option<&str> {
        self.metadata.license.as_deref()
    }

    /// Returns the detected CMS identifier. PHP: `$info->cms`.
    #[must_use]
    pub fn cms(&self) -> Option<&str> {
        self.metadata.cms.as_deref()
    }

    /// Returns the detected publication timestamp in UTC. PHP: `$info->publishedTime`.
    #[must_use]
    pub fn published_time(&self) -> Option<Timestamp> {
        self.metadata.published_time
    }

    /// Returns the `<meta http-equiv="refresh">` redirect target URL, if any. PHP: `$info->redirect`.
    #[must_use]
    pub fn redirect(&self) -> Option<&str> {
        self.metadata.redirect.as_deref()
    }

    /// Returns the result of a custom detector registered by `name`.
    #[must_use]
    pub fn custom(&self, name: &str) -> Option<&Value> {
        self.custom_results.get(name)
    }

    /// Runs and stores an ad-hoc custom detector on this [`Extractor`].
    ///
    /// PHP equivalent: `Extractor::addDetector($name, $detector)`.
    pub fn add_detector(&mut self, name: impl Into<String>, detector: &dyn CustomDetector) {
        if let Some(val) = detector.detect(self) {
            self.custom_results.insert(name.into(), val);
        }
    }

    /// Returns the serializable [`Metadata`] snapshot.
    #[must_use]
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// Consumes the extractor and returns its [`Metadata`] snapshot.
    #[must_use]
    pub fn into_metadata(self) -> Metadata {
        self.metadata
    }

    /// Returns the parsed [`Document`]. PHP: `$info->getDocument()`.
    #[must_use]
    pub fn document(&self) -> &Document {
        &self.document
    }

    /// Returns a mutable reference to the parsed [`Document`] (e.g. for `remove_css`).
    #[must_use]
    pub fn document_mut(&mut self) -> &mut Document {
        &mut self.document
    }

    /// Returns the extracted [`Metas`]. PHP: `$info->getMetas()`.
    #[must_use]
    pub fn metas(&self) -> &Metas {
        &self.metas
    }

    /// Returns the discovered [`OEmbed`] payload. PHP: `$info->getOEmbed()`.
    #[must_use]
    pub fn oembed(&self) -> &OEmbed {
        &self.oembed
    }

    /// Returns the expanded [`LinkedData`] (JSON-LD). PHP: `$info->getLinkedData()`.
    #[must_use]
    pub fn linked_data(&self) -> &LinkedData {
        &self.linked_data
    }

    /// Returns the underlying [`HttpResponse`]. PHP: `$info->getResponse()`.
    #[must_use]
    pub fn response(&self) -> &HttpResponse {
        &self.response
    }

    /// Returns the final effective URI. PHP: `$info->getUri()`.
    #[must_use]
    pub fn uri(&self) -> &Url {
        &self.uri
    }

    /// Returns the initial requested URI.
    #[must_use]
    pub fn request_uri(&self) -> &Url {
        &self.request_uri
    }

    /// Returns the active [`Settings`]. PHP: `$info->getSettings()`.
    #[must_use]
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Resolves a relative or absolute HTTP(S) URI against this document's URI.
    ///
    /// PHP equivalent: `Extractor::resolveUri($uri)`.
    ///
    /// # Errors
    ///
    /// Returns [`EmbedError::InvalidUrl`] for non-HTTP(S) schemes or malformed URIs.
    pub fn resolve_uri(&self, uri: &str) -> Result<Url, EmbedError> {
        resolve_uri(&self.uri, uri)
    }
}

/// Entry point for fetching URLs and extracting link-preview metadata.
///
/// PHP equivalent: `Embed\Embed`.
#[derive(Debug, Clone, Default)]
pub struct Embed {
    crawler: Crawler,
    factory: ExtractorFactory,
}

impl Embed {
    /// Creates an [`Embed`] instance with the default SSRF-safe [`Crawler`] and built-in adapters.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an [`Embed`] instance with a custom [`Crawler`] and [`ExtractorFactory`].
    #[must_use]
    pub fn with_parts(crawler: Crawler, factory: ExtractorFactory) -> Self {
        Self { crawler, factory }
    }

    /// Returns a reference to the [`Crawler`]. PHP: `Embed::getCrawler()`.
    #[must_use]
    pub fn crawler(&self) -> &Crawler {
        &self.crawler
    }

    /// Returns a mutable reference to the [`Crawler`].
    #[must_use]
    pub fn crawler_mut(&mut self) -> &mut Crawler {
        &mut self.crawler
    }

    /// Returns a reference to the [`ExtractorFactory`]. PHP: `Embed::getExtractorFactory()`.
    #[must_use]
    pub fn extractor_factory(&self) -> &ExtractorFactory {
        &self.factory
    }

    /// Returns a mutable reference to the [`ExtractorFactory`].
    #[must_use]
    pub fn extractor_factory_mut(&mut self) -> &mut ExtractorFactory {
        &mut self.factory
    }

    /// Updates extraction settings on the underlying factory.
    ///
    /// PHP equivalent: `Embed::setSettings($settings)`.
    pub fn set_settings(&mut self, settings: Settings) {
        self.factory.set_settings(settings);
    }

    /// Fetches `url` through the SSRF-safe [`Crawler`] and extracts its metadata.
    ///
    /// Follows at most one `<meta http-equiv="refresh">` redirect when oEmbed data is empty; if
    /// that redirect target is blocked by [`UrlPolicy`](crate::UrlPolicy), the original extractor
    /// is returned instead of failing.
    ///
    /// PHP equivalent: `Embed::get($url)`.
    ///
    /// # Errors
    ///
    /// Returns [`EmbedError`] if the URL is invalid, blocked by [`UrlPolicy`](crate::UrlPolicy),
    /// or fails to fetch.
    pub async fn get(&self, url: &str) -> Result<Extractor, EmbedError> {
        self.crawler.url_policy().check_length(url)?;
        let normalized = self.normalize_url_str(url);
        let request = self.crawler.create_request("GET", &normalized);
        let response = self.crawler.send_request(request.clone()).await?;
        let req_uri = Url::parse(&request.url).map_err(|err| EmbedError::InvalidUrl {
            message: err.to_string(),
        })?;
        Ok(self.extract_inner(req_uri, response, true).await)
    }

    /// Fetches multiple URLs concurrently and returns their [`Extractor`] results in order.
    ///
    /// PHP equivalent: `Embed::getMulti(...$urls)`.
    ///
    /// # Errors
    ///
    /// Returns the first [`EmbedError`] if any URL fails validation or fetching.
    pub async fn get_multi<I, S>(&self, urls: I) -> Result<Vec<Extractor>, EmbedError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let requests: Vec<HttpRequest> = urls
            .into_iter()
            .map(|u| {
                self.crawler.url_policy().check_length(u.as_ref())?;
                let normalized = self.normalize_url_str(u.as_ref());
                Ok(self.crawler.create_request("GET", &normalized))
            })
            .collect::<Result<_, EmbedError>>()?;
        let responses = self.crawler.send_requests(requests.clone()).await?;
        let mut results = Vec::with_capacity(responses.len());
        for (req, resp) in requests.into_iter().zip(responses) {
            let req_uri = Url::parse(&req.url).map_err(|err| EmbedError::InvalidUrl {
                message: err.to_string(),
            })?;
            results.push(self.extract_inner(req_uri, resp, true).await);
        }
        Ok(results)
    }

    /// Extracts metadata directly from an already-fetched [`HttpResponse`] without performing the
    /// initial HTTP fetch (still uses the crawler for any oEmbed / adapter API requests).
    ///
    /// # Errors
    ///
    /// Returns [`EmbedError::InvalidUrl`] if `url` is not a valid URL.
    pub async fn extract_response(&self, url: &str, response: HttpResponse) -> Result<Extractor, EmbedError> {
        let req_uri = Url::parse(url).map_err(|err| EmbedError::InvalidUrl {
            message: err.to_string(),
        })?;
        Ok(self.extract_inner(req_uri, response, false).await)
    }

    fn normalize_url_str(&self, raw: &str) -> String {
        match Url::parse(raw) {
            Ok(parsed) => self.factory.normalize_uri(&parsed).to_string(),
            Err(_) => raw.to_owned(),
        }
    }

    async fn extract_inner(
        &self,
        request_uri: Url,
        response: HttpResponse,
        allow_meta_refresh: bool,
    ) -> Extractor {
        let final_uri = self
            .crawler
            .response_uri(&response)
            .unwrap_or_else(|| request_uri.clone());

        let extractor = self
            .factory
            .create_extractor(final_uri, request_uri, response, &self.crawler)
            .await;

        if !allow_meta_refresh || !extractor.oembed().is_empty() {
            return extractor;
        }

        let Some(redirect_str) = extractor.redirect().map(str::to_owned) else {
            return extractor;
        };

        let next_req = self.crawler.create_request("GET", &redirect_str);
        let next_resp = match self.crawler.send_request(next_req).await {
            Ok(r) => r,
            Err(EmbedError::Blocked { .. }) | Err(_) => return extractor,
        };
        let Ok(next_uri) = Url::parse(&redirect_str) else {
            return extractor;
        };

        Box::pin(self.extract_inner(next_uri, next_resp, false)).await
    }
}
