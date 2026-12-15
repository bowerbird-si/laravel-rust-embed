//! Text cleaning, HTML tag rendering, URI resolution, path matching, and timestamp parsing helpers.
//!
//! PHP equivalent: `src/functions.php` (`Embed\clean`, `Embed\html`, `Embed\resolveUri`,
//! `Embed\isHttp`, `Embed\resolvePath`, `Embed\cleanPath`, `Embed\matchPath`, `Embed\getDirectory`,
//! `Embed\isEmpty`).

use jiff::Timestamp;
use jiff::civil::{Date, DateTime as CivilDateTime};
use jiff::fmt::rfc2822;
use jiff::fmt::strtime;
use url::Url;

use crate::error::EmbedError;

/// Attribute value passed to [`html`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HtmlAttr<'a> {
    /// Omitted from the rendered tag (`null` or `false` in PHP).
    Omit,
    /// Rendered as a bare boolean attribute ` name` (`true` in PHP).
    Bool(bool),
    /// Rendered as ` name="escaped"`.
    Str(&'a str),
    /// Rendered as ` name="123"`.
    Int(i64),
}

impl<'a> From<&'a str> for HtmlAttr<'a> {
    fn from(value: &'a str) -> Self {
        Self::Str(value)
    }
}

impl<'a> From<&'a String> for HtmlAttr<'a> {
    fn from(value: &'a String) -> Self {
        Self::Str(value.as_str())
    }
}

impl From<bool> for HtmlAttr<'_> {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for HtmlAttr<'_> {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl<'a> From<Option<&'a str>> for HtmlAttr<'a> {
    fn from(value: Option<&'a str>) -> Self {
        match value {
            Some(s) => Self::Str(s),
            None => Self::Omit,
        }
    }
}

impl From<Option<i64>> for HtmlAttr<'_> {
    fn from(value: Option<i64>) -> Self {
        match value {
            Some(v) => Self::Int(v),
            None => Self::Omit,
        }
    }
}

/// Cleans and normalizes extracted text or HTML.
///
/// When `allow_html` is `false`, HTML entities are decoded, `<` followed by a digit, whitespace,
/// `=`, or end-of-string is preserved (matching `embed/embed` issue #372), HTML tags and comments
/// are stripped, and all Unicode whitespace runs are collapsed to a single ASCII space.
/// Returns `None` if the cleaned result is empty.
///
/// PHP equivalent: `Embed\clean($value, $allowHTML = false)`.
#[must_use]
pub fn clean(value: &str, allow_html: bool) -> Option<String> {
    let trimmed = value.trim();
    let working = if allow_html {
        trimmed.to_owned()
    } else {
        let decoded = html_escape::decode_html_entities(trimmed);
        // Protect `<` when followed by digit, ASCII whitespace, `=`, or end-of-string,
        // matching PHP's `preg_replace('/<(?=[\d\s=]|$)/', "\u{E000}", $value)`.
        let mut protected = String::with_capacity(decoded.len());
        let mut chars = decoded.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '<' {
                let keep = match chars.peek().copied() {
                    None => true,
                    Some(next) => next.is_ascii_digit() || next.is_ascii_whitespace() || next == '=',
                };
                if keep {
                    protected.push('\u{E000}');
                } else {
                    protected.push('<');
                }
            } else {
                protected.push(ch);
            }
        }
        let stripped = strip_html_tags(&protected);
        stripped.replace('\u{E000}', "<")
    };

    let collapsed = collapse_whitespace(&working);
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

