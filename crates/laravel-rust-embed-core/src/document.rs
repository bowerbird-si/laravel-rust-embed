//! Bounded HTML document parser, charset decoder, and CSS query API.
//!
//! PHP equivalents: `Embed\Document`, `Embed\QueryResult`.

use encoding_rs::Encoding;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use std::sync::OnceLock;
use url::Url;

use crate::helpers::{clean, resolve_uri};

/// Parsed HTML document with charset decoding and CSS selector helpers.
///
/// PHP equivalent: `Embed\Document`.
#[derive(Debug, Clone)]
pub struct Document {
    raw_html: String,
    dom: Html,
    base_uri: Url,
}

impl Document {
    /// Parses raw HTTP response bytes using the `Content-Type` header charset or HTML meta charset.
    ///
    /// Preserves `<br>` line breaks by inserting a newline before `<br>` / `<br ` tags, matching
    /// PHP's `Embed\Document::__construct()`.
    #[must_use]
    pub fn from_bytes(bytes: &[u8], content_type: Option<&str>, base_uri: Url) -> Self {
        let decoded = decode_html_bytes(bytes, content_type);
        Self::from_html(&decoded, base_uri)
    }

    /// Parses an already-decoded UTF-8 HTML string.
    #[must_use]
    pub fn from_html(html: &str, base_uri: Url) -> Self {
        let prepped = html.replace("<br>", "\n<br>").replace("<br ", "\n<br ");
        let dom = Html::parse_document(&prepped);
        Self {
            raw_html: prepped,
            dom,
            base_uri,
        }
    }

    /// Returns the underlying decoded HTML source.
    #[must_use]
    pub fn html(&self) -> &str {
        &self.raw_html
    }

    /// Returns the parsed `scraper::Html` DOM.
    #[must_use]
    pub fn dom(&self) -> &Html {
        &self.dom
    }

