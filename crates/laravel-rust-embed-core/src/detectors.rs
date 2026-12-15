//! Built-in metadata detectors (19 detectors matching `embed/embed` v4.8.1) and custom detector
//! extensibility.
//!
//! PHP equivalent: `src/Detectors/*`.

use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

use jiff::Timestamp;
use jiff::civil::Date;
use regex::Regex;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::document::Document;
use crate::embed_code::EmbedCode;
use crate::helpers::{HtmlAttr, clean, format_uri_origin, html, is_empty_value, resolve_uri};
use crate::http::HttpResponse;
use crate::jsonld::LinkedData;
use crate::metas::Metas;
use crate::oembed::OEmbed;

/// CMS constants matching `Embed\Detectors\Cms`.
pub const CMS_BLOGSPOT: &str = "blogspot";
/// WordPress CMS identifier.
pub const CMS_WORDPRESS: &str = "wordpress";
/// MediaWiki CMS identifier.
pub const CMS_MEDIAWIKI: &str = "mediawiki";
/// OpenNemas CMS identifier.
pub const CMS_OPENNEMAS: &str = "opennemas";

const FEED_TYPES: &[&str] = &[
    "application/atom+xml",
    "application/json",
    "application/rdf+xml",
    "application/rss+xml",
    "application/xml",
    "text/xml",
];

const HLS_TYPES: &[&str] = &["application/x-mpegurl", "application/vnd.apple.mpegurl"];

/// Complete extracted metadata snapshot for a URL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Metadata {
    /// Page or media title.
    pub title: Option<String>,
    /// Summary or description.
    pub description: Option<String>,
    /// Canonical or effective URL.
    pub url: String,
    /// Embeddable HTML markup and dimensions, when available.
    pub code: Option<EmbedCode>,
    /// Primary preview image URL.
    pub image: Option<String>,
    /// Author display name or handle.
    pub author_name: Option<String>,
    /// Author profile URL.
    pub author_url: Option<String>,
    /// Site or provider display name.
    pub provider_name: String,
    /// Site or provider origin URL.
    pub provider_url: String,
    /// Favicon URL (defaults to `/favicon.ico`).
    pub favicon: String,
    /// Larger touch/app icon URL, when declared.
    pub icon: Option<String>,
    /// Discovered RSS/Atom/JSON/XML feed URLs.
    pub feeds: Vec<String>,
    /// Deduplicated lowercase keywords/tags.
    pub keywords: Vec<String>,
    /// Primary document language.
    pub language: Option<String>,
    /// Alternate language URLs keyed by `hreflang`.
    pub languages: BTreeMap<String, String>,
    /// License URL or copyright string.
    pub license: Option<String>,
    /// Detected CMS (`"blogspot"`, `"wordpress"`, `"mediawiki"`, `"opennemas"`).
    pub cms: Option<String>,
    /// Publication timestamp in UTC.
    pub published_time: Option<Timestamp>,
    /// Target URL from `<meta http-equiv="refresh">`, if present.
    pub redirect: Option<String>,
    /// Discovered oEmbed endpoint URL, if any.
    pub oembed_endpoint: Option<String>,
}

/// Read-only view of base extracted inputs passed to detectors and adapters.
pub(crate) struct DetectorContext<'a> {
    pub(crate) uri: &'a Url,
    pub(crate) request_uri: &'a Url,
    pub(crate) response: &'a HttpResponse,
    pub(crate) document: &'a Document,
    pub(crate) metas: &'a Metas,
    pub(crate) oembed: &'a OEmbed,
    pub(crate) linked_data: &'a LinkedData,
    pub(crate) mastodon_iframe: bool,
    pub(crate) twitch_parent: Option<&'a str>,
}

/// Base detector: `Title`. PHP: `Embed\Detectors\Title`.
#[must_use]
pub(crate) fn detect_title(ctx: &DetectorContext<'_>) -> Option<String> {
    if let Some(t) = ctx.oembed.str("title")
        && !t.trim().is_empty()
    {
        return Some(t);
    }
    if let Some(t) = ctx.metas.str(&[
        "og:title",
        "twitter:title",
        "lp:title",
        "dcterms.title",
        "article:title",
        "headline",
        "article.headline",
        "parsely-title",
    ]) && !t.trim().is_empty()
    {
        return Some(t);
    }
    ctx.document.head_title()
}