/// PHP `strip_tags`-compatible tag/comment stripper (bounded single-pass state machine).
fn strip_html_tags(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            // Comment `<!-- ... -->`
            if bytes[i..].starts_with(b"<!--") {
                if let Some(end) = find_subslice(&bytes[i + 4..], b"-->") {
                    i += 4 + end + 3;
                    continue;
                }
                break;
            }
            // PHP / processing instruction `<? ... ?>`
            if bytes[i..].starts_with(b"<?") {
                if let Some(end) = find_subslice(&bytes[i + 2..], b"?>") {
                    i += 2 + end + 2;
                    continue;
                }
                break;
            }
            // Standard HTML tag `<...>` respecting quoted attributes.
            let mut j = i + 1;
            let mut quote: Option<u8> = None;
            let mut closed = false;
            while j < bytes.len() {
                let b = bytes[j];
                match quote {
                    Some(q) => {
                        if b == q {
                            quote = None;
                        }
                    }
                    None => {
                        if b == b'"' || b == b'\'' {
                            quote = Some(b);
                        } else if b == b'>' {
                            closed = true;
                            j += 1;
                            break;
                        }
                    }
                }
                j += 1;
            }
            if closed {
                i = j;
                continue;
            }
            // Unclosed `<` drops remainder just like PHP's `strip_tags`.
            break;
        }

        // Advance one valid UTF-8 char.
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn collapse_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_ws = false;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Builds an HTML tag string matching PHP's `Embed\html($tagName, $attributes, $content)`.
///
/// Escapes `&`, `<`, `>`, and `"` in attribute values (matching PHP's `htmlspecialchars` default
/// flags `ENT_QUOTES | ENT_SUBSTITUTE | ENT_HTML401`, where `'` is also escaped as `&#039;` in
/// PHP 8.1+ `htmlspecialchars`!).
#[must_use]
pub fn html(tag_name: &str, attributes: &[(&str, HtmlAttr<'_>)], content: Option<&str>) -> String {
    let mut out = String::with_capacity(64);
    out.push('<');
    out.push_str(tag_name);

    for (name, value) in attributes {
        match value {
            HtmlAttr::Omit | HtmlAttr::Bool(false) => {}
            HtmlAttr::Bool(true) => {
                out.push(' ');
                out.push_str(name);
            }
            HtmlAttr::Str(s) => {
                out.push(' ');
                out.push_str(name);
                out.push_str("=\"");
                push_htmlspecialchars(&mut out, s);
                out.push('"');
            }
            HtmlAttr::Int(v) => {
                out.push(' ');
                out.push_str(name);
                out.push_str("=\"");
                out.push_str(&v.to_string());
                out.push('"');
            }
        }
    }

    if tag_name == "img" {
        out.push_str(" />");
    } else {
        out.push('>');
        if let Some(inner) = content {
            out.push_str(inner);
        }
        out.push_str("</");
        out.push_str(tag_name);
        out.push('>');
    }
    out
}

fn push_htmlspecialchars(out: &mut String, value: &str) {
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            other => out.push(other),
        }
    }
}

/// Returns `true` if `uri` has an `http:` or `https:` scheme, or has no scheme (relative URI).
///
/// Rejects schemes such as `mailto:`, `tel:`, `data:`, `javascript:`, `ftp:`, and `file:`.
///
/// PHP equivalent: `Embed\isHttp($uri)`.
#[must_use]
pub fn is_http(uri: &str) -> bool {
    if let Some(colon) = uri.find(':') {
        let prefix = &uri[..colon];
        if !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return prefix.eq_ignore_ascii_case("http") || prefix.eq_ignore_ascii_case("https");
        }
    }
    true
}

/// Resolves `target` (relative, protocol-relative, or absolute HTTP(S) URI) against `base`.
///
/// Preserves the base host/port for relative paths, collapses repeated slashes, strips
/// `;jsessionid=...` suffixes, and removes fragments.
///
/// PHP equivalent: `Embed\resolveUri($base, $uri)` and `Extractor::resolveUri()`.
///
/// # Errors
///
/// Returns [`EmbedError::InvalidUrl`] when `target` uses a non-HTTP(S) scheme or cannot be parsed.
pub fn resolve_uri(base: &Url, target: &str) -> Result<Url, EmbedError> {
    let cleaned_target = target.replace(['\t', '\r', '\n'], "");
    let cleaned_target = cleaned_target.trim();
    if cleaned_target.is_empty() {
        return Err(EmbedError::InvalidUrl {
            message: "URI string is empty".to_owned(),
        });
    }
    if !is_http(cleaned_target) {
        return Err(EmbedError::InvalidUrl {
            message: format!("URI string must use http or https scheme ({cleaned_target})"),
        });
    }

    let mut resolved = if cleaned_target.starts_with("//") {
        let full = format!("{}:{cleaned_target}", base.scheme());
        Url::parse(&full).map_err(|err| EmbedError::InvalidUrl {
            message: err.to_string(),
        })?
    } else if has_http_scheme(cleaned_target) {
        Url::parse(cleaned_target).map_err(|err| EmbedError::InvalidUrl {
            message: err.to_string(),
        })?
    } else {
        // Split path / query / fragment manually so our path resolution matches PHP's resolvePath.
        let without_frag = cleaned_target
            .split_once('#')
            .map_or(cleaned_target, |(left, _)| left);
        let (rel_path, rel_query) = match without_frag.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (without_frag, None),
        };
        let new_path = resolve_path(base.path(), rel_path);
        let mut next = base.clone();
        next.set_path(&new_path);
        next.set_query(rel_query);
        next
    };

    let cleaned_path = clean_path(Some(resolved.path()));
    resolved.set_path(&cleaned_path);
    resolved.set_fragment(None);
    Ok(resolved)
}

