//! All 24 built-in provider adapters matching `embed/embed` v4.8.1 plus custom adapter trait.
//!
//! PHP equivalent: `src/Adapters/*`.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use jiff::Timestamp;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde_json::Value;
use url::Url;

use crate::detectors::{
    DetectorContext, detect_author_name, detect_author_url, detect_code, detect_description, detect_feeds,
    detect_image, detect_provider_name, detect_published_time, detect_title,
};
use crate::embed_code::EmbedCode;
use crate::helpers::{
    HtmlAttr, clean, clean_path, decode_query_params, encode_query_params, get_directory, html, match_path,
    parse_time, resolve_uri,
};
use crate::http::Crawler;
use crate::oembed::build_oembed_query_params;

/// Custom host adapter hook for [`ExtractorFactory::add_adapter`](crate::ExtractorFactory::add_adapter).
pub trait CustomAdapter: Send + Sync {
    /// Optional URI normalization before fetching.
    fn normalize_uri(&self, uri: &Url) -> Url {
        uri.clone()
    }

    /// Optional override for extracted metadata after base extraction runs.
    fn customize(&self, metadata: &mut crate::detectors::Metadata);
}

/// Built-in provider adapter variants matching `ExtractorFactory::$adapters`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuiltinAdapter {
    Archive,
    Bandcamp,
    Bilibili,
    CadenaSer,
    Facebook,
    Flickr,
    Gist,
    Github,
    GoogleDrive,
    Ideone,
    ImageShack,
    Instagram,
    Kick,
    NetEase,
    Pinterest,
    Slides,
    Snipplr,
    TencentVideo,
    Twitch,
    Twitter,
    Vimeo,
    Wikipedia,
    Youku,
    Youtube,
}

/// Default host-to-adapter mapping matching `Embed\ExtractorFactory::$adapters`.
pub(crate) const DEFAULT_ADAPTERS: &[(&str, BuiltinAdapter)] = &[
    ("slides.com", BuiltinAdapter::Slides),
    ("pinterest.com", BuiltinAdapter::Pinterest),
    ("flickr.com", BuiltinAdapter::Flickr),
    ("snipplr.com", BuiltinAdapter::Snipplr),
    ("play.cadenaser.com", BuiltinAdapter::CadenaSer),
    ("ideone.com", BuiltinAdapter::Ideone),
    ("gist.github.com", BuiltinAdapter::Gist),
    ("github.com", BuiltinAdapter::Github),
    ("wikipedia.org", BuiltinAdapter::Wikipedia),
    ("archive.org", BuiltinAdapter::Archive),
    ("facebook.com", BuiltinAdapter::Facebook),
    ("instagram.com", BuiltinAdapter::Instagram),
    ("imageshack.com", BuiltinAdapter::ImageShack),
    ("youtube.com", BuiltinAdapter::Youtube),
    ("vimeo.com", BuiltinAdapter::Vimeo),
    ("twitch.tv", BuiltinAdapter::Twitch),
    ("kick.com", BuiltinAdapter::Kick),
    ("bandcamp.com", BuiltinAdapter::Bandcamp),
    ("twitter.com", BuiltinAdapter::Twitter),
    ("x.com", BuiltinAdapter::Twitter),
    ("bilibili.com", BuiltinAdapter::Bilibili),
    ("youku.com", BuiltinAdapter::Youku),
    ("tudou.com", BuiltinAdapter::Youku),
    ("music.163.com", BuiltinAdapter::NetEase),
    ("v.qq.com", BuiltinAdapter::TencentVideo),
    ("drive.google.com", BuiltinAdapter::GoogleDrive),
];

impl BuiltinAdapter {
    /// Normalizes a URI before the initial HTTP request is made.
    ///
    /// Currently only `NetEase` rewrites fragment routes (`/#/song?id=...`) into path+query.
    pub(crate) fn normalize_uri(self, uri: &Url) -> Url {
        if self == Self::NetEase {
            return netease_normalize_uri(uri);
        }
        uri.clone()
    }

    /// Returns a provider-specific oEmbed endpoint `(endpoint_url, default_url)` for adapters
    /// that replace `OEmbed::detectEndpoint()` (Facebook, Instagram, Twitter).
    pub(crate) fn custom_oembed_endpoint(
        self,
        final_uri: &Url,
        initial_uri: &Url,
        extra_query: &BTreeMap<String, String>,
        settings: &crate::extractor::Settings,
    ) -> Option<(Url, Option<String>)> {
        match self {
            Self::Facebook => {
                let mut uri = final_uri.clone();
                if uri.path().contains("login")
                    && let Some(q) = uri.query()
                {
                    for (k, v) in decode_query_params(q) {
                        if k == "next"
                            && !v.is_empty()
                            && v != "0"
                            && let Ok(next) = Url::parse(&v)
                        {
                            uri = next;
                            break;
                        }
                    }
                }
                let mut params = build_oembed_query_params(uri.as_str(), extra_query);
                if let Some(token) = settings.get_str("facebook:token") {
                    params.push(("access_token".to_owned(), token.to_owned()));
                }
                let ep_base = facebook_endpoint_by_path(uri.path());
                let mut ep = Url::parse(ep_base).ok()?;
                ep.set_query(Some(&encode_query_params(&params)));
                Some((ep, None))
            }
            Self::Instagram => {
                let uri = if final_uri.path().contains("login") {
                    initial_uri
                } else {
                    final_uri
                };
                let mut params = build_oembed_query_params(uri.as_str(), extra_query);
                if let Some(token) = settings.get_str("instagram:token") {
                    params.push(("access_token".to_owned(), token.to_owned()));
                }
                let mut ep = Url::parse("https://graph.facebook.com/v25.0/instagram_oembed").ok()?;
                ep.set_query(Some(&encode_query_params(&params)));
                Some((ep, None))
            }
            Self::Twitter => {
                let status = twitter_status_uri(initial_uri, final_uri)?;
                let params = build_oembed_query_params(status.as_str(), extra_query);
                let mut ep = Url::parse("https://publish.twitter.com/oembed").ok()?;
                ep.set_query(Some(&encode_query_params(&params)));
                Some((ep, Some(status.to_string())))
            }
            _ => None,
        }
    }

