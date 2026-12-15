//! oEmbed endpoint discovery (HTML `<link rel="alternate">` and built-in provider registry),
//! SSRF-safe fetching, and JSON/XML parsing.
//!
//! PHP equivalent: `Embed\OEmbed`.

use std::collections::BTreeMap;

use jiff::Timestamp;
use quick_xml::Reader;
use quick_xml::events::Event;
use serde_json::{Map, Value};
use url::Url;

use crate::document::{Document, parse_php_numeric_int};
use crate::error::EmbedError;
use crate::helpers::{clean, decode_query_params, encode_query_params, match_path, parse_time, resolve_uri};
use crate::http::Crawler;
use crate::oembed_providers::OEMBED_PROVIDERS;

const OEMBED_LINK_TYPES: &[&str] = &[
    "application/json+oembed",
    "text/json+oembed",
    "application/xml+oembed",
    "text/xml+oembed",
];

/// Extracted oEmbed payload and discovered endpoint.
///
/// PHP equivalent: `Embed\OEmbed`.
#[derive(Debug, Clone)]
pub struct OEmbed {
    endpoint: Option<Url>,
    data: Map<String, Value>,
    base_uri: Url,
}

impl OEmbed {
    /// Creates an empty [`OEmbed`] payload.
    #[must_use]
    pub fn empty(base_uri: Url) -> Self {
        Self {
            endpoint: None,
            data: Map::new(),
            base_uri,
        }
    }

    /// Discovers an oEmbed endpoint from HTML `<link>` tags or the built-in provider registry,
    /// fetches it through `crawler` (enforcing [`UrlPolicy`](crate::UrlPolicy)), and parses JSON
    /// or XML.
    pub fn discover_and_fetch<'a>(
        document: &Document,
        final_uri: &'a Url,
        initial_uri: &Url,
        crawler: &'a Crawler,
        extra_query_params: &BTreeMap<String, String>,
        custom_endpoint: Option<(Url, Option<String>)>,
    ) -> impl std::future::Future<Output = Self> + Send + 'a {
        let mut defaults: Map<String, Value> = Map::new();

        let endpoint = if let Some((ep, default_url)) = custom_endpoint {
            if let Some(u) = default_url {
                defaults.insert("url".to_owned(), Value::String(u));
            }
            Some(ep)
        } else {
            detect_endpoint(
                document,
                final_uri,
                initial_uri,
                extra_query_params,
                &mut defaults,
            )
        };

        async move {
            let Some(endpoint_url) = endpoint else {
                return Self::empty(final_uri.clone());
            };

            let req = crawler.create_request("GET", endpoint_url.as_str());
            let resp = match crawler.send_request(req).await {
                Ok(r) => r,
                Err(EmbedError::Blocked { .. }) | Err(_) => {
                    return Self {
                        endpoint: Some(endpoint_url),
                        data: Map::new(),
                        base_uri: final_uri.clone(),
                    };
                }
            };

            let body_str = String::from_utf8_lossy(&resp.body);
            let mut data = if is_xml_endpoint(&endpoint_url) {
                parse_oembed_xml(&body_str)
            } else {
                parse_oembed_json(&body_str)
            };

            if !data.is_empty() {
                for (k, v) in defaults {
                    data.entry(k).or_insert(v);
                }
            }

            Self {
                endpoint: Some(endpoint_url),
                data,
                base_uri: final_uri.clone(),
            }
        }
    }

    /// Returns the discovered oEmbed endpoint URL, if any.
    ///
    /// PHP equivalent: `OEmbed::getEndpoint()`.
    #[must_use]
    pub fn endpoint(&self) -> Option<&Url> {
        self.endpoint.as_ref()
    }

    /// Returns all parsed oEmbed fields.
    ///
    /// PHP equivalent: `OEmbed::all()`.
    #[must_use]
    pub fn all(&self) -> &Map<String, Value> {
        &self.data
    }

    /// Returns `true` if no oEmbed data was retrieved.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Returns the raw JSON value at `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.data.get(key)
    }

    /// Returns the cleaned string value at `key`.
    #[must_use]
    pub fn str(&self, key: &str) -> Option<String> {
        let mut val = self.data.get(key)?;
        if let Value::Array(arr) = val {
            val = arr.first()?;
        }
        match val {
            Value::String(s) => clean(s, false),
            Value::Number(n) => clean(&n.to_string(), false),
            Value::Bool(b) => clean(if *b { "1" } else { "" }, false),
            _ => None,
        }
    }

    /// Returns the cleaned HTML value at `key` (preserving tags).
    #[must_use]
    pub fn html(&self, key: &str) -> Option<String> {
        let mut val = self.data.get(key)?;
        if let Value::Array(arr) = val {
            val = arr.first()?;
        }
        match val {
            Value::String(s) => clean(s, true),
            Value::Number(n) => clean(&n.to_string(), true),
            Value::Bool(b) => clean(if *b { "1" } else { "" }, true),
            _ => None,
        }
    }

    /// Returns the integer value at `key`.
    #[must_use]
    pub fn int(&self, key: &str) -> Option<i64> {
        let mut val = self.data.get(key)?;
        if let Value::Array(arr) = val {
            val = arr.first()?;
        }
        match val {
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
            Value::String(s) => parse_php_numeric_int(s),
            _ => None,
        }
    }

    /// Resolves the URL value at `key` against the document URI.
    #[must_use]
    pub fn url(&self, key: &str) -> Option<Url> {
        let mut val = self.data.get(key)?;
        if let Value::Array(arr) = val {
            val = arr.first()?;
        }
        let s = val.as_str()?;
        let cleaned = s.replace(['\t', '\r', '\n'], "");
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            return None;
        }
        resolve_uri(&self.base_uri, trimmed).ok()
    }

    /// Parses the timestamp value at `key`.
    #[must_use]
    pub fn time(&self, key: &str) -> Option<Timestamp> {
        let s = self.str(key)?;
        parse_time(&s)
    }
}

