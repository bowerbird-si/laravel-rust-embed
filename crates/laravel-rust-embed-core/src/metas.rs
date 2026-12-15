//! HTML `<meta>` tag extractor (OpenGraph, Twitter Cards, Dublin Core, standard HTML meta).
//!
//! PHP equivalent: `Embed\Metas`.

use std::collections::BTreeMap;

use jiff::Timestamp;
use url::Url;

use crate::document::{Document, parse_php_numeric_int};
use crate::helpers::{clean, parse_time, resolve_uri};

/// Extracted `<meta>` values keyed by lowercased `name`, `property`, or `itemprop`.
///
/// PHP equivalent: `Embed\Metas`.
#[derive(Debug, Clone)]
pub struct Metas {
    data: BTreeMap<String, Vec<String>>,
    base_uri: Url,
}

impl Metas {
    /// Extracts all `<meta>` tags from `document`.
    #[must_use]
    pub fn from_document(document: &Document, base_uri: Url) -> Self {
        let mut data: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for meta in document.meta_elements() {
            let key = meta
                .name
                .filter(|s| !s.is_empty())
                .or_else(|| meta.property.filter(|s| !s.is_empty()))
                .or_else(|| meta.itemprop.filter(|s| !s.is_empty()));
            let value = meta.content.filter(|s| !s.is_empty());

            if let (Some(k), Some(v)) = (key, value) {
                data.entry(k.to_ascii_lowercase()).or_default().push(v.to_owned());
            }
        }
        Self { data, base_uri }
    }

    /// Returns all extracted meta keys and their raw value lists.
    ///
    /// PHP equivalent: `Metas::all()`.
    #[must_use]
    pub fn all(&self) -> &BTreeMap<String, Vec<String>> {
        &self.data
    }

    /// Returns the raw value list for the first matching key in `keys`.
    ///
    /// PHP equivalent: `Metas::get(...$keys)`.
    #[must_use]
    pub fn get(&self, keys: &[&str]) -> Option<&[String]> {
        for key in keys {
            if let Some(values) = self.data.get(&key.to_ascii_lowercase())
                && !values.is_empty()
            {
                return Some(values.as_slice());
            }
        }
        None
    }

    /// Returns the first cleaned string value across `keys`.
    ///
    /// PHP equivalent: `Metas::str(...$keys)`.
    #[must_use]
    pub fn str(&self, keys: &[&str]) -> Option<String> {
        let values = self.get(keys)?;
        let first = values.first()?;
        clean(first, false)
    }

    /// Returns all cleaned string values for the first matching key in `keys`.
    ///
    /// PHP equivalent: `Metas::strAll(...$keys)`.
    #[must_use]
    pub fn str_all(&self, keys: &[&str]) -> Vec<String> {
        let Some(values) = self.get(keys) else {
            return Vec::new();
        };
        values.iter().filter_map(|v| clean(v, false)).collect()
    }

    /// Returns the first cleaned HTML string value across `keys`.
    ///
    /// PHP equivalent: `Metas::html(...$keys)`.
    #[must_use]
    pub fn html(&self, keys: &[&str]) -> Option<String> {
        let values = self.get(keys)?;
        let first = values.first()?;
        clean(first, true)
    }

    /// Returns the first integer value across `keys`.
    ///
    /// PHP equivalent: `Metas::int(...$keys)`.
    #[must_use]
    pub fn int(&self, keys: &[&str]) -> Option<i64> {
        let values = self.get(keys)?;
        let first = values.first()?;
        parse_php_numeric_int(first)
    }

    /// Resolves the first URL value across `keys` against the document URI.
    ///
    /// PHP equivalent: `Metas::url(...$keys)`.
    #[must_use]
    pub fn url(&self, keys: &[&str]) -> Option<Url> {
        let values = self.get(keys)?;
        let raw = values.first()?;
        let cleaned = raw.replace(['\t', '\r', '\n'], "");
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            return None;
        }
        resolve_uri(&self.base_uri, trimmed).ok()
    }

    /// Parses the first timestamp value across `keys`.
    ///
    /// PHP equivalent: `Metas::time(...$keys)`.
    #[must_use]
    pub fn time(&self, keys: &[&str]) -> Option<Timestamp> {
        let value = self.str(keys)?;
        parse_time(&value)
    }
}