    /// Fetches any provider-specific JSON API payload (Archive, Gist, ImageShack, Kick, Twitter,
    /// Wikipedia). All API requests pass through `crawler` (`UrlPolicy` enforced), and Twitter's
    /// bearer token is attached strictly to the single Twitter API request without mutating shared
    /// crawler headers.
    pub(crate) async fn fetch_api(
        self,
        final_uri: &Url,
        initial_uri: &Url,
        crawler: &Crawler,
        settings: &crate::extractor::Settings,
    ) -> Value {
        match self {
            Self::Archive => {
                let mut ep = final_uri.clone();
                ep.set_query(Some("output=json"));
                fetch_json(crawler, &ep, None).await
            }
            Self::Gist => {
                let mut ep = final_uri.clone();
                let new_path = format!("{}.json", ep.path());
                ep.set_path(&new_path);
                ep.set_query(None);
                fetch_json(crawler, &ep, None).await
            }
            Self::ImageShack => {
                let target_uri = if match_path("/i/*", final_uri.path()) {
                    final_uri
                } else if match_path("/i/*", initial_uri.path()) {
                    initial_uri
                } else {
                    return Value::Null;
                };
                let Some(id) = get_directory(target_uri.path(), 1) else {
                    return Value::Null;
                };
                if id.is_empty() || id == "0" {
                    return Value::Null;
                }
                let Ok(ep) = Url::parse(&format!("https://api.imageshack.com/v2/images/{id}")) else {
                    return Value::Null;
                };
                let data = fetch_json(crawler, &ep, None).await;
                data.get("result")
                    .filter(|v| v.is_object())
                    .cloned()
                    .unwrap_or(Value::Null)
            }
            Self::Kick => {
                let Some((channel, uuid)) = kick_parse_video_path(final_uri.path()) else {
                    return Value::Null;
                };
                let Ok(ep) = Url::parse(&format!("https://kick.com/api/v1/video/{uuid}")) else {
                    return Value::Null;
                };
                let mut data = fetch_json(crawler, &ep, None).await;
                let encoded_channel = rawurlencode(&channel);
                if let Ok(list_ep) = Url::parse(&format!(
                    "https://kick.com/api/v2/channels/{encoded_channel}/videos"
                )) {
                    let list = fetch_json(crawler, &list_ep, None).await;
                    if let Some(items) = list.as_array() {
                        for item in items {
                            if item
                                .get("video")
                                .and_then(|v| v.get("uuid"))
                                .and_then(Value::as_str)
                                == Some(uuid.as_str())
                            {
                                if !data.is_object() {
                                    data = Value::Object(serde_json::Map::new());
                                }
                                if let Some(obj) = data.as_object_mut() {
                                    obj.insert("list_item".to_owned(), item.clone());
                                }
                                break;
                            }
                        }
                    }
                }
                data
            }
            Self::Twitter => {
                let Some(token) = settings.get_str("twitter:token") else {
                    return Value::Null;
                };
                if token.is_empty() {
                    return Value::Null;
                }
                let Some(id) = get_directory(final_uri.path(), 2) else {
                    return Value::Null;
                };
                if id.is_empty() || id == "0" {
                    return Value::Null;
                }
                let Ok(ep) = Url::parse(&format!(
                    "https://api.twitter.com/2/tweets/{id}?expansions=author_id,attachments.media_keys&tweet.fields=created_at&media.fields=preview_image_url,url&user.fields=id,name"
                )) else {
                    return Value::Null;
                };
                // Scoped strictly to this single Twitter API request; never mutates shared crawler headers.
                fetch_json(crawler, &ep, Some(("Authorization", format!("Bearer {token}")))).await
            }
            Self::Wikipedia => {
                if !match_path("/wiki/*", final_uri.path()) {
                    return Value::Null;
                }
                let titles = get_directory(final_uri.path(), 1).unwrap_or_default();
                let mut ep = final_uri.clone();
                ep.set_path("/w/api.php");
                let query = encode_query_params(&[
                    ("action".to_owned(), "query".to_owned()),
                    ("format".to_owned(), "json".to_owned()),
                    ("continue".to_owned(), String::new()),
                    ("titles".to_owned(), titles.to_owned()),
                    ("prop".to_owned(), "extracts".to_owned()),
                    ("exchars".to_owned(), "1000".to_owned()),
                ]);
                ep.set_query(Some(&query));
                let data = fetch_json(crawler, &ep, None).await;
                data.get("query")
                    .and_then(|q| q.get("pages"))
                    .and_then(Value::as_object)
                    .and_then(|pages| pages.values().next())
                    .filter(|v| v.is_object())
                    .cloned()
                    .unwrap_or(Value::Null)
            }
            _ => Value::Null,
        }
    }

