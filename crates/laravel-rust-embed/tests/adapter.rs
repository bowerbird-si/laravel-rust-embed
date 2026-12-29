#![allow(clippy::expect_used, clippy::unwrap_used)]

//! Integration tests for `laravel-rust-embed`: `EmbedServiceProvider`, `EmbedConfig`,
//! `EmbedClient`, and `testing::fake()`.

use std::time::Duration;

use laravel::Application;
use laravel_rust_embed::{BlockReason, EmbedClient, EmbedConfig, EmbedError, EmbedServiceProvider, testing};

#[tokio::test]
async fn provider_registers_client_and_extracts_html() {
    let app = Application::configure()
        .with_env("APP_ENV", "testing")
        .with_providers(|providers| {
            providers.add(EmbedServiceProvider::new());
        })
        .create();
    app.boot().await.expect("boot app");

    let client = app
        .scope(|| async { laravel::resolve::<EmbedClient>().await })
        .await
        .expect("resolve EmbedClient");

    let meta = client
        .extract_html(
            "https://example.com/posts/hello",
            r#"<!doctype html><html lang="en"><head>
                <title>Fallback</title>
                <meta property="og:title" content="Adapter Title">
                <meta property="og:description" content="Adapter Description">
                <meta property="og:image" content="/cover.png">
            </head><body></body></html>"#,
        )
        .await
        .expect("extract html");

    assert_eq!(meta.title.as_deref(), Some("Adapter Title"));
    assert_eq!(meta.description.as_deref(), Some("Adapter Description"));
    assert_eq!(meta.image.as_deref(), Some("https://example.com/cover.png"));
    assert_eq!(meta.provider_name, "Example");
}

#[tokio::test]
async fn provider_boot_rejects_invalid_config() {
    let app = Application::configure()
        .with_env("APP_ENV", "testing")
        .with_env("EMBED_ALLOW_PRIVATE_NETWORKS", "definitely-not-a-bool")
        .with_providers(|providers| {
            providers.add(EmbedServiceProvider::new());
        })
        .create();

    let res = app.boot().await;
    assert!(res.is_err(), "invalid boolean env value must fail boot");
}

#[tokio::test]
async fn provider_reads_typed_env_settings() {
    let app = Application::configure()
        .with_env("APP_ENV", "testing")
        .with_env("EMBED_TIMEOUT", "15")
        .with_env("EMBED_MAX_REDIRS", "5")
        .with_env("EMBED_ALLOWED_HOSTS", "wiki.corp,*.internal.test")
        .with_env("EMBED_ALLOWED_PORTS", "80,443")
        .with_env("EMBED_MASTODON_IFRAME", "true")
        .with_env("EMBED_TWITCH_PARENT", "app.example.com")
        .with_providers(|providers| {
            providers.add(EmbedServiceProvider::new());
        })
        .create();
    app.boot().await.expect("boot app");

    let cfg = app
        .scope(|| async { laravel::config().section::<EmbedConfig>().clone() })
        .await;
    assert_eq!(Duration::from(cfg.timeout), Duration::from_secs(15));
    assert_eq!(cfg.max_redirs, 5);
    assert_eq!(cfg.allowed_hosts, vec!["wiki.corp", "*.internal.test"]);
    assert_eq!(cfg.allowed_ports, Some(vec![80, 443]));
    assert!(cfg.mastodon_iframe);
    assert_eq!(cfg.twitch_parent.as_deref(), Some("app.example.com"));
}

#[tokio::test]
async fn testing_fake_stubs_html_and_errors_and_rejects_production() {
    // 1. Testing environment allows fake installation and assertions.
    let app = Application::configure()
        .with_env("APP_ENV", "testing")
        .with_providers(|providers| {
            providers.add(EmbedServiceProvider::new());
        })
        .create();
    app.boot().await.expect("boot testing app");

    app.scope(|| async {
        let fake = testing::fake().await.expect("install fake");
        fake.assert_nothing_fetched();
        fake.stub_html("https://example.com/a", "<head><title>Stubbed A</title></head>")
            .stub_blocked("http://127.0.0.1/secret", BlockReason::NonPublicAddress);

        let client = laravel::resolve::<EmbedClient>().await.expect("client");
        let meta = client.get("https://example.com/a").await.expect("stubbed get");
        assert_eq!(meta.title.as_deref(), Some("Stubbed A"));

        let err = client
            .get("http://127.0.0.1/secret")
            .await
            .expect_err("stubbed block");
        assert_eq!(err.block_reason(), Some(BlockReason::NonPublicAddress));

        let missing = client
            .get("https://example.com/unregistered")
            .await
            .expect_err("unregistered stub errors");
        assert!(matches!(missing, EmbedError::Network { .. }));

        fake.assert_fetched("https://example.com/a")
            .assert_fetched_times(3);

        testing::restore().await.expect("restore");
    })
    .await;

    // 2. Production environment refuses testing::fake().
    let prod_app = Application::configure()
        .with_env("APP_ENV", "production")
        .with_providers(|providers| {
            providers.add(EmbedServiceProvider::new());
        })
        .create();
    prod_app.boot().await.expect("boot prod app");

    prod_app
        .scope(|| async {
            let err = testing::fake().await;
            assert!(err.is_err(), "testing::fake() must refuse in production");
        })
        .await;
}

#[test]
fn configuration_format() {
    let mut cfg = laravel_rust_embed::EmbedConfig::default();
    cfg.twitter_token = Some("sample_marker".to_owned());
    assert!(!format!("{cfg:?}").contains("sample_marker"));
}