fn has_http_scheme(uri: &str) -> bool {
    let lower_prefix = uri.get(..8).unwrap_or(uri).to_ascii_lowercase();
    lower_prefix.starts_with("http://") || lower_prefix.starts_with("https://")
}

/// Resolves a relative path against a base path, normalizing `.` and `..` segments.
///
/// PHP equivalent: `Embed\resolvePath($base, $path)`.
#[must_use]
pub fn resolve_path(base: &str, path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    if path.starts_with('/') {
        return path.to_owned();
    }

    let base_dir = if base.ends_with('/') {
        base
    } else if let Some(pos) = base.rfind('/') {
        &base[..pos]
    } else {
        ""
    };

    let combined = format!("{base_dir}/{path}");
    let mut absolutes: Vec<&str> = Vec::new();
    for part in combined.split('/').filter(|s| !s.is_empty()) {
        if part == "." {
            continue;
        }
        if part == ".." {
            absolutes.pop();
            continue;
        }
        absolutes.push(part);
    }

    format!("/{}", absolutes.join("/"))
}

/// Normalizes a URL path: collapses repeated `/` into a single `/` and strips `;jsessionid=...`.
///
/// PHP equivalent: `Embed\cleanPath($path)`.
#[must_use]
pub fn clean_path(path: Option<&str>) -> String {
    let Some(raw) = path else {
        return "/".to_owned();
    };
    if raw.is_empty() {
        return "/".to_owned();
    }

    let mut collapsed = String::with_capacity(raw.len());
    let mut prev_slash = false;
    for ch in raw.chars() {
        if ch == '/' {
            if !prev_slash {
                collapsed.push('/');
                prev_slash = true;
            }
        } else {
            collapsed.push(ch);
            prev_slash = false;
        }
    }

    if let Some(idx) = collapsed.to_ascii_lowercase().find(";jsessionid=") {
        collapsed.truncate(idx);
    }

    if collapsed.is_empty() {
        "/".to_owned()
    } else {
        collapsed
    }
}