    pub(crate) fn title(self, ctx: &DetectorContext<'_>, api: &Value) -> Option<String> {
        match self {
            Self::Archive => api_str(api, &["metadata", "title"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| detect_title(ctx)),
            Self::Bilibili => {
                if bilibili_is_error_page(ctx) {
                    None
                } else {
                    detect_title(ctx)
                }
            }
            Self::Facebook => ctx.oembed.str("title").or_else(|| ctx.document.head_title()),
            Self::ImageShack => api_str(api, &["title"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| detect_title(ctx)),
            Self::Kick => api_str(api, &["livestream", "session_title"])
                .or_else(|| api_str(api, &["list_item", "session_title"]))
                .or_else(|| detect_title(ctx)),
            Self::Twitter => {
                if let Some(name) = api_str(api, &["includes", "users", "0", "name"]) {
                    return Some(format!("Tweet by {name}"));
                }
                if let Some(status) = twitter_status_uri(ctx.request_uri, ctx.uri)
                    && !ctx.uri.path().starts_with(status.path())
                    && let Some(author) = ctx.oembed.str("author_name")
                {
                    return Some(format!("Tweet by {author}"));
                }
                detect_title(ctx)
            }
            Self::Wikipedia => api_str(api, &["title"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| detect_title(ctx)),
            _ => detect_title(ctx),
        }
    }

    pub(crate) fn description(self, ctx: &DetectorContext<'_>, api: &Value) -> Option<String> {
        match self {
            Self::Archive => api_str(api, &["metadata", "extract"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| detect_description(ctx)),
            Self::Bilibili => {
                if bilibili_is_error_page(ctx) {
                    return None;
                }
                let desc = detect_description(ctx)?;
                if bilibili_is_template(&desc) {
                    None
                } else {
                    Some(desc)
                }
            }
            Self::ImageShack => api_str(api, &["description"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| detect_description(ctx)),
            Self::Twitter => api_str(api, &["data", "text"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| detect_description(ctx)),
            Self::Wikipedia => api_str(api, &["extract"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| detect_description(ctx)),
            _ => detect_description(ctx),
        }
    }

    pub(crate) fn author_name(self, ctx: &DetectorContext<'_>, api: &Value) -> Option<String> {
        match self {
            Self::Archive => api_str(api, &["metadata", "creator"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| detect_author_name(ctx)),
            Self::Gist => api_str(api, &["owner"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| detect_author_name(ctx)),
            Self::ImageShack => api_str(api, &["owner", "username"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| detect_author_name(ctx)),
            Self::Kick => api_str(api, &["livestream", "channel", "user", "username"])
                .or_else(|| detect_author_name(ctx)),
            Self::NetEase => {
                if let Some(a) = detect_author_name(ctx) {
                    return Some(a);
                }
                let desc = ctx.metas.str(&["description", "og:description"])?;
                static ARTIST_RE: OnceLock<Regex> = OnceLock::new();
                let re = ARTIST_RE.get_or_init(|| match Regex::new(r"由\s*(.+?)\s*演唱") {
                    Ok(r) => r,
                    Err(_) => unreachable!(),
                });
                re.captures(&desc)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str().to_owned())
            }
            Self::Twitter => api_str(api, &["includes", "users", "0", "name"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| detect_author_name(ctx)),
            _ => detect_author_name(ctx),
        }
    }

    pub(crate) fn author_url(self, ctx: &DetectorContext<'_>, api: &Value) -> Option<Url> {
        match self {
            Self::Gist => {
                if let Some(owner) = api_str(api, &["owner"])
                    && !owner.is_empty()
                    && owner != "0"
                {
                    return Url::parse(&format!("https://github.com/{owner}")).ok();
                }
                detect_author_url(ctx)
            }
            Self::ImageShack => {
                if let Some(owner) = api_str(api, &["owner", "username"])
                    && !owner.is_empty()
                    && owner != "0"
                {
                    return Url::parse(&format!("https://imageshack.com/{owner}")).ok();
                }
                detect_author_url(ctx)
            }
            Self::Twitter => {
                if let Some(user) = api_str(api, &["includes", "users", "0", "username"])
                    && !user.is_empty()
                    && user != "0"
                {
                    return Url::parse(&format!("https://twitter.com/{user}")).ok();
                }
                detect_author_url(ctx)
            }
            _ => detect_author_url(ctx),
        }
    }

    pub(crate) fn provider_name(self, ctx: &DetectorContext<'_>) -> String {
        match self {
            Self::Archive => "Internet Archive".to_owned(),
            Self::Bandcamp => "Bandcamp".to_owned(),
            Self::ImageShack => "ImageShack".to_owned(),
            Self::Twitter => "Twitter".to_owned(),
            _ => detect_provider_name(ctx),
        }
    }

    pub(crate) fn published_time(self, ctx: &DetectorContext<'_>, api: &Value) -> Option<Timestamp> {
        match self {
            Self::Archive => {
                for field in ["publicdate", "addeddate", "date"] {
                    if let Some(t) = api_time(api, &["metadata", field]) {
                        return Some(t);
                    }
                }
                detect_published_time(ctx)
            }
            Self::Gist => api_time(api, &["created_at"]).or_else(|| detect_published_time(ctx)),
            Self::ImageShack => api_time(api, &["creation_date"]).or_else(|| detect_published_time(ctx)),
            Self::Twitter => api_time(api, &["data", "created_at"]).or_else(|| detect_published_time(ctx)),
            _ => detect_published_time(ctx),
        }
    }

    pub(crate) fn image(self, ctx: &DetectorContext<'_>, api: &Value) -> Option<Url> {
        match self {
            Self::Bilibili => {
                if bilibili_is_error_page(ctx) {
                    None
                } else {
                    detect_image(ctx)
                }
            }
            Self::ImageShack => api_url(api, &["direct_link"], ctx.uri).or_else(|| detect_image(ctx)),
            Self::Kick => api_url(api, &["list_item", "thumbnail", "src"], ctx.uri)
                .or_else(|| api_url(api, &["livestream", "thumbnail"], ctx.uri))
                .or_else(|| detect_image(ctx)),
            Self::Twitter => api_url(api, &["includes", "media", "0", "preview_image_url"], ctx.uri)
                .or_else(|| api_url(api, &["includes", "media", "0", "url"], ctx.uri))
                .or_else(|| detect_image(ctx)),
            Self::Vimeo => {
                let img = detect_image(ctx)?;
                if img.host_str() == Some("i.vimeocdn.com") {
                    Some(vimeo_full_size(&img))
                } else {
                    Some(img)
                }
            }
            Self::Youtube => {
                let img = detect_image(ctx)?;
                Some(youtube_max_res(&img, ctx).unwrap_or(img))
            }
            _ => detect_image(ctx),
        }
    }

    pub(crate) fn feeds(self, ctx: &DetectorContext<'_>) -> Vec<Url> {
        let base = detect_feeds(ctx);
        if self == Self::Youtube
            && base.is_empty()
            && match_path("/channel/*", ctx.uri.path())
            && let Some(id) = get_directory(ctx.uri.path(), 1)
            && let Ok(feed) = Url::parse(&format!(
                "https://www.youtube.com/feeds/videos.xml?channel_id={id}"
            ))
        {
            return vec![feed];
        }
        base
    }

    pub(crate) fn code(self, ctx: &DetectorContext<'_>, api: &Value) -> Option<EmbedCode> {
        match self {
            Self::Archive => {
                let path = ctx.uri.path();
                if !match_path("/details/*", path) {
                    return None;
                }
                let mut src = ctx.uri.clone();
                src.set_path(&path.replace("/details/", "/embed/"));
                let snippet = html(
                    "iframe",
                    &[
                        ("src", HtmlAttr::Str(src.as_str())),
                        ("width", HtmlAttr::Int(640)),
                        ("height", HtmlAttr::Int(480)),
                        ("style", HtmlAttr::Str("border:none")),
                        ("frameborder", HtmlAttr::Int(0)),
                        ("allowTransparency", HtmlAttr::Str("true")),
                    ],
                    None,
                );
                Some(EmbedCode::new(snippet, Some(640), Some(480)))
            }
            Self::Bilibili => {
                let Some((key, val)) = bilibili_parse_video_path(ctx.uri.path()) else {
                    return detect_code(ctx);
                };
                let query = encode_query_params(&[
                    (key.to_owned(), val),
                    ("autoplay".to_owned(), "0".to_owned()),
                ]);
                let src = format!("https://player.bilibili.com/player.html?{query}");
                let snippet = html(
                    "iframe",
                    &[
                        ("src", HtmlAttr::Str(&src)),
                        ("frameborder", HtmlAttr::Int(0)),
                        ("allowfullscreen", HtmlAttr::Str("true")),
                        ("scrolling", HtmlAttr::Str("no")),
                        ("width", HtmlAttr::Int(640)),
                        ("height", HtmlAttr::Int(360)),
                    ],
                    None,
                );
                Some(EmbedCode::new(snippet, Some(640), Some(360)))
            }
            Self::CadenaSer => detect_code(ctx).or_else(|| {
                if !match_path("/audio/*", ctx.uri.path()) {
                    return None;
                }
                let mut src = ctx.uri.clone();
                src.set_path(&clean_path(Some(&format!("/widget/{}", ctx.uri.path()))));
                let snippet = html(
                    "iframe",
                    &[
                        ("src", HtmlAttr::Str(src.as_str())),
                        ("frameborder", HtmlAttr::Int(0)),
                        ("width", HtmlAttr::Str("100%")),
                        ("height", HtmlAttr::Str("360")),
                        ("allowTransparency", HtmlAttr::Str("true")),
                    ],
                    None,
                );
                Some(EmbedCode::new(snippet, None, Some(360)))
            }),
            Self::Flickr => detect_code(ctx).or_else(|| {
                if !match_path("/photos/*", ctx.uri.path()) {
                    return None;
                }
                let mut src = ctx.uri.clone();
                src.set_path(&clean_path(Some(&format!("{}/player", ctx.uri.path()))));
                let snippet = html(
                    "iframe",
                    &[
                        ("src", HtmlAttr::Str(src.as_str())),
                        ("width", HtmlAttr::Int(640)),
                        ("height", HtmlAttr::Int(425)),
                        ("style", HtmlAttr::Str("border:none")),
                        ("frameborder", HtmlAttr::Int(0)),
                        ("allowTransparency", HtmlAttr::Str("true")),
                    ],
                    None,
                );
                Some(EmbedCode::new(snippet, Some(640), Some(425)))
            }),
            Self::Gist => detect_code(ctx).or_else(|| {
                let div = api_html(api, &["div"])?;
                let stylesheet = api_str(api, &["stylesheet"])?;
                let link = html(
                    "link",
                    &[
                        ("rel", HtmlAttr::Str("stylesheet")),
                        ("href", HtmlAttr::Str(&stylesheet)),
                    ],
                    None,
                );
                Some(EmbedCode::new(format!("{link}{div}"), None, None))
            }),
            Self::Github => detect_code(ctx).or_else(|| {
                let path = ctx.uri.path();
                if !match_path("/*/*/blob/*", path) {
                    return None;
                }
                let dirs: Vec<&str> = path.split('/').collect();
                if dirs.len() < 6 {
                    return None;
                }
                let username = dirs[1];
                let repo = dirs[2];
                let git_ref = dirs[4];
                let file = dirs[5..].join("/");
                let ext = file.rsplit_once('.').map(|(_, e)| e)?;
                match ext {
                    "geojson" => {
                        let src = format!(
                            "https://embed.githubusercontent.com/view/geojson/{username}/{repo}/{git_ref}/{file}"
                        );
                        Some(EmbedCode::new(
                            html("script", &[("src", HtmlAttr::Str(&src))], None),
                            None,
                            None,
                        ))
                    }
                    "stl" => {
                        let src = format!(
                            "https://embed.githubusercontent.com/view/3d/{username}/{repo}/{git_ref}/{file}"
                        );
                        Some(EmbedCode::new(
                            html("script", &[("src", HtmlAttr::Str(&src))], None),
                            None,
                            None,
                        ))
                    }
                    _ => None,
                }
            }),
            Self::GoogleDrive => detect_code(ctx).or_else(|| {
                if ctx.response.status >= 400 {
                    return None;
                }
                let id = google_drive_parse_file_id(ctx.uri)
                    .or_else(|| google_drive_parse_file_id(ctx.request_uri))?;
                let src = format!(
                    "https://drive.google.com/file/d/{}/preview",
                    rawurlencode(&id)
                );
                let snippet = html(
                    "iframe",
                    &[
                        ("src", HtmlAttr::Str(&src)),
                        ("width", HtmlAttr::Int(640)),
                        ("height", HtmlAttr::Int(480)),
                        ("allow", HtmlAttr::Str("autoplay")),
                        ("frameborder", HtmlAttr::Int(0)),
                        ("allowfullscreen", HtmlAttr::Str("true")),
                    ],
                    None,
                );
                Some(EmbedCode::new(snippet, Some(640), Some(480)))
            }),
            Self::Ideone => detect_code(ctx).or_else(|| {
                let id = ctx.uri.path().split('/').nth(1).unwrap_or_default();
                if id.is_empty() || id == "0" {
                    return None;
                }
                let src = format!("https://ideone.com/e.js/{id}");
                Some(EmbedCode::new(
                    html("script", &[("src", HtmlAttr::Str(&src))], None),
                    None,
                    None,
                ))
            }),
            Self::Kick => {
                let channel = kick_parse_channel_path(ctx.uri.path())?;
                let src = format!("https://player.kick.com/{}", rawurlencode(&channel));
                let snippet = html(
                    "iframe",
                    &[
                        ("src", HtmlAttr::Str(&src)),
                        ("frameborder", HtmlAttr::Int(0)),
                        ("allowfullscreen", HtmlAttr::Str("true")),
                        ("scrolling", HtmlAttr::Str("no")),
                        ("width", HtmlAttr::Int(640)),
                        ("height", HtmlAttr::Int(360)),
                    ],
                    None,
                );
                Some(EmbedCode::new(snippet, Some(640), Some(360)))
            }
            Self::NetEase => {
                let Some((ty, id)) = netease_parse_uri(ctx.uri) else {
                    return detect_code(ctx);
                };
                let query = encode_query_params(&[
                    ("type".to_owned(), ty.to_string()),
                    ("id".to_owned(), id),
                    ("auto".to_owned(), "0".to_owned()),
                    ("height".to_owned(), "66".to_owned()),
                ]);
                let src = format!("https://music.163.com/outchain/player?{query}");
                let snippet = html(
                    "iframe",
                    &[
                        ("src", HtmlAttr::Str(&src)),
                        ("frameborder", HtmlAttr::Int(0)),
                        ("scrolling", HtmlAttr::Str("no")),
                        ("width", HtmlAttr::Int(330)),
                        ("height", HtmlAttr::Int(86)),
                    ],
                    None,
                );
                Some(EmbedCode::new(snippet, Some(330), Some(86)))
            }
            Self::Pinterest => detect_code(ctx).or_else(|| {
                if !match_path("/pin/*", ctx.uri.path()) {
                    return None;
                }
                let a = html(
                    "a",
                    &[
                        ("data-pin-do", HtmlAttr::Str("embedPin")),
                        ("href", HtmlAttr::Str(ctx.uri.as_str())),
                    ],
                    None,
                );
                let s = html(
                    "script",
                    &[
                        ("async", HtmlAttr::Bool(true)),
                        ("defer", HtmlAttr::Bool(true)),
                        ("src", HtmlAttr::Str("//assets.pinterest.com/js/pinit.js")),
                    ],
                    None,
                );
                Some(EmbedCode::new(format!("{a}{s}"), Some(236), Some(442)))
            }),
            Self::Slides => detect_code(ctx).or_else(|| {
                let mut src = ctx.uri.clone();
                src.set_path(&clean_path(Some(&format!("{}/embed", ctx.uri.path()))));
                let snippet = html(
                    "iframe",
                    &[
                        ("src", HtmlAttr::Str(src.as_str())),
                        ("width", HtmlAttr::Int(576)),
                        ("height", HtmlAttr::Int(420)),
                        ("style", HtmlAttr::Str("border:none")),
                        ("frameborder", HtmlAttr::Int(0)),
                        ("allowTransparency", HtmlAttr::Str("true")),
                    ],
                    None,
                );
                Some(EmbedCode::new(snippet, Some(576), Some(420)))
            }),
            Self::Snipplr => detect_code(ctx).or_else(|| {
                if !match_path("/view/*", ctx.uri.path()) {
                    return None;
                }
                let id = ctx.uri.path().split('/').nth(2)?;
                let div_id = format!("snipplr_embed_{id}");
                let inner = format!(
                    "<a target=\"blank\" href=\"https://snipplr.com/view/{id}\">View this snippet</a> on Snipplr"
                );
                let d = html(
                    "div",
                    &[
                        ("id", HtmlAttr::Str(&div_id)),
                        ("class", HtmlAttr::Str("snipplr_embed")),
                    ],
                    Some(&inner),
                );
                let s1 = html(
                    "script",
                    &[
                        ("type", HtmlAttr::Str("text/javascript")),
                        ("src", HtmlAttr::Str("https://snipplr.com/js/embed.js")),
                    ],
                    None,
                );
                let json_src = format!("https://snipplr.com/json/{id}");
                let s2 = html(
                    "script",
                    &[
                        ("type", HtmlAttr::Str("text/javascript")),
                        ("src", HtmlAttr::Str(&json_src)),
                    ],
                    None,
                );
                Some(EmbedCode::new(format!("{d}{s1}{s2}"), None, None))
            }),
            Self::TencentVideo => {
                let Some(vid) = tencent_parse_video_id(ctx.uri) else {
                    return detect_code(ctx);
                };
                let src = format!(
                    "https://v.qq.com/txp/iframe/player.html?vid={}",
                    rawurlencode(&vid)
                );
                let snippet = html(
                    "iframe",
                    &[
                        ("src", HtmlAttr::Str(&src)),
                        ("frameborder", HtmlAttr::Int(0)),
                        ("allowfullscreen", HtmlAttr::Str("true")),
                        ("scrolling", HtmlAttr::Str("no")),
                        ("width", HtmlAttr::Int(640)),
                        ("height", HtmlAttr::Int(360)),
                    ],
                    None,
                );
                Some(EmbedCode::new(snippet, Some(640), Some(360)))
            }
            Self::Twitch => detect_code(ctx).or_else(|| twitch_fallback_code(ctx)),
            Self::Youku => {
                let Some(id) = youku_parse_video_path(ctx.uri.path()) else {
                    return detect_code(ctx);
                };
                let src = format!("https://player.youku.com/embed/{}", rawurlencode(&id));
                let snippet = html(
                    "iframe",
                    &[
                        ("src", HtmlAttr::Str(&src)),
                        ("frameborder", HtmlAttr::Int(0)),
                        ("allowfullscreen", HtmlAttr::Str("true")),
                        ("scrolling", HtmlAttr::Str("no")),
                        ("width", HtmlAttr::Int(640)),
                        ("height", HtmlAttr::Int(360)),
                    ],
                    None,
                );
                Some(EmbedCode::new(snippet, Some(640), Some(360)))
            }
            Self::Youtube => {
                let code = detect_code(ctx)?;
                let mut times: Vec<(&str, i64)> = Vec::new();
                if let Some(start) = youtube_detect_time(ctx, &["start", "t"]) {
                    times.push(("start", start));
                }
                if let Some(end) = youtube_detect_time(ctx, &["end"]) {
                    times.push(("end", end));
                }
                if times.is_empty() {
                    return Some(code);
                }
                Some(youtube_with_times(code, &times))
            }
            _ => detect_code(ctx),
        }
    }
}

async fn fetch_json(crawler: &Crawler, uri: &Url, extra_header: Option<(&str, String)>) -> Value {
    let mut req = crawler.create_request("GET", uri.as_str());
    if let Some((k, v)) = extra_header {
        req.set_header(k, v);
    }
    let Ok(resp) = crawler.send_request(req).await else {
        return Value::Null;
    };
    serde_json::from_slice(&resp.body).unwrap_or(Value::Null)
}

fn api_get<'a>(root: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let mut cur = root;
    for &key in keys {
        match cur {
            Value::Object(map) => {
                cur = map.get(key)?;
            }
            Value::Array(arr) => {
                let idx: usize = key.parse().ok()?;
                cur = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cur)
}

fn api_str(root: &Value, keys: &[&str]) -> Option<String> {
    let mut val = api_get(root, keys)?;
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

fn api_html(root: &Value, keys: &[&str]) -> Option<String> {
    let mut val = api_get(root, keys)?;
    if let Value::Array(arr) = val {
        val = arr.first()?;
    }
    match val {
        Value::String(s) => clean(s, true),
        Value::Number(n) => clean(&n.to_string(), true),
        _ => None,
    }
}

fn api_url(root: &Value, keys: &[&str], base_uri: &Url) -> Option<Url> {
    let mut val = api_get(root, keys)?;
    if let Value::Array(arr) = val {
        val = arr.first()?;
    }
    let s = val.as_str()?;
    let cleaned = s.replace(['\t', '\r', '\n'], "");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    resolve_uri(base_uri, trimmed).ok()
}

fn api_time(root: &Value, keys: &[&str]) -> Option<Timestamp> {
    let s = api_str(root, keys)?;
    parse_time(&s)
}

fn rawurlencode(s: &str) -> String {
    // RFC 3986 unreserved: ALPHA / DIGIT / "-" / "." / "_" / "~"
    const RFC3986: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    utf8_percent_encode(s, RFC3986).to_string()
}

fn facebook_endpoint_by_path(path: &str) -> &'static str {
    if path.starts_with("/video.php") || path.contains("/videos/") || path.contains("/reel/") {
        return "https://graph.facebook.com/v25.0/oembed_video";
    }
    if path.starts_with("/photo.php")
        || path.contains("/photos/")
        || path.starts_with("/permalink.php")
        || path.starts_with("/media/")
        || path.starts_with("/questions/")
        || path.starts_with("/notes/")
        || path.contains("/posts/")
        || path.contains("/activity/")
    {
        return "https://graph.facebook.com/v25.0/oembed_post";
    }
    "https://graph.facebook.com/v25.0/oembed_page"
}

fn twitter_status_uri(initial_uri: &Url, final_uri: &Url) -> Option<Url> {
    static HOST_RE: OnceLock<Regex> = OnceLock::new();
    static PATH_RE: OnceLock<Regex> = OnceLock::new();

    let host_re = HOST_RE.get_or_init(|| match Regex::new(r"^(?:(?:www|mobile)\.)?(twitter|x)\.com$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    let path_re = PATH_RE.get_or_init(|| match Regex::new(r"^/([^/]+)/status(?:es)?/(\d+)") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });

    for uri in [initial_uri, final_uri] {
        let host = uri.host_str().unwrap_or_default().to_ascii_lowercase();
        let Some(site_caps) = host_re.captures(&host) else {
            continue;
        };
        if let Some(path_caps) = path_re.captures(uri.path()) {
            let site = &site_caps[1];
            let user = &path_caps[1];
            let id = &path_caps[2];
            return Url::parse(&format!("https://{site}.com/{user}/status/{id}")).ok();
        }
    }
    None
}

fn bilibili_is_error_page(ctx: &DetectorContext<'_>) -> bool {
    let Some(title) = ctx.document.head_title() else {
        return false;
    };
    title.contains("出错啦") || title.contains("视频去哪了呢")
}

fn bilibili_is_template(text: &str) -> bool {
    static TPL_RE: OnceLock<Regex> = OnceLock::new();
    let re = TPL_RE.get_or_init(|| match Regex::new(r"\{\$\d+\}|\bundefined\b") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    re.is_match(text)
}

fn bilibili_parse_video_path(path: &str) -> Option<(&'static str, String)> {
    static BV_RE: OnceLock<Regex> = OnceLock::new();
    static AV_RE: OnceLock<Regex> = OnceLock::new();

    let bv = BV_RE.get_or_init(|| match Regex::new(r"^/video/(BV[0-9A-Za-z]{10})(?:/|$)") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    if let Some(caps) = bv.captures(path) {
        return Some(("bvid", caps[1].to_owned()));
    }
    let av = AV_RE.get_or_init(|| match Regex::new(r"(?i)^/video/av(\d+)(?:/|$)") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    if let Some(caps) = av.captures(path) {
        return Some(("aid", caps[1].to_owned()));
    }
    None
}

fn google_drive_parse_file_id(uri: &Url) -> Option<String> {
    static FILE_RE: OnceLock<Regex> = OnceLock::new();
    static ID_RE: OnceLock<Regex> = OnceLock::new();

    let file_re =
        FILE_RE.get_or_init(
            || match Regex::new(r"^/file(?:/u/\d+)?/d/([A-Za-z0-9_-]{10,})(?:/|$)") {
                Ok(r) => r,
                Err(_) => unreachable!(),
            },
        );
    if let Some(caps) = file_re.captures(uri.path()) {
        return Some(caps[1].to_owned());
    }
    if uri.path() != "/open" {
        return None;
    }
    let id_re = ID_RE.get_or_init(|| match Regex::new(r"^[A-Za-z0-9_-]{10,}$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    if let Some(q) = uri.query() {
        for (k, v) in decode_query_params(q) {
            if k == "id" && id_re.is_match(&v) {
                return Some(v);
            }
        }
    }
    None
}

fn kick_parse_video_path(path: &str) -> Option<(String, String)> {
    static VOD_RE: OnceLock<Regex> = OnceLock::new();
    let re = VOD_RE.get_or_init(|| {
        match Regex::new(
            r"(?i)^/([A-Za-z0-9_-]+)/videos/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})/?$",
        ) {
            Ok(r) => r,
            Err(_) => unreachable!(),
        }
    });
    let caps = re.captures(path)?;
    Some((caps[1].to_owned(), caps[2].to_ascii_lowercase()))
}

fn kick_parse_channel_path(path: &str) -> Option<String> {
    const RESERVED: &[&str] = &[
        "browse",
        "categories",
        "category",
        "following",
        "search",
        "dashboard",
        "settings",
        "privacy-policy",
        "terms-of-service",
        "community-guidelines",
    ];
    static CH_RE: OnceLock<Regex> = OnceLock::new();
    let re = CH_RE.get_or_init(|| match Regex::new(r"^/([A-Za-z0-9_-]+)/?$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    let caps = re.captures(path)?;
    let slug = &caps[1];
    if RESERVED.contains(&slug.to_ascii_lowercase().as_str()) {
        return None;
    }
    Some(slug.to_owned())
}

fn netease_normalize_uri(uri: &Url) -> Url {
    static FRAG_RE: OnceLock<Regex> = OnceLock::new();
    let re = FRAG_RE.get_or_init(|| match Regex::new(r"^/(?:m/)?(song|album|playlist|mv)\?(.*)$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    let Some(frag) = uri.fragment() else {
        return uri.clone();
    };
    let Some(caps) = re.captures(frag) else {
        return uri.clone();
    };
    let mut next = uri.clone();
    next.set_path(&format!("/{}", &caps[1]));
    next.set_query(Some(&caps[2]));
    next.set_fragment(None);
    next
}

fn netease_parse_uri(uri: &Url) -> Option<(u8, String)> {
    let ty = match uri.path().trim_matches('/') {
        "song" => 2,
        "album" => 1,
        "playlist" => 0,
        _ => return None,
    };
    let q = uri.query()?;
    for (k, v) in decode_query_params(q) {
        if k == "id" && !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
            return Some((ty, v));
        }
    }
    None
}

fn tencent_parse_video_id(uri: &Url) -> Option<String> {
    static DIRECT_RE: OnceLock<Regex> = OnceLock::new();
    static COVER_RE: OnceLock<Regex> = OnceLock::new();
    static VID_RE: OnceLock<Regex> = OnceLock::new();

    let direct = DIRECT_RE.get_or_init(|| {
        match Regex::new(r"(?i)^/x/(?:cover/[0-9a-z]+|page)/([0-9a-z]{11})\.html$") {
            Ok(r) => r,
            Err(_) => unreachable!(),
        }
    });
    if let Some(caps) = direct.captures(uri.path()) {
        return Some(caps[1].to_owned());
    }
    let cover = COVER_RE.get_or_init(|| match Regex::new(r"(?i)^/x/cover/[0-9a-z]+\.html$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    if !cover.is_match(uri.path()) {
        return None;
    }
    let vid_re = VID_RE.get_or_init(|| match Regex::new(r"(?i)^[0-9a-z]{11}$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    if let Some(q) = uri.query() {
        for (k, v) in decode_query_params(q) {
            if k == "vid" && vid_re.is_match(&v) {
                return Some(v);
            }
        }
    }
    None
}

fn twitch_fallback_code(ctx: &DetectorContext<'_>) -> Option<EmbedCode> {
    static VIDEO_RE: OnceLock<Regex> = OnceLock::new();
    static CLIP_PATH_RE: OnceLock<Regex> = OnceLock::new();
    static CLIP_SUB_RE: OnceLock<Regex> = OnceLock::new();
    static CHAN_RE: OnceLock<Regex> = OnceLock::new();

    let path = ctx.uri.path();
    let parent = ctx.twitch_parent;

    let video_re = VIDEO_RE.get_or_init(|| match Regex::new(r"^/videos/(\d+)$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    if let Some(caps) = video_re.captures(path) {
        let id = &caps[1];
        let snippet = match parent {
            Some(p) => twitch_iframe_code(&[
                ("autoplay".to_owned(), "false".to_owned()),
                ("video".to_owned(), format!("v{id}")),
                ("parent".to_owned(), p.to_owned()),
            ]),
            None => twitch_js_code("video", id),
        };
        return Some(EmbedCode::new(snippet, Some(620), Some(378)));
    }

    let clip_path_re = CLIP_PATH_RE.get_or_init(|| match Regex::new(r"^/\w+/clip/([\w-]+)$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    let clip_sub_re = CLIP_SUB_RE.get_or_init(|| match Regex::new(r"^/([\w-]+)$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    let clip_id = clip_path_re.captures(path).map(|c| c[1].to_owned()).or_else(|| {
        if ctx.uri.host_str() == Some("clips.twitch.tv") {
            clip_sub_re
                .captures(path)
                .map(|c| c[1].to_owned())
                .filter(|s| s != "embed")
        } else {
            None
        }
    });
    if let Some(id) = clip_id {
        let p = parent?;
        let query = encode_query_params(&[
            ("clip".to_owned(), id),
            ("parent".to_owned(), p.to_owned()),
            ("autoplay".to_owned(), "false".to_owned()),
        ]);
        let src = format!("https://clips.twitch.tv/embed?{query}");
        let snippet = html(
            "iframe",
            &[
                ("src", HtmlAttr::Str(&src)),
                ("frameborder", HtmlAttr::Int(0)),
                ("allowfullscreen", HtmlAttr::Str("true")),
                ("scrolling", HtmlAttr::Str("no")),
                ("height", HtmlAttr::Int(378)),
                ("width", HtmlAttr::Int(620)),
            ],
            None,
        );
        return Some(EmbedCode::new(snippet, Some(620), Some(378)));
    }

    let chan_re = CHAN_RE.get_or_init(|| match Regex::new(r"^/(\w+)$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    if let Some(caps) = chan_re.captures(path) {
        let id = &caps[1];
        let snippet = match parent {
            Some(p) => twitch_iframe_code(&[
                ("autoplay".to_owned(), "false".to_owned()),
                ("channel".to_owned(), id.to_owned()),
                ("parent".to_owned(), p.to_owned()),
            ]),
            None => twitch_js_code("channel", id),
        };
        return Some(EmbedCode::new(snippet, Some(620), Some(378)));
    }

    None
}

fn twitch_iframe_code(params: &[(String, String)]) -> String {
    let query = encode_query_params(params);
    let src = format!("https://player.twitch.tv/?{query}");
    html(
        "iframe",
        &[
            ("src", HtmlAttr::Str(&src)),
            ("frameborder", HtmlAttr::Int(0)),
            ("allowfullscreen", HtmlAttr::Str("true")),
            ("scrolling", HtmlAttr::Str("no")),
            ("height", HtmlAttr::Int(378)),
            ("width", HtmlAttr::Int(620)),
        ],
        None,
    )
}

fn twitch_js_code(key: &str, value: &str) -> String {
    format!(
        "<div id=\"twitch-embed\"></div>\n<script src=\"https://player.twitch.tv/js/embed/v1.js\"></script>\n<script type=\"text/javascript\">\n    new Twitch.Player(\"twitch-embed\", {{ {key}: \"{value}\" }});\n</script>"
    )
}

fn vimeo_full_size(image: &Url) -> Url {
    static VIMEO_SIZE_RE: OnceLock<Regex> = OnceLock::new();
    let re =
        VIMEO_SIZE_RE.get_or_init(
            || match Regex::new(r"(?i)^(/video/[^/_]+)_\d+(?:x\d+)?(\.[a-z]+)?$") {
                Ok(r) => r,
                Err(_) => unreachable!(),
            },
        );
    let Some(caps) = re.captures(image.path()) else {
        return image.clone();
    };
    let mut next = image.clone();
    let ext = caps.get(2).map_or("", |m| m.as_str());
    next.set_path(&format!("{}{ext}", &caps[1]));
    next
}

fn youku_parse_video_path(path: &str) -> Option<String> {
    static YOUKU_RE: OnceLock<Regex> = OnceLock::new();
    let re = YOUKU_RE.get_or_init(|| match Regex::new(r"^/v_show/id_([0-9A-Za-z=]+)\.html$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    re.captures(path).map(|c| c[1].to_owned())
}

fn youtube_max_res(image: &Url, ctx: &DetectorContext<'_>) -> Option<Url> {
    static HQ_RE: OnceLock<Regex> = OnceLock::new();
    if image.host_str() != Some("i.ytimg.com") {
        return None;
    }
    let re = HQ_RE.get_or_init(|| match Regex::new(r"^/vi/([^/]+)/hqdefault\.jpg$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    let id = &re.captures(image.path())?[1];
    let expected_path = format!("/vi/{id}/maxresdefault.jpg");
    for key in ["og:image", "twitter:image"] {
        if let Some(u) = ctx.metas.url(&[key])
            && u.host_str() == Some("i.ytimg.com")
            && u.path() == expected_path
        {
            return Some(u);
        }
    }
    None
}

fn youtube_detect_time(ctx: &DetectorContext<'_>, names: &[&str]) -> Option<i64> {
    for uri in [ctx.request_uri, ctx.uri] {
        let Some(q) = uri.query() else {
            continue;
        };
        let params = decode_query_params(q);
        for &name in names {
            if let Some((_, val)) = params.iter().find(|(k, _)| k == name)
                && let Some(secs) = youtube_parse_time(val)
            {
                return Some(secs);
            }
        }
    }
    None
}

fn youtube_parse_time(raw: &str) -> Option<i64> {
    if raw.is_empty() {
        return None;
    }
    if raw.bytes().all(|b| b.is_ascii_digit()) {
        let secs: i64 = raw.parse().ok()?;
        return (secs > 0).then_some(secs);
    }
    static HMS_RE: OnceLock<Regex> = OnceLock::new();
    let re = HMS_RE.get_or_init(|| match Regex::new(r"^(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s)?$") {
        Ok(r) => r,
        Err(_) => unreachable!(),
    });
    let caps = re.captures(raw)?;
    let h: i64 = caps.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
    let m: i64 = caps.get(2).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
    let s: i64 = caps.get(3).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
    let total = h
        .saturating_mul(3600)
        .saturating_add(m.saturating_mul(60))
        .saturating_add(s);
    (total > 0).then_some(total)
}

fn youtube_with_times(code: EmbedCode, times: &[(&str, i64)]) -> EmbedCode {
    static IFRAME_RE: OnceLock<Regex> = OnceLock::new();
    let re = IFRAME_RE.get_or_init(|| {
        match Regex::new(
            r#"(?i)(<iframe\b[^>]*?\bsrc=")(https://www\.youtube(?:-nocookie)?\.com/embed/[^"]*)(")"#,
        ) {
            Ok(r) => r,
            Err(_) => unreachable!(),
        }
    });

    let updated = re.replace(&code.html, |caps: &regex::Captures<'_>| {
        let mut src = caps[2].to_owned();
        for &(name, value) in times {
            let pat_q = format!("?{name}=");
            let pat_a = format!("&{name}=");
            let pat_amp = format!("&amp;{name}=");
            if src.contains(&pat_q) || src.contains(&pat_a) || src.contains(&pat_amp) {
                continue;
            }
            let sep = if src.contains('?') { '&' } else { '?' };
            src.push(sep);
            src.push_str(name);
            src.push('=');
            src.push_str(&value.to_string());
        }
        format!("{}{src}{}", &caps[1], &caps[3])
    });

    if updated == code.html {
        code
    } else {
        EmbedCode::new(updated.into_owned(), code.width, code.height)
    }
}