/// Builds merged oEmbed query parameters (`url`, `format=json`, plus configured extras).
#[must_use]
pub fn build_oembed_query_params(
    target_url: &str,
    extra: &BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let mut params = vec![
        ("url".to_owned(), target_url.to_owned()),
        ("format".to_owned(), "json".to_owned()),
    ];
    for (k, v) in extra {
        if let Some(existing) = params.iter_mut().find(|(ek, _)| ek == k) {
            existing.1 = v.clone();
        } else {
            params.push((k.clone(), v.clone()));
        }
    }
    params
}

fn detect_endpoint(
    document: &Document,
    final_uri: &Url,
    initial_uri: &Url,
    extra_query_params: &BTreeMap<String, String>,
    defaults: &mut Map<String, Value>,
) -> Option<Url> {
    let mut endpoint: Option<Url> = None;
    for ty in OEMBED_LINK_TYPES {
        if let Some(found) = document.link("alternate", &[("type", ty)]) {
            endpoint = Some(found);
            break;
        }
    }

    if let Some(mut ep) = endpoint {
        if let Some(q) = ep.query() {
            let mut params = decode_query_params(q);
            for (k, v) in extra_query_params {
                if let Some(existing) = params.iter_mut().find(|(ek, _)| ek == k) {
                    existing.1 = v.clone();
                } else {
                    params.push((k.clone(), v.clone()));
                }
            }
            let encoded = encode_query_params(&params);
            if encoded.is_empty() {
                ep.set_query(None);
            } else {
                ep.set_query(Some(&encoded));
            }
        } else if !extra_query_params.is_empty() {
            let params: Vec<(String, String)> = extra_query_params
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            ep.set_query(Some(&encode_query_params(&params)));
        }
        return Some(ep);
    }

    // Fallback to built-in oEmbed provider registry.
    let final_str = final_uri.as_str();
    if let Some(ep) = detect_endpoint_from_providers(final_str, extra_query_params) {
        return Some(ep);
    }

    let initial_str = initial_uri.as_str();
    if initial_str != final_str
        && let Some(ep) = detect_endpoint_from_providers(initial_str, extra_query_params)
    {
        defaults.insert("url".to_owned(), Value::String(initial_str.to_owned()));
        return Some(ep);
    }

    None
}