/// Case-insensitive wildcard matcher where `*` matches any sequence of characters (linear-time DP).
///
/// PHP equivalent: `Embed\matchPath($pattern, $subject)`.
#[must_use]
pub fn match_path(pattern: &str, subject: &str) -> bool {
    let p: Vec<char> = pattern.chars().map(|c| c.to_ascii_lowercase()).collect();
    let s: Vec<char> = subject.chars().map(|c| c.to_ascii_lowercase()).collect();

    let (mut pi, mut si) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while si < s.len() {
        if pi < p.len() && p[pi] == s[si] {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = si;
            pi += 1;
        } else if let Some(star) = star_idx {
            pi = star + 1;
            match_idx += 1;
            si = match_idx;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }

    pi == p.len()
}

/// Returns the `position`-th 0-indexed directory segment after the leading `/` of `path`.
///
/// PHP equivalent: `Embed\getDirectory($path, $position)`.
#[must_use]
pub fn get_directory(path: &str, position: usize) -> Option<&str> {
    path.split('/').nth(position + 1)
}

/// Returns `true` if `value` is empty, `"0"`, or `"undefined"`.
///
/// PHP equivalent: `Embed\isEmpty(...)` for string values.
#[must_use]
pub fn is_empty_value(value: &str) -> bool {
    value.is_empty() || value == "0" || value == "undefined"
}

/// Parses a date/time string or Unix timestamp into a UTC [`jiff::Timestamp`].
///
/// Matches PHP's `ApiTrait::time()`: supports RFC 3339 / ISO 8601, RFC 2822, SQL timestamps,
/// plain `YYYY-MM-DD`, common English dates, and all-digit Unix timestamps, rejecting timestamps
/// `<= 0`.
#[must_use]
pub fn parse_time(raw: &str) -> Option<Timestamp> {
    let s = clean(raw, false)?;

    // All-digit Unix timestamp (matching PHP's `ctype_digit` fallback and `date_create` handling).
    if s.bytes().all(|b| b.is_ascii_digit()) {
        let ts: i64 = s.parse().ok()?;
        if ts > 0 {
            return Timestamp::from_second(ts).ok();
        }
        return None;
    }

    if let Ok(ts) = s.parse::<Timestamp>() {
        return (ts.as_second() > 0).then_some(ts);
    }

    if let Ok(zdt) = rfc2822::parse(&s) {
        let ts = zdt.timestamp();
        return (ts.as_second() > 0).then_some(ts);
    }

    // Formats with explicit numeric offset.
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%Y-%m-%d %H:%M:%S%z",
        "%d %b %Y %H:%M:%S %z",
    ] {
        if let Ok(broken) = strtime::parse(fmt, &s)
            && let Ok(ts) = broken.to_timestamp()
        {
            return (ts.as_second() > 0).then_some(ts);
        }
    }

    // Naive date-time formats interpreted as UTC.
    for fmt in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
        "%Y/%m/%d %H:%M:%S",
        "%b %d, %Y %H:%M:%S",
        "%B %d, %Y %H:%M:%S",
    ] {
        if let Ok(cdt) = CivilDateTime::strptime(fmt, &s)
            && let Ok(ts) = jiff::tz::Offset::UTC.to_timestamp(cdt)
        {
            return (ts.as_second() > 0).then_some(ts);
        }
    }

    // Date-only formats interpreted as 00:00:00 UTC.
    for fmt in ["%Y-%m-%d", "%Y/%m/%d", "%B %d, %Y", "%b %d, %Y"] {
        if let Ok(d) = Date::strptime(fmt, &s)
            && let Ok(ts) = jiff::tz::Offset::UTC.to_timestamp(d.at(0, 0, 0, 0))
        {
            return (ts.as_second() > 0).then_some(ts);
        }
    }

    None
}

/// Encodes query parameters using PHP `http_build_query` (`application/x-www-form-urlencoded`,
/// RFC 1738 / `+` for space) semantics.
#[must_use]
pub fn encode_query_params(params: &[(String, String)]) -> String {
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    for (k, v) in params {
        serializer.append_pair(k, v);
    }
    serializer.finish()
}

/// Decodes query string pairs preserving insertion order (last wins for duplicate keys, matching
/// PHP's `parse_str` for scalar query parameters).
#[must_use]
pub fn decode_query_params(query: &str) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (k, v) in form_urlencoded::parse(query.as_bytes()) {
        let key = k.into_owned();
        let val = v.into_owned();
        if let Some(existing) = pairs.iter_mut().find(|(ek, _)| ek == &key) {
            existing.1 = val;
        } else {
            pairs.push((key, val));
        }
    }
    pairs
}

/// Formats a `Url` matching PHP PSR-7 `UriInterface::__toString()` conventions (avoiding a
/// trailing `/` on bare origins when the original URL had no path, when appropriate).
#[must_use]
pub fn format_uri_origin(url: &Url) -> String {
    let mut out = format!("{}://{}", url.scheme(), url.host_str().unwrap_or_default());
    if let Some(port) = url.port() {
        out.push(':');
        out.push_str(&port.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_preserves_non_tag_less_than() {
        assert_eq!(
            clean("Brytere =&lt;250A | Shop", false).as_deref(),
            Some("Brytere =<250A | Shop")
        );
        assert_eq!(
            clean("1 < 2 and 3 &lt;= 4", false).as_deref(),
            Some("1 < 2 and 3 <= 4")
        );
        assert_eq!(
            clean("<b>Bold</b> <img src=\"x\"/>text<!-- c -->", false).as_deref(),
            Some("Bold text")
        );
    }

    #[test]
    fn match_path_handles_wildcards_case_insensitively() {
        assert!(match_path("/*/*/blob/*", "/Acme/Repo/BLOB/main/a.geojson"));
        assert!(!match_path("/details/*", "/about/item"));
    }
}