/// Base detector: `Description`. PHP: `Embed\Detectors\Description`.
#[must_use]
pub(crate) fn detect_description(ctx: &DetectorContext<'_>) -> Option<String> {
    if let Some(d) = ctx.oembed.str("description")
        && !d.trim().is_empty()
    {
        return Some(d);
    }
    if let Some(d) = ctx.metas.str(&[
        "og:description",
        "twitter:description",
        "lp:description",
        "description",
        "article:description",
        "dcterms.description",
        "sailthru.description",
        "excerpt",
        "article.summary",
    ]) && !d.trim().is_empty()
    {
        return Some(d);
    }
    ctx.linked_data.str(&["description"])
}

/// Base detector: `Url`. PHP: `Embed\Detectors\Url`.
#[must_use]
pub(crate) fn detect_url(ctx: &DetectorContext<'_>) -> Url {
    if let Some(u) = ctx.oembed.url("url") {
        return u;
    }
    if let Some(u) = ctx.oembed.url("web_page") {
        return u;
    }
    ctx.uri.clone()
}

/// Base detector: `Code`. PHP: `Embed\Detectors\Code`.
#[must_use]
pub(crate) fn detect_code(ctx: &DetectorContext<'_>) -> Option<EmbedCode> {
    if let Some(c) = detect_code_from_oembed(ctx) {
        return Some(c);
    }
    if let Some(c) = detect_code_from_opengraph(ctx) {
        return Some(c);
    }
    if let Some(c) = detect_code_from_twitter(ctx) {
        return Some(c);
    }
    detect_code_from_content_type(ctx)
}

fn detect_code_from_oembed(ctx: &DetectorContext<'_>) -> Option<EmbedCode> {
    let Some(embed_html) = ctx.oembed.html("html") else {
        return detect_code_from_oembed_photo(ctx);
    };

    if ctx.mastodon_iframe
        && let Some(iframe) = detect_mastodon_iframe(&embed_html, ctx.oembed.int("width"), ctx.uri)
    {
        return Some(iframe);
    }

    Some(EmbedCode::new(
        embed_html,
        ctx.oembed.int("width"),
        ctx.oembed.int("height"),
    ))
}