/// Looks up an oEmbed endpoint URL from the built-in `oembed.com/providers.json` registry.
#[must_use]
pub fn detect_endpoint_from_providers(
    url: &str,
    extra_query_params: &BTreeMap<String, String>,
) -> Option<Url> {
    let stripped = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| {
            let lower = url.to_ascii_lowercase();
            if lower.starts_with("https://") {
                Some(&url[8..])
            } else if lower.starts_with("http://") {
                Some(&url[7..])
            } else {
                None
            }
        })?;

    for (endpoint, patterns) in OEMBED_PROVIDERS {
        for pattern in *patterns {
            if match_path(pattern, stripped) {
                let mut ep = Url::parse(endpoint).ok()?;
                let params = build_oembed_query_params(url, extra_query_params);
                ep.set_query(Some(&encode_query_params(&params)));
                return Some(ep);
            }
        }
    }

    None
}

fn is_xml_endpoint(uri: &Url) -> bool {
    if uri
        .path()
        .rsplit('.')
        .next()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xml") && uri.path().contains('.'))
    {
        return true;
    }
    if let Some(q) = uri.query() {
        for (k, v) in decode_query_params(q) {
            if k == "format" && v.eq_ignore_ascii_case("xml") {
                return true;
            }
        }
    }
    false
}

/// Parses JSON oEmbed responses into a JSON object map.
#[must_use]
pub fn parse_oembed_json(json: &str) -> Map<String, Value> {
    match serde_json::from_str::<Value>(json) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// Safely parses XML oEmbed responses using `quick-xml` without DTD or external entity expansion.
///
/// Rejects `<!DOCTYPE ... [...>` inline DTD entity declarations (matching PHP's `extractXML`
/// behavior and preventing XXE / Billion Laughs attacks), strips simple `<!DOCTYPE ...>` headers,
/// and unwraps CDATA sections.
#[must_use]
pub fn parse_oembed_xml(xml: &str) -> Map<String, Value> {
    let trimmed = xml.trim_start();
    // Reject inline DTD subsets (e.g. `<!DOCTYPE oembed [<!ENTITY ...>]>`) outright.
    let cleaned = if trimmed
        .get(..9)
        .is_some_and(|p| p.eq_ignore_ascii_case("<!doctype"))
    {
        let Some(gt_idx) = trimmed.find('>') else {
            return Map::new();
        };
        if trimmed[..gt_idx].contains('[') {
            return Map::new();
        }
        &trimmed[gt_idx + 1..]
    } else {
        trimmed
    };

    let mut reader = Reader::from_str(cleaned);
    reader.config_mut().trim_text(false);

    let mut data = Map::new();
    let mut depth: usize = 0;
    let mut current_tag: Option<String> = None;
    let mut current_text = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                depth += 1;
                if depth == 2 {
                    current_tag = String::from_utf8(e.name().as_ref().to_vec()).ok();
                    current_text.clear();
                } else if depth > 2 {
                    // Nested child tags inside depth-2 elements are ignored as flat text.
                }
            }
            Ok(Event::End(_)) => {
                if depth == 2
                    && let Some(tag) = current_tag.take()
                {
                    let val = current_text.trim().to_owned();
                    data.insert(tag, Value::String(val));
                    current_text.clear();
                }
                depth = depth.saturating_sub(1);
            }
            Ok(Event::Text(e)) => {
                if depth == 2
                    && let Ok(t) = e.decode()
                {
                    current_text.push_str(&html_escape::decode_html_entities(&t));
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if depth == 2
                    && let Ok(name) = e.decode()
                {
                    match name.as_ref() {
                        "amp" => current_text.push('&'),
                        "lt" => current_text.push('<'),
                        "gt" => current_text.push('>'),
                        "quot" => current_text.push('"'),
                        "apos" => current_text.push('\''),
                        other => {
                            if let Ok(Some(ch)) = e.resolve_char_ref() {
                                current_text.push(ch);
                            } else {
                                // Unknown entity: never expand custom entities.
                                let _ = other;
                            }
                        }
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if depth == 2
                    && let Ok(t) = std::str::from_utf8(e.as_ref())
                {
                    current_text.push_str(t);
                }
            }
            Ok(Event::Empty(e)) => {
                if depth == 1
                    && let Ok(tag) = String::from_utf8(e.name().as_ref().to_vec())
                {
                    data.insert(tag, Value::String(String::new()));
                }
            }
            Ok(Event::DocType(_)) => {
                // Any remaining DOCTYPE is refused.
                return Map::new();
            }
            Ok(Event::Eof) => break,
            Err(_) => return Map::new(),
            _ => {}
        }
    }

    data
}