    /// Selects elements using a CSS selector and returns a [`QueryResult`].
    ///
    /// Invalid CSS selectors return an empty [`QueryResult`].
    ///
    /// PHP equivalent: `Document::selectCss($selector)`.
    #[must_use]
    pub fn select_css(&self, selector: &str) -> QueryResult<'_> {
        let Ok(sel) = Selector::parse(selector) else {
            return QueryResult {
                elements: Vec::new(),
                base_uri: &self.base_uri,
            };
        };
        let elements = self.dom.select(&sel).collect();
        QueryResult {
            elements,
            base_uri: &self.base_uri,
        }
    }

    /// Removes all elements matching a CSS selector and re-parses the document.
    ///
    /// PHP equivalent: `Document::removeCss($selector)`.
    pub fn remove_css(&mut self, selector: &str) {
        let Ok(sel) = Selector::parse(selector) else {
            return;
        };
        let to_remove: Vec<String> = self.dom.select(&sel).map(|el| el.html()).collect();
        if to_remove.is_empty() {
            return;
        }
        let mut updated = self.dom.root_element().html();
        for snippet in to_remove {
            if let Some(pos) = updated.find(&snippet) {
                updated.replace_range(pos..pos + snippet.len(), "");
            }
        }
        self.raw_html = updated;
        self.dom = Html::parse_document(&self.raw_html);
    }

    /// Selects the first `<link>` element whose `rel` matches (case-insensitively) plus any
    /// `extra` attribute exact (case-insensitive) matches, and resolves its `href` attribute.
    ///
    /// PHP equivalent: `Document::link($rel, $extra = [])`.
    #[must_use]
    pub fn link(&self, rel: &str, extra: &[(&str, &str)]) -> Option<Url> {
        let link_sel = link_selector();
        for el in self.dom.select(link_sel) {
            let Some(el_rel) = attr_case_insensitive(el, "rel") else {
                continue;
            };
            if !el_rel.eq_ignore_ascii_case(rel) {
                continue;
            }
            let all_match = extra.iter().all(|(k, v)| {
                attr_case_insensitive(el, k).is_some_and(|actual| actual.eq_ignore_ascii_case(v))
            });
            if !all_match {
                continue;
            }
            if let Some(href) = attr_case_insensitive(el, "href")
                && let Ok(url) = resolve_uri(&self.base_uri, href)
            {
                return Some(url);
            }
        }
        None
    }

    /// Returns all `<meta>` tags as `(name, property, itemprop, http_equiv, content)` tuples.
    #[must_use]
    pub(crate) fn meta_elements(&self) -> Vec<MetaElement<'_>> {
        self.dom
            .select(meta_selector())
            .map(|el| MetaElement {
                name: attr_case_insensitive(el, "name"),
                property: attr_case_insensitive(el, "property"),
                itemprop: attr_case_insensitive(el, "itemprop"),
                http_equiv: attr_case_insensitive(el, "http-equiv"),
                content: attr_case_insensitive(el, "content"),
            })
            .collect()
    }

    /// Returns cleaned text of `<head><title>`.
    #[must_use]
    pub(crate) fn head_title(&self) -> Option<String> {
        self.select_css("head > title")
            .str(None)
            .or_else(|| self.select_css("head title").str(None))
    }

    /// Returns `<html lang="...">` or `<html xml:lang="...">` attribute cleaned.
    #[must_use]
    pub(crate) fn html_attr(&self, name: &str) -> Option<String> {
        let el = self.dom.select(html_selector()).next()?;
        let val = attr_case_insensitive(el, name)?;
        clean(val, false)
    }

    /// Returns all cleaned `<script type="application/ld+json">` body strings.
    #[must_use]
    pub(crate) fn ld_json_scripts(&self) -> Vec<String> {
        let mut out = Vec::new();
        for el in self.dom.select(script_selector()) {
            let Some(ty) = attr_case_insensitive(el, "type") else {
                continue;
            };
            if !ty.eq_ignore_ascii_case("application/ld+json") {
                continue;
            }
            let text: String = el.text().collect();
            if let Some(cleaned) = clean(&text, false) {
                out.push(cleaned);
            }
        }
        out
    }

    /// Returns all `<link hreflang="..." href="...">` pairs as `(hreflang, href)`.
    #[must_use]
    pub(crate) fn hreflang_links(&self) -> Vec<(&str, &str)> {
        let mut out = Vec::new();
        for el in self.dom.select(link_selector()) {
            if let (Some(lang), Some(href)) = (
                attr_case_insensitive(el, "hreflang"),
                attr_case_insensitive(el, "href"),
            ) {
                out.push((lang, href));
            }
        }
        out
    }
}

pub(crate) struct MetaElement<'a> {
    pub(crate) name: Option<&'a str>,
    pub(crate) property: Option<&'a str>,
    pub(crate) itemprop: Option<&'a str>,
    pub(crate) http_equiv: Option<&'a str>,
    pub(crate) content: Option<&'a str>,
}

/// Selection of HTML elements returned by [`Document::select_css`].
///
/// PHP equivalent: `Embed\QueryResult`.
#[derive(Debug, Clone)]
pub struct QueryResult<'a> {
    elements: Vec<ElementRef<'a>>,
    base_uri: &'a Url,
}

impl<'a> QueryResult<'a> {
    /// Returns the number of matched elements.
    #[must_use]
    pub fn len(&self) -> usize {
        self.elements.len()
    }

    /// Returns `true` if no elements matched.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.elements.is_empty()
    }

    /// Returns the first matched element's attribute value (when `attr` is `Some`) or inner text.
    #[must_use]
    pub fn get(&self, attr: Option<&str>) -> Option<String> {
        let first = self.elements.first()?;
        element_value(*first, attr)
    }

    /// Returns all non-empty attribute values or text contents across matched elements.
    #[must_use]
    pub fn get_all(&self, attr: Option<&str>) -> Vec<String> {
        self.elements
            .iter()
            .filter_map(|el| element_value(*el, attr))
            .filter(|v| !v.is_empty())
            .collect()
    }

    /// Returns the cleaned string value of the first matched element.
    ///
    /// PHP equivalent: `QueryResult::str($attribute = null)`.
    #[must_use]
    pub fn str(&self, attr: Option<&str>) -> Option<String> {
        let raw = self.get(attr)?;
        clean(&raw, false)
    }

    /// Returns cleaned non-empty strings across all matched elements.
    ///
    /// PHP equivalent: `QueryResult::strAll($attribute = null)`.
    #[must_use]
    pub fn str_all(&self, attr: Option<&str>) -> Vec<String> {
        self.get_all(attr)
            .into_iter()
            .filter_map(|v| clean(&v, false))
            .collect()
    }

    /// Parses the first matched element's value as an integer.
    ///
    /// PHP equivalent: `QueryResult::int($attribute = null)`.
    #[must_use]
    pub fn int(&self, attr: Option<&str>) -> Option<i64> {
        let raw = self.get(attr)?;
        parse_php_numeric_int(&raw)
    }

    /// Resolves the first matched element's value as an absolute HTTP(S) URL.
    ///
    /// PHP equivalent: `QueryResult::url($attribute = null)`.
    #[must_use]
    pub fn url(&self, attr: Option<&str>) -> Option<Url> {
        let raw = self.get(attr)?;
        if raw.is_empty() {
            return None;
        }
        resolve_uri(self.base_uri, &raw).ok()
    }
}