fn detect_mastodon_iframe(embed_html: &str, width: Option<i64>, page_uri: &Url) -> Option<EmbedCode> {
    static BLOCKQUOTE_RE: OnceLock<Regex> = OnceLock::new();
    static EMBED_URL_RE: OnceLock<Regex> = OnceLock::new();

    let bq_re = BLOCKQUOTE_RE.get_or_init(|| {
        match Regex::new(r#"(?i)<blockquote\b[^>]*\bclass="[^"]*\bmastodon-embed\b[^"]*"[^>]*>"#) {
            Ok(r) => r,
            Err(_) => unreachable!(),
        }
    });
    let url_re = EMBED_URL_RE.get_or_init(|| match Regex::new(r#"(?i)\bdata-embed-url="([^"]+)""#) {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });

    let tag = bq_re.find(embed_html)?.as_str();
    let raw_src = url_re.captures(tag)?.get(1)?.as_str();
    let decoded = html_escape::decode_html_entities(raw_src);
    let parsed = Url::parse(&decoded).ok()?;

    if parsed.scheme() != "https" {
        return None;
    }
    let src_host = parsed.host_str()?;
    let page_host = page_uri.host_str()?;
    if !src_host.eq_ignore_ascii_case(page_host) {
        return None;
    }
    if !parsed.path().ends_with("/embed") {
        return None;
    }

    let w = match width {
        Some(v) if v > 0 => v,
        _ => 400,
    };

    let code = html(
        "iframe",
        &[
            ("src", HtmlAttr::Str(&decoded)),
            ("class", HtmlAttr::Str("mastodon-embed")),
            ("style", HtmlAttr::Str("max-width: 100%; border: 0")),
            ("width", HtmlAttr::Int(w)),
            (
                "sandbox",
                HtmlAttr::Str("allow-scripts allow-same-origin allow-popups allow-popups-to-escape-sandbox"),
            ),
            ("allowfullscreen", HtmlAttr::Str("allowfullscreen")),
            ("loading", HtmlAttr::Str("lazy")),
        ],
        None,
    );

    Some(EmbedCode::new(code, Some(w), None))
}

fn detect_code_from_oembed_photo(ctx: &DetectorContext<'_>) -> Option<EmbedCode> {
    if ctx.oembed.str("type").as_deref() != Some("photo") {
        return None;
    }
    let url = ctx.oembed.url("url")?;
    let width = ctx.oembed.int("width");
    let height = ctx.oembed.int("height");
    let title = ctx.oembed.str("title");

    let code = html(
        "img",
        &[
            ("src", HtmlAttr::Str(url.as_str())),
            ("alt", HtmlAttr::from(title.as_deref())),
            ("width", HtmlAttr::from(width)),
            ("height", HtmlAttr::from(height)),
        ],
        None,
    );

    Some(EmbedCode::new(code, width, height))
}

fn detect_code_from_opengraph(ctx: &DetectorContext<'_>) -> Option<EmbedCode> {
    let url = ctx
        .metas
        .url(&["og:video:secure_url", "og:video:url", "og:video"])?;

    let ext = url
        .path()
        .rsplit('/')
        .next()
        .and_then(|seg| seg.rsplit_once('.'))
        .map(|(_, e)| e.to_owned())
        .filter(|e| !e.is_empty());

    let video_type = ext.or_else(|| ctx.metas.str(&["og:video_type"]));
    let declared_type = ctx
        .metas
        .str(&["og:video:type"])
        .unwrap_or_default()
        .to_ascii_lowercase();

    if video_type
        .as_deref()
        .is_some_and(|t| t.eq_ignore_ascii_case("m3u8"))
        || HLS_TYPES.contains(&declared_type.as_str())
    {
        return None;
    }

    let width = ctx.metas.int(&["twitter:player:width"]);
    let height = ctx.metas.int(&["twitter:player:height"]);

    let lower_type = video_type.as_deref().map(str::to_ascii_lowercase);
    let code = match lower_type.as_deref() {
        Some("swf" | "application/x-shockwave-flash") => return None,
        Some("application/x-mpegurl" | "application/vnd.apple.mpegurl") => return None,
        Some(
            "mp4" | "ogg" | "ogv" | "webm" | "application/mp4" | "video/mp4" | "video/ogg" | "video/ogv"
            | "video/webm",
        ) => html(
            "video",
            &[
                ("src", HtmlAttr::Str(url.as_str())),
                ("width", HtmlAttr::from(width)),
                ("height", HtmlAttr::from(height)),
            ],
            None,
        ),
        _ => html(
            "iframe",
            &[
                ("src", HtmlAttr::Str(url.as_str())),
                ("frameborder", HtmlAttr::Int(0)),
                ("width", HtmlAttr::from(width)),
                ("height", HtmlAttr::from(height)),
                ("allowTransparency", HtmlAttr::Str("true")),
            ],
            None,
        ),
    };

    Some(EmbedCode::new(code, width, height))
}

fn detect_code_from_twitter(ctx: &DetectorContext<'_>) -> Option<EmbedCode> {
    let url = ctx.metas.url(&["twitter:player"])?;
    let width = ctx.metas.int(&["twitter:player:width"]);
    let height = ctx.metas.int(&["twitter:player:height"]);

    let code = html(
        "iframe",
        &[
            ("src", HtmlAttr::Str(url.as_str())),
            ("frameborder", HtmlAttr::Int(0)),
            ("width", HtmlAttr::from(width)),
            ("height", HtmlAttr::from(height)),
            ("allowTransparency", HtmlAttr::Str("true")),
        ],
        None,
    );

    Some(EmbedCode::new(code, width, height))
}

fn detect_code_from_content_type(ctx: &DetectorContext<'_>) -> Option<EmbedCode> {
    let content_type = ctx.response.header("content-type")?;
    let lower = content_type.to_ascii_lowercase();
    if lower.contains("text") || lower.contains("html") || lower.contains("json") {
        return None;
    }

    let url = ctx.uri.as_str();
    let code = if content_type.starts_with("video/") || content_type == "application/mp4" {
        html(
            "video",
            &[("src", HtmlAttr::Str(url)), ("controls", HtmlAttr::Bool(true))],
            None,
        )
    } else if content_type.starts_with("audio/") {
        html(
            "audio",
            &[("src", HtmlAttr::Str(url)), ("controls", HtmlAttr::Bool(true))],
            None,
        )
    } else if content_type.starts_with("image/") {
        html("img", &[("src", HtmlAttr::Str(url))], None)
    } else {
        return None;
    };

    Some(EmbedCode::new(code, None, None))
}

/// Base detector: `Image`. PHP: `Embed\Detectors\Image`.
#[must_use]
pub(crate) fn detect_image(ctx: &DetectorContext<'_>) -> Option<Url> {
    for key in ["image", "thumbnail", "thumbnail_url"] {
        if let Some(u) = ctx.oembed.url(key) {
            return Some(u);
        }
    }
    if let Some(u) = ctx.metas.url(&[
        "og:image",
        "og:image:url",
        "og:image:secure_url",
        "twitter:image",
        "twitter:image:src",
        "lp:image",
    ]) {
        return Some(u);
    }
    if let Some(u) = ctx.document.link("image_src", &[]) {
        return Some(u);
    }
    if let Some(u) = ctx.linked_data.url(&["image.url"]) {
        return Some(u);
    }
    if let Some(ct) = ctx.response.header("content-type")
        && ct.starts_with("image/")
    {
        return Some(ctx.uri.clone());
    }
    None
}

/// Base detector: `AuthorName`. PHP: `Embed\Detectors\AuthorName`.
#[must_use]
pub(crate) fn detect_author_name(ctx: &DetectorContext<'_>) -> Option<String> {
    if let Some(a) = ctx.oembed.str("author_name")
        && !a.trim().is_empty()
    {
        return Some(a);
    }
    ctx.metas.str(&[
        "article:author",
        "book:author",
        "sailthru.author",
        "lp.article:author",
        "twitter:creator",
        "dcterms.creator",
        "author",
    ])
}

/// Base detector: `AuthorUrl`. PHP: `Embed\Detectors\AuthorUrl`.
#[must_use]
pub(crate) fn detect_author_url(ctx: &DetectorContext<'_>) -> Option<Url> {
    if let Some(u) = ctx.oembed.url("author_url") {
        return Some(u);
    }
    let user = ctx.metas.str(&["twitter:creator"])?;
    let trimmed = user.trim_start_matches('@');
    Url::parse(&format!("https://twitter.com/{trimmed}")).ok()
}

/// Base detector: `ProviderName`. PHP: `Embed\Detectors\ProviderName`.
#[must_use]
pub(crate) fn detect_provider_name(ctx: &DetectorContext<'_>) -> String {
    if let Some(p) = ctx.oembed.str("provider_name")
        && !p.trim().is_empty()
    {
        return p;
    }
    if let Some(p) = ctx.metas.str(&[
        "og:site_name",
        "dcterms.publisher",
        "publisher",
        "article:publisher",
    ]) && !p.trim().is_empty()
    {
        return p;
    }
    if let Some(p) = ctx.metas.str(&["application-name", "apple-mobile-web-app-title"])
        && !p.trim().is_empty()
    {
        return p;
    }

    let fallback = provider_name_from_host(ctx.uri.host_str().unwrap_or_default());
    ucfirst(&fallback)
}

fn provider_name_from_host(host: &str) -> String {
    static WWW_RE: OnceLock<Regex> = OnceLock::new();
    let re = WWW_RE.get_or_init(|| match Regex::new(r"(?i)^www\d*\.") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    let stripped = re.replace(host, "");
    let parts: Vec<&str> = stripped.split('.').rev().collect();
    match parts.len() {
        0 => String::new(),
        1 => parts[0].to_owned(),
        2 => parts[1].to_owned(),
        _ => {
            let two_part_tld = format!("{}.{}", parts[1], parts[0]);
            // Check whether `parts[1].parts[0]` is a known public suffix (matching PHP's suffix.php).
            if is_two_part_public_suffix(&two_part_tld) {
                parts[2].to_owned()
            } else {
                parts[1].to_owned()
            }
        }
    }
}

fn is_two_part_public_suffix(tld: &str) -> bool {
    let probe = format!("example.{tld}");
    if let Some(suffix) = psl::suffix(probe.as_bytes())
        && let Ok(suffix_str) = std::str::from_utf8(suffix.as_bytes())
    {
        return suffix_str.eq_ignore_ascii_case(tld);
    }
    false
}

fn ucfirst(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => {
            let mut out = String::with_capacity(s.len());
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
            out
        }
    }
}

/// Base detector: `ProviderUrl`. PHP: `Embed\Detectors\ProviderUrl`.
#[must_use]
pub(crate) fn detect_provider_url(ctx: &DetectorContext<'_>) -> String {
    if let Some(u) = ctx.oembed.url("provider_url") {
        return u.to_string();
    }
    if let Some(u) = ctx.metas.url(&["og:website"]) {
        return u.to_string();
    }
    format_uri_origin(ctx.uri)
}

/// Base detector: `Favicon`. PHP: `Embed\Detectors\Favicon`.
#[must_use]
pub(crate) fn detect_favicon(ctx: &DetectorContext<'_>) -> Url {
    if let Some(u) = ctx.document.link("shortcut icon", &[]) {
        return u;
    }
    if let Some(u) = ctx.document.link("icon", &[]) {
        return u;
    }
    let mut fallback = ctx.uri.clone();
    fallback.set_path("/favicon.ico");
    fallback.set_query(None);
    fallback.set_fragment(None);
    fallback
}

/// Base detector: `Icon`. PHP: `Embed\Detectors\Icon`.
#[must_use]
pub(crate) fn detect_icon(ctx: &DetectorContext<'_>) -> Option<Url> {
    if let Some(u) = ctx.document.link("apple-touch-icon-precomposed", &[]) {
        return Some(u);
    }
    if let Some(u) = ctx.document.link("apple-touch-icon", &[]) {
        return Some(u);
    }
    for size in ["144x144", "96x96", "48x48"] {
        if let Some(u) = ctx.document.link("icon", &[("sizes", size)]) {
            return Some(u);
        }
    }
    None
}

/// Base detector: `Feeds`. PHP: `Embed\Detectors\Feeds`.
#[must_use]
pub(crate) fn detect_feeds(ctx: &DetectorContext<'_>) -> Vec<Url> {
    let mut feeds = Vec::new();
    for ty in FEED_TYPES {
        if let Some(href) = ctx.document.link("alternate", &[("type", ty)]) {
            feeds.push(href);
        }
    }
    feeds
}

/// Base detector: `Keywords`. PHP: `Embed\Detectors\Keywords`.
#[must_use]
pub(crate) fn detect_keywords(ctx: &DetectorContext<'_>) -> Vec<String> {
    let mut raw_tags: Vec<String> = Vec::new();
    let meta_keys = [
        "keywords",
        "og:video:tag",
        "og:article:tag",
        "og:video:tag",
        "og:book:tag",
        "lp.article:section",
        "dcterms.subject",
    ];

    for key in meta_keys {
        let values = ctx.metas.str_all(&[key]);
        if !values.is_empty() {
            split_keywords(&values, &mut raw_tags);
        }
    }

    let ld_values = ctx.linked_data.str_all(&["keywords"]);
    if !ld_values.is_empty() {
        split_keywords(&ld_values, &mut raw_tags);
    }

    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for tag in raw_tags {
        let lower = tag.to_lowercase();
        if lower.is_empty() || lower == "0" {
            continue;
        }
        if seen.insert(lower.clone()) {
            result.push(lower);
        }
    }
    result
}

fn split_keywords(values: &[String], out: &mut Vec<String>) {
    for val in values {
        for part in val.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() || trimmed == "0" || trimmed.ends_with("...") {
                continue;
            }
            out.push(trimmed.to_owned());
        }
    }
}

/// Base detector: `Language`. PHP: `Embed\Detectors\Language`.
#[must_use]
pub(crate) fn detect_language(ctx: &DetectorContext<'_>) -> Option<String> {
    if let Some(l) = ctx.document.html_attr("lang")
        && !l.trim().is_empty()
    {
        return Some(l);
    }
    if let Some(l) = ctx.document.html_attr("xml:lang")
        && !l.trim().is_empty()
    {
        return Some(l);
    }
    if let Some(l) = ctx.metas.str(&["language", "lang", "og:locale", "dc:language"])
        && !l.trim().is_empty()
    {
        return Some(l);
    }
    for meta in ctx.document.meta_elements() {
        if meta
            .http_equiv
            .is_some_and(|he| he.eq_ignore_ascii_case("content-language"))
            && let Some(content) = meta.content
            && let Some(cleaned) = clean(content, false)
            && !cleaned.trim().is_empty()
        {
            return Some(cleaned);
        }
    }
    ctx.linked_data.str(&["inLanguage"])
}

/// Base detector: `Languages`. PHP: `Embed\Detectors\Languages`.
#[must_use]
pub(crate) fn detect_languages(ctx: &DetectorContext<'_>) -> BTreeMap<String, Url> {
    let mut langs = BTreeMap::new();
    for (lang, href) in ctx.document.hreflang_links() {
        if is_empty_value(lang) || is_empty_value(href) {
            continue;
        }
        if let Ok(url) = resolve_uri(ctx.uri, href) {
            langs.insert(lang.to_owned(), url);
        }
    }
    langs
}

/// Base detector: `License`. PHP: `Embed\Detectors\License`.
#[must_use]
pub(crate) fn detect_license(ctx: &DetectorContext<'_>) -> Option<String> {
    ctx.oembed
        .str("license_url")
        .or_else(|| ctx.metas.str(&["copyright"]))
}

/// Base detector: `Cms`. PHP: `Embed\Detectors\Cms`.
#[must_use]
pub(crate) fn detect_cms(ctx: &DetectorContext<'_>) -> Option<String> {
    let host = ctx.uri.host_str().unwrap_or_default();
    if host.contains(".blogspot.com") {
        return Some(CMS_BLOGSPOT.to_owned());
    }
    if host.contains(".wordpress.com") {
        return Some(CMS_WORDPRESS.to_owned());
    }

    for meta in ctx.document.meta_elements() {
        if meta.name.is_some_and(|n| n.eq_ignore_ascii_case("generator"))
            && let Some(content) = meta.content
            && let Some(cleaned) = clean(content, false)
        {
            let lower = cleaned.to_ascii_lowercase();
            if lower == "blogger" {
                return Some(CMS_BLOGSPOT.to_owned());
            }
            if lower.starts_with("mediawiki") {
                return Some(CMS_MEDIAWIKI.to_owned());
            }
            if lower.starts_with("wordpress") {
                return Some(CMS_WORDPRESS.to_owned());
            }
            if lower.starts_with("opennemas") {
                return Some(CMS_OPENNEMAS.to_owned());
            }
        }
    }

    None
}

/// Base detector: `PublishedTime`. PHP: `Embed\Detectors\PublishedTime`.
#[must_use]
pub(crate) fn detect_published_time(ctx: &DetectorContext<'_>) -> Option<Timestamp> {
    if let Some(t) = ctx.oembed.time("pubdate") {
        return Some(t);
    }
    if let Some(t) = ctx.metas.time(&[
        "article:published_time",
        "created",
        "date",
        "datepublished",
        "music:release_date",
        "video:release_date",
        "newsrepublic:publish_date",
    ]) {
        return Some(t);
    }
    if let Some(t) = ctx.linked_data.time(&["pagePublished", "datePublished"]) {
        return Some(t);
    }
    if let Some(t) = detect_published_time_from_path(ctx.uri.path()) {
        return Some(t);
    }
    ctx.metas.time(&[
        "pagerender",
        "pub_date",
        "publication-date",
        "lp.article:published_time",
        "lp.article:modified_time",
        "publish-date",
        "rc.datecreation",
        "timestamp",
        "sailthru.date",
        "article:modified_time",
        "dcterms.date",
    ])
}

fn detect_published_time_from_path(path: &str) -> Option<Timestamp> {
    static PATH_DATE_RE: OnceLock<Regex> = OnceLock::new();
    let re = PATH_DATE_RE.get_or_init(|| match Regex::new(r"/((?:19|20)\d{2})/([0-1]?\d)/([0-3]?\d)/") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    let caps = re.captures(path)?;
    let year: i16 = caps.get(1)?.as_str().parse().ok()?;
    let month: i8 = caps.get(2)?.as_str().parse().ok()?;
    let day: i8 = caps.get(3)?.as_str().parse().ok()?;
    let date = Date::new(year, month, day).ok()?;
    jiff::tz::Offset::UTC.to_timestamp(date.at(0, 0, 0, 0)).ok()
}

/// Base detector: `Redirect`. PHP: `Embed\Detectors\Redirect`.
#[must_use]
pub(crate) fn detect_redirect(ctx: &DetectorContext<'_>) -> Option<Url> {
    static REFRESH_RE: OnceLock<Regex> = OnceLock::new();
    let re = REFRESH_RE.get_or_init(|| match Regex::new(r"(?i)url=(.+)$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });

    for meta in ctx.document.meta_elements() {
        if meta
            .http_equiv
            .is_some_and(|he| he.eq_ignore_ascii_case("refresh"))
            && let Some(content) = meta.content
            && let Some(cleaned) = clean(content, false)
            && let Some(caps) = re.captures(&cleaned)
            && let Some(m) = caps.get(1)
        {
            let target = m.as_str().trim_matches(|c| c == '\'' || c == '"');
            if let Ok(resolved) = resolve_uri(ctx.uri, target) {
                return Some(resolved);
            }
        }
    }
    None
}
