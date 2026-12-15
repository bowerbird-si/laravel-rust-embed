#![allow(clippy::expect_used, clippy::unwrap_used)]

//! Compile- and run-checked tests backing `docs/cookbook.md` and `docs/home.toml`.

use std::sync::Arc;

use laravel::Application;
use laravel::container::Inject;
use laravel::http::{Json, Response};
use laravel::routing::Router;
use laravel::testing::MakesHttpRequests;
use laravel::validation::Valid;
use laravel_rust_embed::{
    BlockReason, Crawler, CustomDetector, Embed, EmbedClient, EmbedError, EmbedServiceProvider, Extractor,
    ExtractorFactory, HttpResponse, Metadata, Settings, UrlPolicy, testing,
};
use serde::Serialize;
use serde_json::{Value, json};

#[laravel::input]
#[validate(anyone)]
struct PreviewInput {
    #[validate(required)]
    url: String,
}

#[derive(Serialize)]
struct PreviewResponse {
    title: Option<String>,
    description: Option<String>,
    image: Option<String>,
    provider: String,
}

async fn preview_handler(client: Inject<EmbedClient>, Valid(input): Valid<PreviewInput>) -> Response {
    match client.get(&input.url).await {
        Ok(meta) => Response::new(Json(PreviewResponse {
            title: meta.title,
            description: meta.description,
            image: meta.image,
            provider: meta.provider_name,
        })),
        Err(EmbedError::InvalidUrl { .. } | EmbedError::Blocked { .. }) => {
            Response::new("URL is not allowed").with_status(422)
        }
        Err(_) => Response::new("Could not fetch link preview").with_status(502),
    }
}

async fn preview_batch(client: &EmbedClient, urls: &[&str]) -> Result<Vec<Metadata>, EmbedError> {
    client.get_multi(urls).await
}

fn corporate_wiki_policy() -> UrlPolicy {
    UrlPolicy::default()
        .with_allowed_ports(vec![80, 443])
        .with_allowed_hosts(vec!["wiki.internal.test"])
}

struct DocsTitleDetector;

impl CustomDetector for DocsTitleDetector {
    fn detect(&self, extractor: &Extractor) -> Option<Value> {
        extractor
            .metas()
            .str(&["docs:title"])
            .or_else(|| extractor.title().map(str::to_owned))
            .map(Value::String)
    }
}

async fn extract_docs_page(url: &str, html: &str) -> Result<Option<String>, EmbedError> {
    let mut factory = ExtractorFactory::new();
    factory.add_detector("docs_title", Arc::new(DocsTitleDetector));
    let embed = Embed::with_parts(Crawler::default(), factory);
    let info = embed
        .extract_response(url, HttpResponse::html(html.as_bytes().to_vec()))
        .await?;
    Ok(info
        .custom("docs_title")
        .and_then(Value::as_str)
        .map(str::to_owned))
}

async fn extract_twitch_embed(url: &str, html: &str) -> Result<Option<String>, EmbedError> {
    let settings = Settings::new().with("twitch:parent", json!("app.example.com"));
    let mut embed = Embed::new();
    embed.set_settings(settings);
    let info = embed
        .extract_response(url, HttpResponse::html(html.as_bytes().to_vec()))
        .await?;
    Ok(info.code().map(|c| c.html.clone()))
}

#[tokio::test]
async fn cookbook_recipes_compile_and_behave_as_documented() {
    let app = Application::configure()
        .with_env("APP_ENV", "testing")
        .with_env("APP_KEY", "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
        .with_providers(|providers| {
            providers.add(EmbedServiceProvider::new());
        })
        .with_routing(|routing, _| {
            routing.web(|route: &mut Router| {
                route.post("/preview", preview_handler);
            });
        })
        .create();
    app.boot().await.unwrap();

    // Recipe 1: link-preview route with fake
    let fake = app.scope(|| async { testing::fake().await }).await.unwrap();
    fake.stub_html(
        "https://example.com/post",
        r#"<head><meta property="og:title" content="Recipe Title"><meta property="og:description" content="Recipe Desc"></head>"#,
    )
    .stub_blocked("http://127.0.0.1/secret", BlockReason::NonPublicAddress);

    app.post("/preview")
        .json(json!({ "url": "https://example.com/post" }))
        .await
        .assert_ok()
        .assert_see("Recipe Title");

    let blocked = app
        .post("/preview")
        .json(json!({ "url": "http://127.0.0.1/secret" }))
        .await;
    blocked.assert_unprocessable();

    // Recipe 2: batch fetch
    fake.stub_html("https://example.com/two", "<head><title>Second</title></head>");
    let batch = app
        .scope(|| async {
            let client = laravel::resolve::<EmbedClient>().await.unwrap();
            preview_batch(&client, &["https://example.com/post", "https://example.com/two"])
                .await
                .unwrap()
        })
        .await;
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0].title.as_deref(), Some("Recipe Title"));
    assert_eq!(batch[1].title.as_deref(), Some("Second"));

    // Recipe 3: policy allowlist with synthetic resolver
    let policy = corporate_wiki_policy().with_resolver(|host| match host {
        "wiki.internal.test" => vec!["10.0.0.5".to_owned()],
        _ => vec!["93.184.216.34".to_owned()],
    });
    assert!(policy.validate("https://wiki.internal.test/guide").await.is_ok());
    assert!(policy.validate("https://example.com:8443/").await.is_err());

    // Recipe 4: extract cached HTML
    let cached = app
        .scope(|| async {
            let client = laravel::resolve::<EmbedClient>().await.unwrap();
            client
                .extract_html(
                    "https://example.com/cached",
                    "<head><title>Cached Page</title></head>",
                )
                .await
                .unwrap()
        })
        .await;
    assert_eq!(cached.title.as_deref(), Some("Cached Page"));

    // Recipe 5: custom detector
    let custom_title = extract_docs_page(
        "https://docs.example.test/intro",
        r#"<head><title>Fallback</title><meta name="docs:title" content="Custom Docs Heading"></head>"#,
    )
    .await
    .unwrap();
    assert_eq!(custom_title.as_deref(), Some("Custom Docs Heading"));

    // Recipe 6: Twitch parent setting
    let twitch_html = r#"<!doctype html><html><head>
        <meta property="og:title" content="Live Coding Stream">
    </head><body></body></html>"#;
    let code = extract_twitch_embed("https://www.twitch.tv/videos/123456", twitch_html)
        .await
        .unwrap();
    assert!(
        code.as_deref()
            .is_some_and(|html| html.contains("<iframe") && html.contains("parent=app.example.com")),
        "expected Twitch iframe with parent param, got {code:?}"
    );
}