fn element_value(el: ElementRef<'_>, attr: Option<&str>) -> Option<String> {
    match attr {
        Some(name) => attr_case_insensitive(el, name).map(str::to_owned),
        None => Some(el.text().collect()),
    }
}

fn attr_case_insensitive<'a>(el: ElementRef<'a>, name: &str) -> Option<&'a str> {
    el.value()
        .attrs()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

pub(crate) fn parse_php_numeric_int(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(i) = trimmed.parse::<i64>() {
        return Some(i);
    }
    trimmed.parse::<f64>().ok().map(|f| f as i64)
}

/// Decodes raw HTML bytes using `Content-Type` header charset -> HTML `charset=...` -> UTF-8.
fn decode_html_bytes(bytes: &[u8], content_type: Option<&str>) -> String {
    if bytes.is_empty() {
        return String::new();
    }

    let charset_re = charset_regex();

    let mut encoding: Option<&'static Encoding> = None;
    if let Some(ct) = content_type
        && let Some(caps) = charset_re.captures(ct)
        && let Some(m) = caps.get(1)
    {
        let label = m.as_str().trim_matches(',');
        if !label.is_empty() && label != "0" {
            encoding = Encoding::for_label(label.as_bytes());
        }
    }

    if encoding.is_none() {
        // Inspect the first 4 KiB as lossy ASCII to detect `<meta charset=...>` without decoding all bytes twice.
        let prefix_len = bytes.len().min(4096);
        let head_str = String::from_utf8_lossy(&bytes[..prefix_len]);
        if let Some(caps) = charset_re.captures(&head_str)
            && let Some(m) = caps.get(1)
        {
            let label = m.as_str().trim_matches(',');
            if !label.is_empty() && label != "0" {
                encoding = Encoding::for_label(label.as_bytes());
            }
        }
    }

    match encoding {
        Some(enc) => {
            let (cow, _, _) = enc.decode(bytes);
            cow.into_owned()
        }
        None => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn charset_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // Static constant pattern; guaranteed valid.
        match Regex::new(r#"(?i)charset=(?:"|')?([^"'\s;>]+)"#) {
            Ok(re) => re,
            Err(_) => unreachable!(),
        }
    })
}

fn link_selector() -> &'static Selector {
    static SEL: OnceLock<Selector> = OnceLock::new();
    SEL.get_or_init(|| match Selector::parse("link") {
        Ok(s) => s,
        Err(_) => unreachable!(),
    })
}

fn meta_selector() -> &'static Selector {
    static SEL: OnceLock<Selector> = OnceLock::new();
    SEL.get_or_init(|| match Selector::parse("meta") {
        Ok(s) => s,
        Err(_) => unreachable!(),
    })
}

fn html_selector() -> &'static Selector {
    static SEL: OnceLock<Selector> = OnceLock::new();
    SEL.get_or_init(|| match Selector::parse("html") {
        Ok(s) => s,
        Err(_) => unreachable!(),
    })
}

fn script_selector() -> &'static Selector {
    static SEL: OnceLock<Selector> = OnceLock::new();
    SEL.get_or_init(|| match Selector::parse("script") {
        Ok(s) => s,
        Err(_) => unreachable!(),
    })
}
